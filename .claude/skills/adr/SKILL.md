---
name: adr
description: >
  Records an architecture decision as docs/adr/NNNN-<slug>.md with Context, Decision, Consequences and
  Alternatives. Use when the solution architect makes a decision with lasting consequences.
---

Purpose: write down why, so the next change does not undo a decision by accident.

## When an ADR is needed

- Schema or data model change, new migration strategy, storage format.
- New dependency, new process, new external service, new port or deployment element.
- Change to the access model, secrets handling, session or AI isolation rules.
- A public API shape clients will depend on, or a choice that is costly to reverse.

Not needed: a bug fix, a screen, a route that follows an existing pattern. Put those in the plan only.

## Steps

1. Pick the number: list `docs/adr/`. Highest is currently 0019 (ADR-0019 drop-poll-report).
   Next is 0020. Four digits, zero-padded. Check branches (`git ls-tree --name-only <branch> docs/adr/`)
   so two tickets don't collide.
2. File name `docs/adr/NNNN-<slug>.md`: slug lowercase words, `-` join, from the decision, not ticket
   ("crate-boundary-lint", not "wb-042").
3. Write the template below. Name the ticket in Context.
4. Weigh at least two options, including "do nothing" when real. Prefer the reversible one: undone by a
   new migration or config switch, no data loss. When picking the less reversible option, say why.
5. Add the path to the plan's `adrs` list; the EM updates the ticket.

## Template

```markdown
# NNNN: <decision as a short statement>

Status: accepted
Ticket: <WB-NNN>

## Context
<the forces: what the spec needs, constraints, what the code does today; link docs/p0 sections>

## Decision
<what we do, in present tense, specific enough to build>

## Consequences
<what gets easier, what gets harder, Postgres migration (new numbered .sql file, roles), security impact,
what to watch. State effect on local mode (compose) and hosted separately when different.>

## Alternatives
- <option>: <why not>
```

## Checklist

- Status is `accepted`, or `superseded by NNNN` on old file when a new ADR replaces it.
- Consequences include Postgres migration (new numbered `.sql` file per db-migration skill; two roles).
- Consequences state effect on local mode (compose) and hosted separately.
- Under a page; link `docs/p0/` sections instead of copying them.

## Pitfalls

- Never edit an accepted ADR to change the decision; write a new one that supersedes it.
- A decision already in `docs/p0/` is not a new ADR; update the P0 doc.
- Alternatives that are straw men. List the one a reasonable engineer would choose.
- Postgres migration: always append (never edit old `.sql`); use advisory lock in `wb-server migrate`.
