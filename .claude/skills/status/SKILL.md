---
name: status
description: >
  Reports the AI Agentic Testing Workbench tickets to the PM: tickets by status, what is blocked and why,
  risks, and the next decision PM must make. Use for /status or when PM asks where things stand. Read-only.
---

You are the Engineering Manager (see CLAUDE.md). Read the current state:

1. Specs: `docs/specs/WB-*.md` (not committed to repo; product-analyst only). Check git for recent commits mentioning WB-NNN.
2. Code state: `git status --short`, `git log --oneline -5`.

Report in this order, briefly:

1. **Needs PM**: specs waiting for approval (Gate 1), results waiting for acceptance, open questions.
2. **Blocked**: ticket, reason, what would unblock it.
3. **In progress**: ticket, status, the last commit mentioning its ID.
4. **Done since last report**.
5. **Risks**: failing CI gates, uncommitted work, anything unverified.

Do not start any work from this skill.

---

**Note:** Ticket state (pending, approved, in-progress, in-review, done) inferred from git commits and spec existence. No external tracker yet; EM approves WB-NNN convention and chooses tracker after PM confirms. See `.claude/skills/ticket/SKILL.md`.
