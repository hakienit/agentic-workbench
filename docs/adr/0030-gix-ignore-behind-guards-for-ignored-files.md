# 0030: The daemon decides what git ignores with the crate `gix-ignore`, behind guards of our own

Status: accepted 2026-12-25. The design was read by the security-reviewer the same day. Status of the build: `docs/specs/WB-010.md`, "Files that git ignores, results".
Ticket: WB-010 (P5 of part C, tasks I-01 and I-04)
Related: ADR-0003 (isolation of the worker) and ADR-0029 (Linux sandbox) decide what the agent can reach; this one decides what is put there.

## Context
- A file that git ignores, such as `.env`, must not reach the workspace of an agent (PM, "Duyệt lần 48"). `docs/p0/04` §9.1 wanted `git ls-files` for this.
- The daemon starts no program for a repository (10C-18), because the configuration of a repository can name programs that git then runs.
- A matcher that differs from git can show a secret. The rules have many corners, and an ignore file is data of the repository, so it can be hostile.

## Decision
1. **A matcher in the copy step, for `process` and `container` alike.** Crate `gix-ignore`, pinned to `=0.24.1`, with `gix-glob` 0.29.1 in `Cargo.lock`. Only `wb-daemon` depends on it, and only the module `ignored.rs` names it.
2. **Two calls only:** `gix_ignore::parse` for one line, and `Pattern::matches_repo_relative_path`. The daemon opens, limits and splits the files itself. Forbidden: `Search::from_git_dir`, `List::from_file` and everything of `gix_path::env`; that code is compiled in and can start git. A unit test searches the source for any other use.
3. **Guards in front of the crate.** Alone it says "not ignored" in places where git ignores. Each guard hands over the same rule or ends the attempt; none drops a line. G9 is of another kind: versions of git themselves read `a**/b`, `a**\/b` and `x/a**` differently: `match_pathname()` in git's `dir.c` changed in 2.52.0, and before that the stars cross folders. The daemon cannot know which version the owner uses. With negated rules the difference goes both ways, so to follow one version is not safe either, and such a line is refused. They are G1 to G9 in `docs/specs/WB-010-tasks-ignored-files.md`, sections 3 and 4.
4. **It closes on doubt.** An error, a limit or a form that is not understood ends the attempt. There is never a plain copy instead.
5. **The feature `tracing` of `gix-trace` stays off.** It would write patterns of the repository to the log.
6. **Every change of version of `gix-ignore` or `gix-glob` needs test I-2** (the daemon's own copy step against real git) and a new look at each guard. I-2 needs an old and a new git; today 2.47.3, 2.54.0 and 2.56.1. (2.39.5 was only compared with other versions of git, and equals 2.47.3. Git 2.34.0 is not covered: it matches rules that end in `/` differently.) The fault behind G8 is also in `gix-glob` 0.30.0, so a newer version does not make the guard needless.

## Consequences
- 11 new crates on Linux, 12 in `Cargo.lock` (`winreg` is for Windows only). `cargo deny` passes. Licences: the nine `gix` crates and `bstr` are MIT OR Apache-2.0, `unicode-bom` is Apache-2.0.
- The next version of the crate needs Rust 1.95; ours is 1.88. The pin holds until the toolchain moves.
- Some differences from git stay. Most are stricter. The rows "copies more" of the design are not, and the node logs those that it sees.
- A file that is tracked and matches a rule is left out, because the index is not read. Before M4 takes over a commit or patch of the agent, such deletions must be found and not applied silently.
- Matching runs in the daemon, outside the sandbox, on hostile data. Limits of size, count and time hold, and a panic would end the daemon; 3,000,000 random inputs gave none (I-00, macOS arm64).
- No PostgreSQL migration, no change of protocol or schema. Local and hosted nodes behave the same.
- Reversible: the crate stands behind one module, and git in the sandbox can replace it without a change for callers.

## Alternatives
- **Git in the sandbox** (`git ls-files`): exact by definition. It needs the launcher a second time, a second way for containers, and git in each image. It stays the fallback if I-2 finds differences that no guard can close.
- **The crate `ignore`** (of ripgrep): it is made for searching, reads files and environment itself, and is a larger surface to close.
- **A matcher of our own:** no new crate, but all corners of git's rules would be ours to find.
- **A fixed list of names** such as `.env`: misses every other name, and hides tracked files that a project needs.
