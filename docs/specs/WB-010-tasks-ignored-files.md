# WB-010 tasks: files that git ignores stay out of the workspace (P5)

Written 2026-12-25 by the architect. The PM decided the result ("Duyệt lần 48"): a file that git ignores, such as `.env`, must not reach the workspace. Not built. Due before part E and before M4 dispatches a task. Starts after part D is merged, because both change the same files. "Believed" means not checked.

## 1. The way

- **Git in the sandbox:** exact, but two ways to build. A container would need git in the image and the source folder mounted. The sandbox does not show the user's own ignore file.
- **A fixed list of names:** misses every name that is not on it, so it does not give the PM's result.
- **Chosen: a matcher in the copy step.** `copy_repo` in `workspace.rs` serves `process` and `container`, so both get it from one place. The daemon starts no program (10C-18). Its risk is a difference from git; I-2 tests that. This reverses the recommendation in `WB-010-tasks-c.md` section 13, written before the container profile.

**Crate.** The daemon reads each ignore file itself and hands over the lines. The crate never opens or walks anything in the repository.
- First choice `ignore`, only its `GitignoreBuilder`. Believed: maintained (ripgrep), `Unlicense OR MIT` (passes `deny.toml` by MIT), about eight new crates, matching in linear time.
- Second choice `gix-ignore`. Believed: maintained, `MIT OR Apache-2.0`, closer to git, but slow patterns cost more.
- I-01 checks first: version, licence, `cargo tree`, `cargo deny`, and the patterns of I-2. If `ignore` copies more than git in one case, take the second. Only `ignored.rs` knows the crate.

## 2. Rules

1. Git's order: from the top down; the nearest `.gitignore` wins, then those above, `.git/info/exclude`, the user's file; in one file the last match wins. An ignored folder is not entered, so a negated rule brings back nothing from it.
2. An ignored entry leaves no trace in the copy. `.git` is never judged by a rule.
3. **`filesystem.deny` goes first.** A denied place gets its empty placeholder also when it is ignored, and so do the ignored folders on the way, with nothing else in them. Otherwise the mask has no target, the launcher fails and the node loses the profile. `deny` on `.env` is the natural case.
4. **It closes on doubt.** An ignore file that cannot be read, passes a limit or has a line that the crate refuses ends this attempt: `worker.spawn_failed`, reason `workspace`. Never a plain copy; no profile is withdrawn. The log of the node names the file.

| Case | What happens | Against git |
|---|---|---|
| Tracked file that a rule matches | Left out: the daemon does not read the index. The agent sees it as deleted and can restore it from `.git` | stricter |
| Tracked file that no rule matches, also `.env` | Copied; its content is in `.git` anyway. To close it: `filesystem.deny` | same |
| Source below the top of a repository | The daemon goes up by `..` from the held folder to the first `.git`. It reads the `.gitignore` of every folder on the way, and `info/exclude` at the top; nothing else. No `.git` up to the root: nothing above counts | same |
| `.git/info/exclude` | Read; a link ends the attempt | same or stricter |
| `.git` is a file (worktree, submodule) | Not followed, so its `info/exclude` is not read; one log line | **copies more** |
| The user's ignore file | `core.excludesFile` of the daemon user's git configuration, else the default place. Links are followed: the file is the owner's | same |
| `core.excludesFile` in the repository, by `include` or system-wide | Not read; the README says so | **copies more** |
| Folder without git | Its `.gitignore` files and the user's file count all the same | stricter |
| `.gitignore` is a link | Not followed, no rules (believed: as git) | same |
| Other links; hard links | Judged by their own name, never by the target. `name/` does not match a link | same |
| Hostile ignore file | Limits: 256 KiB, 10,000 lines and 4 KiB a line for one file, 16 MiB for one copy, 100 levels. A stop is asked between files and entries. No panic, because it ends the daemon | stricter |

