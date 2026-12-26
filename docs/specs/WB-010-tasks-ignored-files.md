# WB-010 tasks: files that git ignores stay out of the workspace (P5)

Written 2026-12-25 by the architect; the security-reviewer closed its five medium points the same day. The PM decided the result ("Duyệt lần 48"): a file that git ignores, such as `.env`, must not reach the workspace. Two choices were decided for the PM with the advisor ("Quyết định thay PM (advisor) 9"): the index is not read (section 6, point 5) and I-04 is built (section 5). Status and results: `WB-010.md`, "Files that git ignores, results". Due before part E and before M4 dispatches a task. The matcher and its crate: ADR-0030. "Believed" means not checked. "Measured" means measured with git 2.54, by the security-reviewer or in I-00. I-00 (done 2026-12-25) ran on macOS arm64 only; I-2 repeats it on Linux.

## 1. The way

**A matcher in the copy step.** `copy_repo` in `workspace.rs` serves `process` and `container`, so both get it from one place. The daemon starts no program (10C-18). Its risk is a difference from git; I-2 tests that. Not taken: git in the sandbox (two ways to build, and git in each image) and a fixed list of names (misses every other name). This reverses the recommendation in `WB-010-tasks-c.md` section 13.

**Crate: `gix-ignore`, pinned to `=0.24.1`** (with `gix-glob` 0.29.1 in `Cargo.lock`; the next version needs Rust 1.95, ours is 1.88). 11 new crates on Linux, `cargo deny` passes. By itself it says "not ignored" in places where git ignores, so it is used only behind the guards of section 3. With G1 to G6: no difference in 47,212 compared folders and 39,303 paths with raw bytes. The security-reviewer then found the fault of G8 with a port of the matcher; with G8 the port leaked nothing in 124,640 patterns and about 5.2 million paths. The fault is also in `gix-glob` 0.30.0. Every change of version of either crate needs I-2 and a look at the guards again.
- The daemon opens and reads each ignore file itself, checks it and splits it at `\n`. Empty lines and those that start with `#` are skipped; each other line goes to the crate alone, as `\n` + line + `\n`. The search for the last match is a loop of ours, with `Pattern::is_negative`.
- **Only two calls that read or match:** `gix_ignore::parse(bytes, false)`, and `Pattern::matches_repo_relative_path(path, basename_pos, Some(is_dir), Case::Sensitive, NO_MATCH_SLASH_LITERAL)`. Neither opens a file, reads the environment or starts a program (read in the source). `path` is relative to the folder of the ignore file. `basename_pos` is the position after the last `/`; `None` is right only without a `/`, else a file leaks.
- **Never:** `Search::from_git_dir`, `List::from_file`, anything of `gix_path::env`. That code is compiled in and can start git. A unit test searches the source of the daemon: `gix_` stands only in `ignored.rs`, and there only the two calls, `is_negative`, and the type `Pattern` with its modes.

## 2. Rules

