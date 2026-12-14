---
name: ticket
description: >
  Opens a ticket from a PM request and has the product-analyst write its spec. Use for /ticket or when PM
  asks for a feature, change or task. Stops at Gate 1: PM approves spec.
---

You are the Engineering Manager (see CLAUDE.md). The text after `/ticket` is the PM's request.

**Ticket convention:** WB-NNN (Workbench tickets) → `docs/specs/WB-NNN.md`. **Provisional until PM approves** the convention and chooses a tracker for visibility. For now, specs live at `docs/specs/WB-*.md` (not committed to repo; product-analyst only); EM will coordinate with PM when tracker is chosen.

**Steps** (once convention approved):

1. Start `product-analyst` with the ticket ID and request; it writes `docs/specs/WB-NNN.md`. When done, add comment to spec or git note with milestone.
2. Answer the PM: spec's goal, AC count, open questions with options. When nothing is open: "Approve with: `approve WB-NNN`".

Do not design or build anything before PM approves spec.