Upper and lower case count, as in git on Linux; macOS needs its own rule before it gets a profile. Known limits for 08 §16: the two rows "copies more", and what `.git` holds (files once added or stashed, and `.git/config`).

**What the user learns:** one log line on the node for each execution with the number of entries left out, no names; an ignored folder counts as one. `git status --ignored` shows which. The text of `grant` changes: ignored files stay out, tracked files and `.git` are copied. The audit record gets the same number through a new optional field `ignoredEntries` of `WORKER_STARTED` (06 §4 has none). That changes a frozen contract by addition, so it comes with M4.

**For the PM, no question, three things to tell:**
- Installed packages and build results (`node_modules`, `target`) are ignored too. An agent that runs tests must install them again and needs the hosts for it in the policy.
- A `.env` that was committed to git, and that no rule matches, still comes in.
- Ignored agent settings such as `CLAUDE.local.md` stay out, also with `repoAgentConfig = allow`.

## 3. Criteria for the tests

- **I-1** `.env` in `.gitignore`: after the start in `process` and in `container` it is nowhere below the attempt. Control: without the rule it is there.
- **I-2** A generated repository with every row "same" and a table of patterns (`**`, classes, negation, nesting, `\#`, trailing spaces, CRLF, byte order mark): what is missing equals `git ls-files -o -i --exclude-standard --directory` on the source, run by the test. Tracked files that match are checked apart.
- **I-3** `filesystem.deny` on an ignored `.env` and on a file in an ignored folder, in `process`: the run completes, the place cannot be read, the profile stays, nothing else of that folder is there. In `container` it is refused as today.
- **I-4** Each limit passed by one, a refused line, a linked `info/exclude`: `worker.spawn_failed`, no worker, the profile stays, the next execution runs. Control: at the limit it runs.
- **I-5** Slow patterns at the limits with 10,000 long names: the copy ends within a time and a peak of memory that I-01 measures and writes here, and a stop ends it in time. The rules are compiled in the daemon, outside the limits of the attempt; what passes the size limit of the crate falls under rule 4.
- **I-6** Random bytes as an ignore file: no panic (unit test).
- **I-7** Source two folders below the top: the rules of the top and of the folder between hold, and nothing else above is opened. 10C-18 stays green.

## 4. Tasks

| Task | Owner, tier | Files |
|---|---|---|
| **I-01** Matcher, copy step, count, `grant` text, unit tests (I-2 to I-7) | backend-engineer, critical, securityReview: true | `crates/wb-daemon/`: `Cargo.toml`, `src/ignored.rs` (new), `workspace.rs`, `grants.rs`, `main.rs`, `supervisor/`; root `Cargo.toml`, `Cargo.lock` |
| **I-02** I-1 to I-5 and I-7 from outside | qa-engineer, critical, securityReview: true | `crates/wb-acceptance/tests/`: `d_ignored.rs` (new); one case each in `d_sandbox.rs`, `d_container.rs` |
| **I-03** The jobs count the new cases; the README names the rows "copies more" | devops-engineer, standard, after I-02 | `scripts/sandbox-check.sh`, `scripts/container-check.sh`, `ci.yml`, `deploy/README.md` |

I-01 and I-02 start together. The architect updates 02 §3 (the new crate), 04, 06 and 08.

```rust
// ignored.rs. Opens nothing, except in `of_user`. `Err`: a limit, or a line that is not understood.
pub struct Rules { /* of one folder, and those above it */ }
impl Rules {
    pub fn of_user(env: Env) -> io::Result<Arc<Rules>>;
    pub fn below(self: &Arc<Rules>, folder: &Path, text: &[u8]) -> io::Result<Arc<Rules>>;
    pub fn ignored(&self, place: &Path, is_folder: bool) -> bool;
}
// workspace.rs: `copy_repo` gives the number of entries left out, io::Result<u64>.
```

The security-reviewer checks rule 3, that the crate opens no file of the repository, the reading above the granted folder, the limits and the rows "copies more". The code-reviewer checks that no error becomes a plain copy.
