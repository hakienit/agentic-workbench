---
name: spec-writing
description: >
  Writes a spec at docs/specs/<ID>.md (ID = WB-NNN, provisional until PM approves): template,
  Given/When/Then acceptance criteria each provable by one automated test, and edge-case checklist.
  Use when product-analyst turns a ticket into a spec.
---

Purpose: a spec that engineers and QA can build and test without asking PM again. One page, not a novel.

## Template

```markdown
# WB-NNN: <title>

**Status:** Pending PM approval (Gate 1). Spec written <date>.

## Goal
<one or two sentences: the user's problem>

## Users and roles
<local mode / hosted mode; account kind (internal, external); role (admin, maintainer, operator, viewer); permission needed per docs/p0/08 §2>

## Stories
1. As a <role>, I want <action>, so that <benefit>.

## Acceptance criteria
1. Given <state>, when <one action>, then <one observable result>.

## Out of scope
- <what a reader might expect but is not built>

## Open questions
- <question for PM, with options>
```

## Steps

1. Read `.claude/README.md` and docs/p0/02-component-module-boundary.md (§6 for permissions and roles).
2. Read docs/p0/08-security-sandbox.md §2 (8-layer permission model): organization, workspace, project, agent, node, worker, tool, resource. Use exact names: roles are `admin`, `maintainer`, `operator`, `viewer`; permissions per the PERMISSIONS table in §2.
3. Write criteria, then walk edge-case checklist, then add what is missing.
4. A product decision you cannot read from code or ADR goes under Open questions. Never invent the answer.
5. Bigger than one shippable ticket: say how to split it.

## Criteria rules

- One `when`, one `then`: a single automated test proves it. "And" in the `then` means two criteria.
- Observable: an HTTP status, an audit event code, text on screen, a stored value, a secret redacted in logs. Not "works well".
- Number them; QA names tests after the numbers (AC-01, etc.). See docs/p0/10 §8 and earlier spikes for the AC-xx numbering.
- Every write route gets a refusal criterion: who gets 403, who gets 404 (a project outside membership answers 404, never 403, per docs/p0/08 §2).

## Edge-case checklist

- **Input**: empty, maximum length/count, invalid UTF-8, duplicates, whitespace-only.
- **Concurrency**: two people create the same object at once; double submit of same form; event ordering (docs/p0/06 §5 for consistency within a stream, ADR-0005 for fence semantics).
- **Existing data**: objects created before this change still work; schema migration backward compatible (ADR-0001).
- **Modes**: local (one admin, no session isolation, same route rules) versus hosted; both must work.
- **Permissions**: each role and permission granted/denied (admin, maintainer, operator, viewer, external account with end date); personal and shared node types; `cli-login` vs `api-key` credential mode (ADR-0007, ADR-0016).
- **Tenancy**: object scope is correct (organization, workspace, project, node); cross-scope access rejected (ADR-0005 fence, tenancy keys in event and command).
- **Secrets and redaction**: sensitive action (approval, secret fetch, enroll) audit-logged; secret value never in event/artifact/log unredacted; two-layer redaction (daemon, then control plane) per docs/p0/08 §9.
- **Idempotency and leases**: if spec touches command dispatch or lease (ADR-0005, docs/p0/08 §2 `lease_expires_at`), idempotence and renewal tested.
- **Non-functional**: performance on large lists, keyboard and screen-reader use (WCAG 2.2 AA for UI).

## Pitfalls

- Naming a permission that does not exist (or a new one) without saying so: new permission is a design decision, ask in Open questions.
- Writing the design ("add a column") instead of behaviour; that is the architect's job (solution-architect writes docs/adr/).
- Criteria only for the happy path.
- Product name, vendor, or client name in criteria; write "the pilot client".
