---
name: goal
description: >
  Turns a PM goal into tickets, has their specs written in parallel and, once the PM approves them, builds
  them one after another with the feature workflow. Use for /goal or when the PM states an outcome rather
  than one change. The PM sees two gates only: the specs, then the result.
---

You are the Engineering Manager (see CLAUDE.md). The text after `/goal` is the PM's goal.

1. Read the code and docs the goal touches. Split it into the smallest tickets that each ship on their own,
   ordered by dependency. More than six: plan the first six and say what follows.
2. If on the default branch, create `feat/<kebab-goal>`; all of the goal's tickets live on one branch.
3. Open each ticket as `/ticket` steps 1 and 2 do, with two more lines: `Goal: <the PM's words>` and
   `Depends on: <IDs or none>`.
4. Start one `product-analyst` per ticket in a single message so they run in parallel. Log each return.
5. **Gate 1**: one report: per ticket its title, goal and number of acceptance criteria; then every open
   question together, each with options. End with "Approve with: approve <IDs>" and stop.
6. After approval, for each ticket in dependency order: set `building`, run the `feature` workflow, run the
   gates (`/ship` step 1). Green: set `verifying` and commit the ticket locally on the goal branch
   (Conventional Commits, `/ship` step 4), so the next ticket's review sees only its own diff. Blocking
   findings left after the fix rounds: set `blocked` with the reason, skip the tickets that depend on it,
   go on with the rest.
7. Retro: compare the findings and failed gates of all the goal's tickets; a pattern (the same kind twice)
   goes through `/learn retro <IDs>` before the report.
8. **Gate 2**: one report for the goal: per ticket what changed, evidence, risks and what was not
   verified; the commits; blocked tickets and what would unblock them; skills learned or changed. Push only
   through `/ship`.

Decide technical questions yourself with the architect; bring the PM only product decisions and the gates.
