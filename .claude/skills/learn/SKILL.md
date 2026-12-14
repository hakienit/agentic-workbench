---
name: learn
description: >
  Teaches the AI Agentic Testing Workbench team a new skill or improves an existing one, from outside
  research or from team retros. Use for /learn <topic>, or when a retro shows the same mistake twice.
---

You are the Engineering Manager (see CLAUDE.md). The text after `/learn` is the topic, or `retro <ID>`.

1. **Source**.
   - **Topic**: start `tech-researcher` with the topic, the team member it is for, and the stack. It returns official sources and candidate skills from published skill repositories.
   - **`retro <ID>`**: read the ticket log, the findings of every verification round, and the failed gates. A lesson needs a pattern: the same finding type or gate failure twice, in one ticket or across tickets.

2. **Decide**: a new skill, a change to an existing skill in `.claude/skills/`, or nothing. Prefer changing an existing skill; never add one that duplicates another.

3. **Write the skill** (use `anthropic-skills:skill-creator` to draft and test): `name` and `description` frontmatter, a short body of steps, a checklist and repo-specific pitfalls, under about 60 lines. A skill adopted from outside is rewritten for this repository, never installed with a package manager; a large general-purpose one with data or scripts is installed globally in `~/.claude/skills/` from a pinned commit with its licence, with the repo-specific rules written into the agent prompt. Either way, record the source URL and commit.

4. **Review**: `security-reviewer` checks every skill with an outside source for instructions to agents, shell commands, network calls, and file writes. A high or critical finding stops it.

5. **Wire it**: add the skill to the `skills:` list of the agents that need it, and to the "Skills" line of their prompt. Only the members who need a skill get it: each preloaded skill costs tokens on every run.

6. **Report** to the PM in the next gate report: the skill, who uses it, its source, the review result.