1. **Order, as git:** from the top down; the nearest `.gitignore` wins, then those above, `.git/info/exclude`, the user's file; in one file the last match wins. An ignored folder is not entered, so a negated rule brings back nothing from it.
2. **Each repository judges by itself.** At a nested repository a new set of rules starts: its own `.gitignore` files, its own `info/exclude`, the user's file. The sets of the outer repositories stay as they are and still count. One set that says "ignored" is enough.
3. **A `.git` folder holds a repository** if `HEAD` is a file that starts with `ref: refs/` or is a commit id, and `objects` and `refs` are folders (believed: git's own test). With none of the three it is no repository, and the search goes on upwards, as git does. Anything between ends the attempt. This one test serves the way up and nested folders. It is about a folder named `.git`. Git passes a `.git` whose `HEAD` is a link such as `../x` and goes on upwards (measured); here that is "between" and ends the attempt.
   **The bare test** is for a folder with another name: entries named `HEAD`, `objects` and `refs` all exist, whatever kind each is. Nothing is opened for it. One or two of them are an ordinary folder. It is wider than git's test on purpose, because a miss would copy a token. Inside the source the three names are compared exactly, with upper and lower case, against the listing of the folder.
4. **`filesystem.deny` goes first.** A denied place gets its empty placeholder also when it is ignored or not on the list of section 5, and so do the folders on the way, with nothing else in them. Otherwise the mask has no target, the launcher fails and the node loses the profile.
5. **`filesystem.readOnly` cannot go around the rules.** In `process` an entry at, above or below the source is refused at admission: `policy_unsatisfiable`, field `filesystem.readOnly`. Both directions are compared by name and by device and inode, going up from each. The consent is checked first: an entry outside the granted folder, also one above the source, or one on the always-blocked list answers `consent_missing`. The walk of part C then refuses the source at any path, also its own. `container` refuses every entry already. Left over: a folder inside the source that is mounted a second time elsewhere is not found; only root can make that mount. Every other `readOnly` folder is shown whole.
6. **It closes on doubt.** Any error while the daemon looks for rules or reads them ends the attempt, unless this file names another answer. "Ends the attempt" means `worker.spawn_failed`, reason `workspace`. Never a plain copy; no profile is withdrawn. The log of the node names the file or folder, with control characters escaped, and never a value from it. Every log line about rules or `.git` carries the id of the execution. One copy writes at most 20 of them, then one with the number of the rest. Two lines are always written and do not count: why an attempt ended, and the number of entries left out (section 6).
7. An ignored entry leaves no trace in the copy. `.git` is never judged by a rule.

## 3. Forms of a pattern

This table is the contract, for every ignore file: `.gitignore`, `info/exclude` and the user's. A form that is not here is decided by I-2. G1 to G6, G8 and G9 are the guards, code of ours in front of the crate (G7 is the clock, section 4). A guard hands over the same rule or ends the attempt; it never drops a line.

Versions of git differ, and the daemon cannot know which one the owner uses. The contract holds for git 2.47.3, 2.54.0 and 2.56.1, as far as I-2 tests it. The column "Git 2.54" is what was measured by hand. Not covered: git 2.34.0, which matches rules that end in `/` differently; 2.34.1 went back.

A form that versions read differently is refused (G9). The cause is `match_pathname()` in git's `dir.c`, which changed in 2.52.0. It is the same in every version from 2.20.0 to 2.51.2 that the security-reviewer looked at. Two comparisons:
- Git with git, 2.39.5, 2.47.3 and 2.56.1, on 4,038 rules and 1,061,468 paths: the two old ones are equal; 15 rules differ from 2.56.1, all of the form of G9. For a single rule the old ones always ignore more.
- The old and the new code of that function, on 1.16 million patterns (security-reviewer): 213 differ, none outside the form of G9.

With a negated rule (`!`) the difference goes the other way. So neither version is the safe one to follow, and the line is refused.

| Form | Git 2.54 | We | Against git |
|---|---|---|---|
| `{a,b}` | literal (measured) | the same | same |
| `$name` | literal (measured) | literal: the `false` of `parse` switches "precious" off | same |
| Tab at the end | part of the pattern (measured) | the same | same |
| `[[:digit:]]` and other named classes; backslash inside `[ ]` | work; escapes (measured) | the same | same |
| Unclosed `[` | matches nothing (measured) | the same; the run goes on, because this is a common typo. The crate decides what is unclosed. Exception: G4 | same |
| Bytes that are not UTF-8 | compared as bytes (measured) | the same, never replaced | same |
| `**`, `/` in each position, `!`, `\#`, `\!`, spaces at the end, CRLF | git's rules (measured) | the same | same |
| **G1** Last line without a line end, also `.env` with a CR behind it | the CR goes (measured) | every line is handed over with `\n` behind it; the crate alone keeps the CR and `.env` leaks | same |
| **G2** Marks at the start of the file | only the UTF-8 mark goes, once (measured) | we take off that one. The `\n` before every line keeps the crate from taking UTF-7 and UTF-16 marks off as well | same |
| **G3** A line of white space only, also behind `!`, for example one tab or CR | a name (measured) | the pattern is built by us, after taking off one CR and then the spaces at the end: `Pattern` with the rest as text, mode `NO_SUB_DIR` (and `NEGATIVE` behind `!`), `first_wildcard_pos` `None`; the crate alone drops the line | same |
| **G4** `[:` in a line that is no comment, and the next `]` does not close a `:]`, or there is none: `[[:]`, `[[:a]` | a set with `[` and `:` (measured) | ends the attempt; the crate reads it wrongly and leaks | stricter |
| **G8** `-[:` in a line that is no comment: `[\a-[:digit:]]` against `a]`, `[\a-b-[:digit:]]` against `a` | both are ignored (measured) | ends the attempt. After an escaped character in a set the crate forgets it as the start of a range (`wildmatch.rs` 246 to 252; read in the source; a unit test holds both examples), so the file would leak | stricter |
| **G9** Two or more `*` side by side, directly after a character that is not `/` and not at the start of the pattern, with no wildcard and no backslash before it, and directly followed by `/` (`a**/b`), by `\/` (`a**\/b`), or by the end (`x/a**`). Only in a pattern that has a slash other than one at its end. The end is looked for after one CR and the spaces at the end are taken off | plain stars, which stay in one folder; 2.56.1 too. 2.39.5 and 2.47.3 let them cross folders (measured) | ends the attempt. Not touched: `**/b`, `a/**/b`, `a*/b`, `a/**`, `?**/b`, and `a**`, `a**/` and `cmake-build-**/`, because there git compares the name alone and all versions agree | stricter |
| **G5** More than 12 groups of `*` in a line that is no comment (one group: stars side by side; `\*` counts too) | works | ends the attempt. I-00 compared with a limit of 16; 12 only refuses more. The work doubles with each group, and at 64 the crate silently says "no match" | stricter |
| **G6** NUL in the file | ends the pattern (measured) | ends the attempt; no text file has one | stricter |

## 4. Cases

| Case | What happens | Against git |
|---|---|---|
| Tracked file that a rule matches | Left out: the daemon does not read the index (section 6, point 5) | stricter |
| Tracked file that no rule matches, also `.env` | Copied; its content is in `.git` anyway | same |
| Source below the top of a repository | The daemon goes up by `..` from the held folder to the first repository (rule 3) or `.git` file. Only then it reads, from the top down: `info/exclude` and the `.gitignore` of each folder on the way. The `.git/config` of that repository is read for the words of the row on `include` only, and they are logged. To find a repository, each folder on the way first gets the bare test of rule 3, which opens nothing; then its `.git` is looked at. In a `.git` folder `HEAD` is opened, at most 256 bytes; one that cannot be read ends the attempt. No other file is opened. No repository up to the root: nothing above counts | same; stricter for an unreadable `.git/HEAD` |
| The source, or a folder on the way to it, is ignored itself | Ends the attempt, with its own log line: "the source lies in a folder that git ignores" | stricter |
| A folder on the way up is on another device than the source, up to and including the folder that holds the repository found | Ends the attempt. Git stops at the first change of device (believed), so it would not use that repository. To stop there too would lose outer rules without a word; to go across would let an outer `!name` bring back what the user's file ignores. All folders on the way count, not only the last: the way can leave the device and come back. Without a repository up to the root a change does not matter. A bind mount of the same device is no change, as in git. A btrfs subvolume below the top of a repository is one | stricter |
| The source is a `.git` folder or lies in one, at any level above it, the name in upper or lower case | Ends the attempt, with its own log line. Its content would be copied as ordinary files, with every token | stricter |
| The source is a bare repository or lies in one (the bare test of rule 3) | Ends the attempt, for the same reason. A folder with both a `.git` and the three names ends the attempt too: the source itself, and each folder on the way up, including the one where the repository is found. Otherwise a source such as its `logs` would be copied with every token. The search stops at the first `.git` that counts, so a worktree that stands inside a bare repository and has its own `.git` file, without the three names, is an ordinary source | stricter |
| A folder inside the source passes the bare test, whatever its name, for example `.bare` or `fixtures/x.git` | Judged by the rules like any folder. If it is not ignored, it is treated as a `.git` folder: the closed list and our `config` (section 5), which says `bare = true` here. If its `HEAD` holds neither a ref nor a commit id, or one of the three names is of the wrong kind (a link among them), it gets the refusing form of section 5. The list wins over everything below it, so a worktree that stands inside such a folder is left out. A layout with `.git` as a file that points to `.bare` works: `git log` runs through the file and inside `.bare` (measured) | stricter |
| The source is moved while the rules above it are read | Ends the attempt | stricter |
| `.git` is a link, at the source or on the way up | Ends the attempt, with its own log line. Git follows the link and goes on upwards if no repository is there (measured), so to stop at it would leak. The price: a checkout whose `.git` is a link cannot be a source | stricter |
| `.git` is a link in a folder inside the source | Top of a repository, as a `.git` file. If git sees no repository there, nothing leaks: the outer sets still count (rule 2) | stricter, or **copies more** by its `info/exclude` |
| `.git` is a file (worktree, submodule) | Top of a repository; git does not go on upwards from a file (believed). Its `info/exclude` lies elsewhere and is not read; one log line | **copies more** |
| `info/exclude` | Read in every repository. A link ends the attempt | same or stricter |
| `core.excludesFile` of the system and of the daemon's user | Read from `/etc/gitconfig`, `$XDG_CONFIG_HOME/git/config` (else `~/.config/git/config`), `~/.gitconfig`; the last one wins (order believed). Without a value: `git/ignore` in the same configuration folder. The value is an absolute path or starts with `~/`, with or without plain quotes; any other form ends the attempt. So does a tab or a CR inside the value, because git 2.43 reads a tab as a space and 2.47 keeps it (the CR by reading the code of git). Only the value that wins is checked for its form. Links are followed: the files are the owner's. A file that is not there: no rules. `HOME` and `XDG_CONFIG_HOME` count only if they are absolute paths; another value is treated as not set | same; a relative `XDG_CONFIG_HOME` can hide a file that git reads |
| Other lines of those three files | Other keys are skipped, with the lines that continue them. A comment that ends in a backslash does not continue (measured), so the next line counts. A section header that is not understood, or with a key behind it on the same line, ends the attempt | same or stricter |
| `include` in those files; `core.excludesFile`, `include`, `core.ignorecase`, `core.sparseCheckout` or a worktree configuration in `.git/config` | Not followed. The daemon looks for these words anywhere in the file, in upper or lower case, and writes one log line with the word. It does so for the repository of the source, for each nested one, for each bare one inside the source and for each one below `.git/modules`. In a `.git/config` above 256 KiB, or one that is no file, it cannot look; the log line then says that | **copies more** |
| `.gitignore` that is in the index but not on the disk | Not seen. A sparse checkout gives the log line of the row above; a skip-worktree flag set by hand gives none | **copies more** |
| Folder without git | Its `.gitignore` files and the user's file count all the same | stricter |
| `.gitignore` is a file | Read whole from one descriptor before any entry of its folder is judged. In the listing but gone when it is opened: ends the attempt. At a denied place its rules count, and its content is not in the copy | same |
| `.gitignore` is a link or a folder | Not followed, no rules (believed: as git) | same |
| `.gitignore` is a FIFO, socket or device | Never opened: ends the attempt | stricter |
| Other links; hard links | Judged by their own name, never by the target. `name/` does not match a link | same |

Upper and lower case count, as in git on Linux; macOS needs its own rule before it gets a profile.

**Limits**, each passed one ends the attempt. Measured by the backend-engineer on macOS: an ordinary large repository (100,000 entries, 500 lines of rules) costs about 1.5 s of processor time and 0.1 MB. Linux is still to be measured; a number that does not hold comes back to the architect.
- One ignore file: 256 KiB, 10,000 lines, 1 KiB a line. One configuration file: 256 KiB and 10,000 lines, no limit for a line, because a long token in `http.extraHeader` is ordinary and no line of it is matched as a pattern. Exception: a `.git/config` that passes one of its two limits does not end the attempt. We write our own, so such a repository only cannot be carried (section 5).
- One copy: 4 MiB and 100,000 lines of rules, 100 levels. The levels count from the top of the repository in which the source lies, not from the source and not anew in a nested repository.
- Time for all reading and matching of rules in one copy: 60 s, added up. The time of copying files does not count, so a large repository is not refused for its size. **G7:** the clock and a stop are asked before every single pattern, because one file of slow lines against one entry can take minutes. A call for one pattern cannot be stopped. With 12 groups the slowest one found took 0.11 s (16 groups: 2 s), with a path of 25 KB; this is no proof of the worst.
- Memory: at most 64 MiB more than the same copy without rules. No panic, because it ends the daemon.

**What a slow file does to others.** Reading and matching run on the thread of the attempt, the one that makes the copy, and never at admission, whose thread reads the commands for all. It holds no lock of the daemon meanwhile, so the session, the feed and the running attempts, which have threads of their own, go on. The price is one busy processor core for at most 60 s per attempt, outside the CPU limit of a worker, and at most `max_workers` such cores at once. The attempt also keeps its slot, so with `max_workers = 1` the node takes no other work in that time. Only a stop of the daemon ends it earlier today; the cancel of one execution (M4) must ask at the same place.

## 5. What is copied of `.git` (I-04)

A token can lie anywhere in `.git`: in `config`, in `logs/` after `git pull https://user:token@...`, in `worktrees/<name>/config.worktree` (all measured). So a closed list says what comes in, for every repository of rule 3, every bare one inside the source and every one below `.git/modules` at any depth:
- **Copied:** `HEAD`, `index`, `sharedindex.*`, `packed-refs`, `shallow`, `objects` without `objects/info`, `refs`.
- **Written by us:** `config`. Format version 0, or 1 with `objectFormat = sha256` if the source has that value; it is written from the recognised value, never from copied bytes. For a bare folder inside the source it also says `bare = true`, a fixed text of ours. So `git status` fails there as in the source; without it, git would show the files as deleted. Any other extension, `worktreeConfig` and `partialClone` among them, is not carried and gives one log line.
- **A repository that we cannot carry:** it has an entry `reftable`, a `refStorage` other than `files`, an `objectFormat` other than `sha1` and `sha256`, or a `config` that passes a limit of one file (section 4), is no file, or is not understood by our reader (the reader of section 4; it knows the headers `[name]`, `[name "sub"]` with git's escapes, and the old `[name.sub]`). A bare folder inside the source also counts here if it passes only the bare test and not the three signs of rule 3. This does not end the attempt. Nothing of its `.git` is copied. We write a `.git` in which git refuses to work: `HEAD` with `ref: refs/heads/.invalid`, empty `objects` and `refs`, and a `config` with format version 1 and the extension `notCopiedByWbDaemon = true`. Git refuses a version 1 repository with an extension that it does not know. Measured by the EM on macOS, inside an outer repository: `status`, `add`, `commit`, `stash`, `rev-parse` and `grep` end with 128 and "unknown repository extension found: notcopiedbywbdaemon"; `git diff` ends with 129 after the same warning, `git config --local` with 128. None went on to the outer repository; its index and `HEAD` did not change. I-9 repeats it on Linux. One log line. The working files are copied as always.
  - Why: a token of a `git pull` is in the files of `reftable`, compressed (measured). Without them, `git log` fails but `git status` ends with 0 and shows every file as added (measured), and an agent would believe it.
  - Not taken: no `.git` at all, because git would then use an outer repository.
- **Folders kept:** `.git/modules` and those on the way to a repository below it; without the first, `git status` of the outer repository fails (measured). Below it a folder that rule 3 calls "between" is only such a folder.
- **Links in `.git`** are judged by their own name, and their target is never read. A link named `index` is on the list and is copied as a link. A link named `config.worktree` is not on the list and is left out. A folder below `.git/modules` whose `HEAD` is a link is no repository for rule 3, so nothing of it is copied.
- Nothing else. A `.git` folder without a repository becomes an empty folder.

What the list breaks (all believed, except where noted):

| Left out or missing | Effect in the copy |
|---|---|
| `objects/info/alternates` (`git clone --shared`, `--reference`) | It names a folder outside the copy, so the objects are missing with or without it. Git fails where it needs them; one log line. The rest of `objects/info` is only caches, and `http-alternates` can hold an address |
| Objects of a partial clone that were never fetched | Git cannot fetch them without a remote. `git status` works as long as it needs none; reading such a file version fails |
| `MERGE_HEAD`, `rebase-merge` and the like | The merge or rebase is lost. Conflicts stay in the index, and a commit after them has one parent |
| `.git` as a file, or as a link inside the source | Copied as it is. That of a submodule leads to `.git/modules` and works; that of a worktree leads outside, and git does not work there, as today |
| Parts of a bare repository that is tracked, for example as test data | It looks changed: `config` modified, `hooks`, `info` and the like deleted. A test that uses them can fail |
| A worktree inside the source that points into `.bare` by a relative path | Git no longer works in it, because `worktrees` is not on the list (not measured) |
| A folder of `git init --separate-git-dir` inside the source | It has the three names, so our `config` says `bare = true`. `git status` through its `.git` file works in the source and fails in the copy (not measured) |
| `hooks`, `info` | No hook runs on a commit of the agent. Files that only `info/exclude` names count as untracked if the agent makes them |
| A submodule or nested repository that we cannot carry | `git status` of the outer repository can fail too |

**Price for the PM:** no remotes, user name, reflog, stash list or hooks; a merge or rebase in progress is lost. In a repository with the new `reftable` storage (not git's default), or whose `.git/config` passes a limit, git does not work in the copy at all. Files under a filter such as LFS, or under `core.autocrlf`, can look modified, and `git commit -a` then commits the converted content.

**Open after it:** the history, stashed content in `objects`, tokens in ordinary files such as `.gitmodules`, and a folder of git's files that lacks one of the three names, because it is no repository and is copied as ordinary files. The target of a `.git` link inside the source is closed too if it passes the bare test.

## 6. What the user learns

One log line on the node for each execution with the number of entries left out, no names; an ignored folder counts as one. The audit record gets the number through a new optional field `ignoredEntries` of `WORKER_STARTED`; that changes a frozen contract by addition, so it comes with M4. The warning of `grant`:

```
Warning: the agent can read everything that is copied. Files that git ignores are left out,
as far as this machine can tell; deploy/README.md lists the gaps. Copied are all other files,
also a .env that no ignore rule matches, and the .git folder with its history and stashes.
Settings, remotes and logs of git are left out; a token in a commit or a stash is not.
A folder that a policy adds as read-only is shown whole, ignored files included.
```

**For the PM: things to tell.** Point 5 and I-04 (section 5) are decided for the PM with the advisor ("Quyết định thay PM (advisor) 9"); the PM can reverse them.
1. The rows "copies more": worktrees and submodules with their own exclude list, included or repository-wide git settings, settings that ignore upper and lower case, sparse checkouts. The node logs what it sees, at most 20 lines for each copy; it does not see a skip-worktree flag set by hand or a relative `XDG_CONFIG_HOME`.
2. A daemon that runs as a service user (`wb-daemon.system.service`) reads the ignore file of that user, not the one of the person. Put such rules into the repository or into `/etc/gitconfig`.
3. `.git` comes in: every file that was ever committed, and what `git stash -a` kept (also ignored files).
4. A `.env` that no rule matches is copied, tracked or not. In `process` a `filesystem.deny` closes it; in `container` such an entry is refused until D-2 is built.
5. A tracked file that a rule matches looks deleted, and a commit of the agent can remove it. It is not hidden: its content is still in `.git`. Reading git's index would avoid that, at the price of a parser for a binary file of the repository in the daemon, outside the sandbox. Decided: it is not built. **Condition for M4 or later:** before anything takes over a commit or patch of the agent, it finds the deletions of files that were left out and does not apply them silently. For that the node keeps the names of all entries left out, not only the number; an incomplete list means that no deletion is applied. The condition covers the files of a tracked bare repository too: those left out, and its `config`, which we wrote and which must not be taken over as a change. This is built with that step.
6. `node_modules`, `target` and the like are ignored too. An agent that runs tests must install them again and needs the hosts for it in the policy. An ignored `CLAUDE.local.md` stays out, also with `repoAgentConfig = allow`.
7. A policy with a `readOnly` folder that is, holds or lies in the repository is refused from now on. A folder that a policy adds as read-only is shown whole, ignored files included.
8. Some folders cannot be a source any more: one whose `.git` is a link, a bare repository or a folder in a `.git`, one that git ignores itself, and one that is mounted from another disk into a repository. The log says which.
9. A bare repository inside the folder comes in like a `.git` folder, without settings, logs and hooks. If it is tracked, for example as test data, it looks changed (`config` modified, `hooks` and `info` deleted). A worktree that stands inside such a repository is left out completely. A worktree that points into a `.bare` folder by a relative path no longer works in the copy (not measured). Where the files of git were put apart with `git init --separate-git-dir` inside the folder, `git status` fails in the copy (not measured).
10. A repository with an ignore line such as `a**/b`, `a**\/b` or `x/a**` is refused (G9), because git before 2.52.0 reads it differently from later versions. Common lines such as `cmake-build-**/`, whose only slash is at the end, are not refused. The owner rewrites the line: `a*/**/b` for "at any depth", `a*/b` for "directly below", and `x/a*` for `x/a**`. The same holds for such a line in the user's own ignore file: until it is rewritten, every execution on the node is refused.

## 7. Criteria for the tests

- **I-1** `.env` in `.gitignore`: after the start in `process` and in `container` it is nowhere below the attempt. Control: without the rule it is there.
- **I-2** The daemon's own copy step (`ignored.rs`, not a probe) against real git: every row "same" of sections 3 and 4, each form of section 3 by itself, and 10,000 compared patterns generated with a fixed seed over a small alphabet with the special characters, `$`, `:`, tab, CR and backslash among them, a part of the files without a line end at the end. Sets have up to 7 members, with more weight on `-`, escaped characters and named classes; paths also get tails such as `]`, `]]` and `:digit:]`. A part of the patterns is spread over several levels at once: the user's file, `info/exclude` and more than one nested `.gitignore`, with negations across them (I-00 compared one level only). It runs against an old and a new git: 2.47.3 in job `linux`, 2.56.1 on the runner itself, 2.54 on macOS. A line that G4, G5, G6, G8 or G9 refuses would end the attempt, so the test leaves it out by a check of its own, makes another one and prints how many it left out. Paths with bytes that are not UTF-8 are asked with `git check-ignore`. The files and links that are missing equal `git ls-files -z -o -i --exclude-standard` on the source. Nested repositories: run in each, and only in trees where no outer rule matches inside, because git does not know the outer rules there (rule 2). Rows "stricter" are checked for what they say. Git and the daemon get the same home. The test prints the version of git and the pattern of a difference.
- **I-3** `filesystem.deny` on an ignored `.env` and on a file in an ignored folder, in `process`: the run completes, the place cannot be read, the profile stays, nothing else of that folder is there. In `container` it is refused as today.
- **I-4** Every "ends the attempt" of this file, and each limit passed by one: `worker.spawn_failed`, no worker, the profile stays, the next execution runs. A name with a line break is escaped in the log. Control: at the limit it runs. Among the cases:
  - The source is a `.git` folder, a folder in one, a bare repository, a folder in one; also a bare repository whose `HEAD` is a link, one whose `objects` is a link, a source with both a `.git` and the three names, and the folder `logs` of such a folder as the source. Controls: a source with an ordinary folder `refs` runs, and so does a worktree with its own `.git` file inside a bare repository.
  - `.git` is a link to a repository, and to nothing, each at the source and above it. Control: the same link in a folder inside the source runs, and an outer rule still holds there.
  - On Linux: a source on a tmpfs inside a repository, and a source on the device of the repository with a tmpfs between them. Controls: a bind mount of the same device runs, and a tmpfs without a repository above it runs.
  - A line above 1 KiB in the user's `~/.gitconfig` and in a `.git/config`: the attempt runs, and git works in the copy. A `.git/config` above 256 KiB, and one above 10,000 lines: the attempt runs, and git refuses to work in the copy (as for `reftable` in I-9). A `~/.gitconfig` above either limit ends the attempt.
  - A copy with 30 reasons for a log line writes 20 and one with the number 10, each with the id of the execution.
- **I-5** Slow patterns at the limits with 10,000 long names, and one copy whose rules reach the limit in total: time and memory stay within section 4, and a stop ends it within 2 s. Meanwhile a second attempt with a plain repository starts and completes.
- **I-6** Unit tests: random bytes as an ignore file and as a configuration, no panic; each guard with the examples of its row, both of G8 among them, and for G9 `a**/b`, `a**\/b` and `x/a**` refused, the last also with a CR and with spaces behind it, and `**/b`, `a/**/b`, `a*/b`, `a*/**/b`, `a/**`, `a**`, `a**/`, `cmake-build-**/` taken; a tab and a CR inside the value of `core.excludesFile` refused; no other use of `gix_` than the two calls; the configuration reader with `/etc/gitconfig`, its order, and a comment that ends in a backslash before `excludesFile`.
- **I-7** Source two folders below the top: the rules of the top and of the folder between hold, and an `include` in the `.git/config` of the top gives a log line. Above the source nothing else is opened, except `HEAD` in a `.git` folder on the way (rule 3); one that cannot be read ends the attempt. The bare test opens nothing, so an unreadable `HEAD` in an ordinary folder on the way does no harm. The same file is named by the user's file, `info/exclude`, the top and a nested `.gitignore`, once ignored and once negated in each: the order of rule 1 decides. With an empty `.git` on the way, the search passes it. With the source in an ignored folder, the attempt ends with that log line. A nested repository: its own `info/exclude` holds in it, and an outer rule still holds in it although an inner one negates it. 10C-18 stays green.
- **I-8** `readOnly` at, above and below the source, each also under a second name of the source (a bind mount): `policy_unsatisfiable` or, if only the walk finds it, `sandbox.setup_failed`; no worker. Control: a folder beside it runs.
- **I-9** (I-04) A token in `url`, in `http.extraHeader`, in `logs/` and in `config.worktree`, in the outer, a nested, a submodule and a bare repository inside the source (`.bare` behind a `.git` file, one with another name, and one whose `HEAD` is a link): found nowhere below the attempt, neither as bytes nor in a decompressed zlib block, and not by `git reflog`. Everything below each `.git` and each bare repository is on the list. `git log` works through the `.git` file and inside `.bare`, and `git status` fails in `.bare` as in the source. A bare folder with a link as `HEAD`, with a `HEAD` that holds no ref or id, or with a name of the wrong kind holds only what we wrote. `git status` works in the copy, also with a submodule and with SHA-256, and `git commit` with a name and address that the test gives. A `reftable` repository with a token of a pull, at the top and nested: its `.git` holds only what we wrote; `git status`, `git log` and `git commit` fail and name `notcopiedbywbdaemon`, and for the nested one the index and `HEAD` of the outer repository stay as they were. Control: the same search finds the token in the source.

**10C-19:** the text of the criterion stays true: its `readOnly` folder is `granted/ref`, beside the repository. In `t10c19` the case `below` (the entry `granted` holds the repository) becomes one refusal, and its third base and the read of the repository below `readOnly` go away. The second-name cases stay, and so does the translation in `sandbox/deny.rs`, as a second layer.

## 8. Tasks

| Task | Owner, tier | Files |
|---|---|---|
| **I-00** Crate check | done; the security-reviewer agrees, with G8 | None. Result: sections 1, 3, 4 and 5 |
| **I-01** Matcher, copy step, count, refusal of `readOnly`, `grant` text, unit tests | backend-engineer, critical, securityReview: true. First the two examples of G8 | `crates/wb-daemon/`: `Cargo.toml`, `src/ignored.rs` (new), `workspace.rs`, `safe_fs.rs`, `grants.rs`, `main.rs`, `supervisor/`; root `Cargo.toml`, `Cargo.lock` |
| **I-04** The closed list and our `config` | with I-01, same engineer | `workspace.rs`, `grants.rs`, `src/ignored.rs` (reader of the configuration) |
| **I-02** I-1 to I-5 and I-7 to I-9 from outside; `t10c19` | qa-engineer, critical, securityReview: true, starts with I-01 | `crates/wb-acceptance/tests/`: `d_ignored.rs` (new), `d_sandbox.rs`, `d_container.rs` |
| **I-03** The jobs count the new cases; the README lists the gaps and the service user | devops-engineer, standard, after I-02 | `scripts/sandbox-check.sh`, `scripts/container-check.sh`, `ci.yml`, `deploy/README.md` |

**I-04 is built together with I-01.** Both need the test of rule 3, the same place in the copy step and the same warning, so apart they mean two changes and two reviews of one function.

```rust
// ignored.rs. Opens nothing, except in `of_user`. `Err`: a limit, a stop, or what is not understood.
pub struct Rules { /* one set for each repository on the way; the last one is open */ }
impl Rules {
    pub fn of_user(env: Env) -> io::Result<Arc<Rules>>;
    /// A repository starts at `folder`. `exclude`: its `info/exclude`, empty if there is none.
    pub fn repository(self: &Arc<Rules>, folder: &Path, exclude: &[u8]) -> io::Result<Arc<Rules>>;
    /// The `.gitignore` of `folder`.
    pub fn below(self: &Arc<Rules>, folder: &Path, text: &[u8]) -> io::Result<Arc<Rules>>;
    /// `stopped` is asked before every pattern (G7): a stop of the daemon, or the 60 s of rule time
    /// are over. The caller adds up the time spent in `Rules`.
    pub fn ignored(&self, place: &Path, is_folder: bool, stopped: &dyn Fn() -> bool) -> io::Result<bool>;
}
// workspace.rs: `copy_repo` gives the number of entries left out, io::Result<u64>.
```

**Reviews.** Security-reviewer: rules 2 to 5, sections 3 and 5, the reading above the granted folder, the limits, the rows "copies more". Code-reviewer: no error becomes a plain copy.

**Other documents, changed with this:** ADR-0030; `WB-010-tasks-c.md` 3.1, 3.3, 4, 8 and 13; `WB-010.md`; 02 §3, 04 §8.2, §9.1 and §16, 08 §16. 06 §4 (`ignoredEntries`) follows with M4.
