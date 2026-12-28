# WB-012 addition: `limit.memory` on podman when the kernel also kills the worker

Status: **open since 2026-12-28 for candidate 1** (advisor decision 26 in `docs/p0/00-gaps.md`; the security-reviewer read this file with the result of the third trial and accepts it with the changes of step 3 below). Written by the solution-architect, 2026-12-28. P7 stays closed. The hold on the `container` profile stays until section 6, P8, is done.

It opened because both are there:
1. A recorded decision that takes over the criteria of section 2 and the text changes of section 3: an advisor decision under approvals 46 and 50, or the PM. Decision 24 in `docs/p0/00-gaps.md` says "wait for the PM if no approved spec covers it", and none does. An advisor decision must therefore replace that sentence by name.
2. An SP-09 result for the candidate that is built, which
   - is not VOID, and is in the shape of the red run (kills a few ms apart). A verdict "passes only for gaps of ..., the production gap is not covered" does not open this draft;
   - counts its hits, misses and false hits with the rule of section 2: both counters above 0 in one read, at the one level named there. A result under any other rule does not open this draft;
   - has been read by the security-reviewer, together with this file.

## 1. The problem

On podman the kernel can kill the agent at the memory limit and, about 1 ms later, the worker in the same container (kernel log of `main` run 52224548743). A dead worker reports nothing and podman sets no `OOMKilled` mark, so the daemon records `worker.crashed`. The limit held; the code is wrong. `worker.crashed` may be retried, `limit.memory` never is (`docs/p0/09` §1).

Three `main` runs are red with this wrong code: 52104227392 and 52224548743 (`t12e10k_`), and 52244171949 (`t10d_the_limits_of_memory_and_of_the_size_of_a_file_hold`). The cause is confirmed for the second only and inferred for the other two.

What SP-09 has shown so far:

| Trial | Shape | Result |
|---|---|---|
| 1, run 52232981975 | seconds between the kills | candidate 1: 600 of 600; candidate 2: 300 of 300; no false verdict in 150 controls. Not the production shape |
| 2, run 52247209728 | 1 to 9 ms between the kills | **VOID**: 84, 52 and 48 valid repeats, 100 needed in each phase. No miss among them, no false verdict in 150 controls |
| 3, run 52266766625 | 0.8 to 10 ms between the kills | **Valid. Both candidates pass**: 0 misses in 631 repeats (candidate 1) and 366 (candidate 2), 0 false hits. The numbers for the shortest gaps are in section 5 |

Both trials used a looser rule than section 2: `oom_kill` above 0 was enough for a hit, `oom` was not asked for. So these numbers are not results under the rule of this draft. Neither candidate has passed in the production shape. Reading only when pid 1 dies missed 26 of 52 under load in trial 2, so it is not usable alone.

## 2. Criteria (letters are for this draft only; ids are given at approval)

"Kernel evidence" means: in **one** read, made by the daemon's side outside the container, `oom` and `oom_kill` are both above 0 in the `memory.events` of the one cgroup that carries this container's limit and nothing else. For candidate 1 that is the scope of the container (section 4, step 2), never the cgroup below it. For candidate 2 it is the parent of this attempt.

- **A** [behavior; SEC-15] Given a container attempt on podman whose memory limit is reached, when the kernel kills the worker too, the container ends with code 137, there is kernel evidence, no end event is stored and the daemon had no reason of its own to stop the attempt, then the attempt ends with `limit.memory`, a code that `docs/p0/09` §1 never retries. `WORKER_EXITED` still shows `SIGKILL`; the internal code of section 4 stands in no event.
- **B** [anti-pattern] Given a worker that is killed with SIGKILL from outside while the limit was never reached, when the attempt ends, then the code is `worker.crashed`. Code 137 alone never gives `limit.memory`.
- **C** [anti-pattern] Given an attempt without kernel evidence because (per case) `memory.events` is missing, unreadable or malformed; the watch could not be armed; the worker was killed before the watch stood; or the connection to the runtime was lost before the end was known (code 72), also when a read had shown a kill, when the worker is killed, then the code is `worker.crashed`. Nothing is guessed. For the first three cases the launcher mode writes one log line with a fixed word for the step, without a path and without kernel text. That line informs the operator; it is no evidence and nothing decides by it (section 4, step 4). A read error after a good read does not erase the good read.
- **D** [anti-pattern] Given an attempt that already has another end (per case: wall clock, cancel, shutdown, broken protocol, a worker that hangs, `limit.output`, too many denials, a full disk, a success that was held back for missing files, a stored end event), when the scope also shows an out-of-memory kill, then the result is the one that the daemon gives today and never `limit.memory` by this rule. A cancel exists in the daemon today only through a shutdown, and the guard `shutdown` covers it. Whoever builds the cancel by a user adds its guard to `contained::result`, with a test for this case.
- **E** [anti-pattern] Given two containers of the node at the same time, when one reaches its memory limit and the worker of the other is killed without reaching its own, then only the first ends with `limit.memory`.
- **F** [anti-pattern] Given an agent that writes kernel-like text to its output, or that makes files named `memory.events` in the workspace (per case), when its worker is then killed with SIGKILL from outside, then the code is `worker.crashed`. Separate case: a container program that itself exits with the internal code of section 4 gives `worker.crashed` too.
- **G** [anti-pattern] Given a kill because the whole machine has no memory left, when the limit of the container was not reached (`oom` is 0) and the worker is killed, then this rule does not give `limit.memory`.
- **H** [behavior; control] Given Docker, or an agent that alone is killed while the worker lives (per case), when the attempt ends, then the code is `limit.memory` by the rules that exist today, unchanged.
- **I** [anti-pattern] Given kernel evidence and a container that ends with any code other than 137, when the attempt ends, then the code is the one that the daemon gives today.

**Known remainder of A.** The evidence says that the limit was reached and that a process of this container was killed for memory. It does not prove that the one caused the other, and it does not say which process it was. So if any process of the container was killed for memory earlier in the attempt, the limit was reached at some time, and something outside the daemon kills the worker later, the code is `limit.memory`. A worker that had lived to its end would have reported the same code (`WB-010-tasks-d.md` 1.6). The rule for `process` (`Leaf::passed` in `limits.rs`) reads the same two counters and has the same remainder today.

**The word `oom` in the definition.** G needs `oom` above 0 at the level of the scope; at the worker's own level it stays 0 on podman (`WB-010-tasks-d.md` 1.6). Observed so far: in trial 2 of SP-09 the scope showed `oom` above 0 in 184 of 184 valid repeats and 0 in all 150 controls, and the red run 52224548743 showed `oom` 4 at the parent against 0 at the leaf. This is an observation from a run whose verdict is VOID, not a proof; the next run prints it again. If it is ever 0 at the scope with a kill at the limit, this draft goes back to the architect and the security-reviewer, and `oom` is not dropped silently.

## 3. Which accepted text changes

No accepted criterion changes: 12E-10 names no end code, 12E-11 already expects `limit.memory` in `container`, and `docs/p0/08` §15 asks for the "right error code". No test assertion becomes weaker. But this is **not** a pure addition: it removes a known limit that was accepted with WB-010 part D ("Quyết định thay PM (advisor) 8"). These places change with the code, not before. Rows marked (1) hold for candidate 1 only.

| Place | Today | After |
|---|---|---|
| `WB-010-tasks-d.md:187` | On podman it is `worker.crashed` with `signal`; such a run can be tried again | `limit.memory` with kernel evidence; without it as today. "The daemon does not guess from code 137" stays |
| `WB-010-tasks-d.md:468` | Known limit: recorded as `worker.crashed` | Limited to "when there is no kernel evidence" |
| `WB-010-tasks-d.md:470` and `WB-010.md:541` | Whole machine out of memory and the agent killed: `limit.memory`, not tried again | The same narrowing as `docs/p0/08-security-sandbox.md:810` below |
| `WB-010-tasks-d.md:55` (1) | The worker never ends with 71 or 72; if the container does, the mode exits with 70 | 71, 72 or 73, and what 73 means |
| `WB-010-tasks-d.md:61` (1) | Seven calls before hello; the hello limit is 80 s | Eight calls; 90 s |
| `WB-010-tasks.md:659` (1) | 80 s, seven calls | 90 s, eight calls |
| `WB-010.md:540` | The same limit, first half of the line | The same narrowing |
| `docs/p0/04-daemon-worker-process.md:366` (1) | 80 s, seven calls | 90 s, eight calls |
| `docs/p0/04-daemon-worker-process.md:368` (1) | Codes 70, 71 and 72 of the mode | Also 73; 70 when the container itself ends with 71, 72 or 73 |
| `docs/p0/04-daemon-worker-process.md:447` | No end event and a signal: `worker.crashed` | Except a memory kill with evidence in `container`: `limit.memory`. Docker's mark is such an exception already, and the row does not say so |
| `docs/p0/08-security-sandbox.md:318` (§5), last sentence | When the worker is killed, only Docker tells that memory was the reason | On podman the daemon reads it from the cgroup |
| `docs/p0/08-security-sandbox.md:809` (§16) | The same limit; may be run again | The same narrowing, and the line on lost files below |
| `docs/p0/08-security-sandbox.md:810` (§16) | Whole machine out of memory and the agent killed: `limit.memory`, not run again | That holds when only the agent dies. When the worker dies too: `worker.crashed` on podman. On Docker the mark decides; not measured for this case |
| `docs/p0/09-error-handling-observability.md:41` | `limit.memory` also comes from the worker, when the worker lives | Add: when the worker is killed too, the daemon gives it, from Docker's mark or on podman from kernel evidence |
| Comments `container/mod.rs:27-29` (1) and `supervisor/contained.rs:69-70` | Seven calls; the mark of Docker only | With the code, in P3 |

**The line that `docs/p0/08` §16 keeps:** when the worker itself is killed for memory, the files that it had not announced yet are lost on both runtimes, whatever the code. The worker announces its files only at its end, so in practice these are all files of the attempt. An agent can cause this on purpose by filling the memory.

`WB-010-tasks-d.md:276` was proposed for this list and is left alone: section 2.3 there records what task D-03 built, and that stays true.

What a user can notice: the code of such an attempt. No retry code runs yet, so nothing changes in retries today; once it runs, such an attempt is not retried. The retry class of `worker.crashed` and of `limit.memory` does not change. The reply to 12-PM-2 is not needed for A to I, and A to I do not answer it; 12E-11 still waits for it.

**Tasks that are not idempotent.** For them the change is larger. After `worker.crashed` with a spawned worker the task is suspended and a person decides (`docs/p0/05` T8, §6.3). `limit.memory` fails the execution and the task at once, with an audit record `policy.violation` (`docs/p0/05` §6.2, `docs/p0/09` row 11). The text of T8 names `WORKER_EXITED` and any `EXECUTION_FAILED` of the daemon, so read alone it covers this case too.
- Reading of the architect: the class of the code is looked up first. A code of the class `policy` goes to E9 and T12; T8 is for results that are unknown, and here the reason is known. `WORKER_EXITED` alone decides nothing, because the daemon's `EXECUTION_FAILED` follows it. Nothing runs twice under either rule.
- This is not new with this draft: Docker's mark, `limit.processes` and the memory watchdog have the same case today.
- Owner: the solution-architect makes T8 say this before the retry code of M5 is built. It does not block P3. The PM is told, because a person is no longer asked in this case.

## 4. Design

Common to both candidates:
- Only podman. The rule for Docker's mark in `contained.rs` is not touched.
- `contained::result` stays the only place that decides. `limit.memory` needs all of: kernel evidence, the container seen as ended with exactly 137, and every guard that the Docker rule has today (`end_stored`, `full`, `held_back`, `stopped_for`, `shutdown`).
- Not used: `OomKillDisable`, `OomScoreAdj`, a higher memory or swap limit, the kernel log, a counter shared with other containers.

### Candidate 1: a watch in the launcher mode

1. **When.** In `launcher::run`, after `started()` and before the thread that forwards stdin. There the launcher mode asks the runtime for the pid of the container and opens a pidfd. The worker starts no agent before it gets `Start` over stdin, so no agent memory is taken before the watch stands.
2. **Which cgroup.** It reads the cgroup path of that pid. The level is the ancestor whose last path component is exactly `libpod-<full id>.scope` and whose own `memory.max` equals the limit that was asked for. The child `container` below it has the same `memory.max` and a path that also holds the id, but there `oom` stays 0: its counters are never used. No such ancestor, more than one, or any other shape: no evidence. Then the pidfd must say that the process still lives, so a reused pid is never followed.
3. **Reading.** It keeps `memory.events` of the scope open and sets two inotify watches, on `memory.events` of the scope and on that of its child `container`, as the observer of SP-09 did; the trial does not cover a design with one watch. The child only wakes the reader: its counters are never read and are never evidence. Each wake reads the scope. If either watch cannot be set, that is a failed arming. It reads once after arming. It reads again at each event and once more when the pidfd reports the end. The first read that is kernel evidence is kept. Counters of two reads are never combined.
4. **A failed step.** The attempt still runs, there is no kernel evidence, and one log line names the step with a fixed word (criterion C). It never returns `End::Failed`: that is code 71, which says "sandbox not built" and withdraws the profile. After `started()` a panic is code 72, as today, and the daemon then ends a healthy attempt; so the watch has no path that panics, its thread is started with `Builder`, and a thread that does not start is a failed arming. A failure to arm is written before stdin is forwarded, so before any output of the agent. A line about a later failure can be lost: the daemon passes on only the first MiB of this stream (`STDERR_MAX`), and the container's output shares it. The container can also write the same words. Both are harmless, because the line only informs the operator.
5. **The channel.** After the container is seen as ended, the launcher mode waits until the watch has done its last read, with a fixed time limit. Only then does it choose the code. If the limit passes, evidence already kept counts; otherwise there is none. **Proposed limit: 1 s**, and it waits only when the container ended with 137 and a watch was armed. The wait has a time limit of its own and is never a plain `join`. A shutdown that arrives inside this second gives `node.shutdown`; that is accepted.
   - Normally the wait is almost nothing: pid 1 is dead before the runtime says "ended", so the last read is already due.
   - It breaks no clock of the daemon. The drain time (1 s) starts only when the launcher mode itself has ended. A worker that sent its end event has 10 s to exit before it counts as hung, and 1 s fits in there. An attempt without an end event has only the clocks for hello, wall clock and stop; if one of them runs out during the wait, the daemon kills the launcher mode as today and its own reason wins (criterion D).
   - It adds at most 1 s to the end of an attempt whose worker was killed, and nothing to any other.

   When the container ended with 137 and there is evidence, the launcher mode exits with a new internal code, proposed 73. `ending()` maps a container's own 73 to 70, as it does for 71 and 72, so the code can only come from the launcher mode. Not used as a channel: stderr (it carries the container's output) and the attempt directory (the agent writes there).
6. **The daemon** turns 73 into `SIGKILL` before it decides, in every case, also when a guard wins or the state does not fit. So 73 reaches no event, and without a match the reason is `signal`, as today. The log line of the raw exit status in `supervisor/attempt.rs` shows the mapped value too, or the engineer says why it stays.
7. A launcher mode that the daemon killed sends no code, so the daemon's own kill gives no evidence.
8. The probe arms no watch: it runs no agent, and its verdicts stay as they are.

Cost: one more runtime call before `Hello` (`RUNTIME_CALLS` 7 to 8, so the hello limit is 90 s), one watch per attempt. No new dependency is expected: `rustix` is there, perhaps with one more feature. No ADR.

### Candidate 2: what differs

- Each attempt gets its own parent cgroup, named from the worker id. The daemon reads its `memory.events` after the container is gone and before it removes the parent. There is no race with the end of the scope, no watch and no code 73, and it also works when the launcher mode was lost.
- `inspect` compares `CgroupParent` with the fixed `user.slice` today (`differs_cgroup_parent`). It would compare with the exact name of this attempt, which touches an accepted check.
- The parents need creation, removal, and a cleaning round after a crash of the daemon. The probe must prove that the parent can be made; decide then whether a machine where it cannot offers no `container`.
- Criterion C changes: the case "code 72" would then have evidence.
- It needs an ADR (layout of the cgroups on the node, cleaning) and a new read by the security-reviewer.

**Choice: candidate 1** (decision 26, 2026-12-28), because it passed and changes no option of the container. If the product test of A (P4) misses once on podman, that is recorded and not repeated, and candidate 2, which also passed, is taken through its ADR (P7). If neither passes, nothing is built, and the wording of 12E-11 for podman goes to the PM.

## 5. What stays unsolved

- **The evidence files of that attempt are still lost**, on both runtimes (section 3). The events recorded before stay. Only the code becomes right.
- After a restart of the daemon the attempt ends `worker.orphaned`, as today.
- **The timing is proven only statistically, and only by SP-09.** The hosted test of A proves the wiring from the counter to the code, not that the race is always won.
  - No miss in N valid repeats bounds the miss rate at about 3/N (95%). That holds only for the mix of gaps in that sample. The red run had a gap of about 1.2 ms, so what counts for production is the group of repeats under 2.5 ms, with the bound from **its own** count.
  - The running trial asks for at least 20 valid repeats in that group under load. With no miss in exactly 20, the miss rate there can still be about 14%. A bound of 5% needs about 59 repeats without a miss, 1% about 299.
  - The trial uses its own observer, not the launcher mode. A pass says that the counters can be read in time from outside. It does not say that our code does it as fast.
- **Numbers of the third trial** (read from its `VERDICT` and `SUMMARY` lines, not from the colour of the run):

| Phase | Valid | Misses | Valid under 2.5 ms | Misses under 2.5 ms | 95% bound under 2.5 ms, from its own count |
|---|---|---|---|---|---|
| Candidate 1, idle | 252 | 0 | 87 | 0 | 3.4% |
| Candidate 1, load | 379 | 0 | 77 | 0 | 3.8% |
| Candidate 2, load | 366 | 0 | 54 | 0 | 5.4% |

  Run: 52266766625. False hits in the controls: 0. Verdict: candidate 1 passes (0 misses in 631 valid repeats); candidate 2 passes too. Smallest gap 800 microseconds under load; the red run had 1174.
  - At the gap of production (under 1.5 ms, under load) candidate 1 has 30 hits in 30 repeats. So the miss rate there can still be about 9.5% (95%), not the 0.5% of the whole sample. A miss gives the code of today, `worker.crashed`.
  - The read at the death of pid 1 alone missed 186 of 379 under load. Only the watch that is armed before counts.
  - The column "misses of candidate 2" in the shards of candidate 1 is not a result: the parent cgroup exists only in the phase of candidate 2.
- Other podman versions, an ordinary Linux machine and arm64 are not measured.

## 6. Tasks

P1 and P2 change no product code and are not blocked by this draft. P3 to P7 wait for both conditions of the status line. All files under `crates/wb-daemon/src/` belong to P3 alone.

| Task | Owner | Files | Tier | Security review |
|---|---|---|---|---|
| P1 Larger SP-09 run with a fresh sample, under the rule of section 2 | devops-engineer | the spike and its workflow, on the throwaway branch only | standard | yes |
| P2 Kernel diagnostics for `t10d`; both kills attributed to the scope in `t10d` and `t12e10k_` | qa-engineer | `crates/wb-acceptance/tests/d_container.rs` | standard | yes |
| P3 Candidate 1: the watch, code 73, the decision, unit tests, the two comments of section 3 | backend-engineer | `container/oom_watch.rs` (new), `container/launcher.rs`, `container/mod.rs`, `container/inspect.rs`, `container/probe.rs` (only if `End` changes), `supervisor/contained.rs`, `crates/wb-daemon/Cargo.toml` | critical | yes |
| P4 Forced worker kill and the controls, both runtimes | qa-engineer | `d_container.rs` (after P2), `crates/wb-acceptance/examples/fake_worker.rs` | critical | yes |
| P5 New keys and the count of the job | devops-engineer | `scripts/container-check.sh`, and `scripts/pipeline-check.sh` if its fixtures need it | mechanical | yes |
| P6 The text changes of section 3 | solution-architect | every document in the table of section 3 | standard | yes |
| P7 Candidate 2 instead of P3, only if chosen: ADR first, then a new split | solution-architect | `docs/adr/` (next free number) | critical | yes |
| P8 The tight shape of SP-09 through the launcher of the product, on the throwaway branch, after P3 and P4: 0 misses in at least 59 valid repeats under 2.5 ms (a bound of about 5%) | devops-engineer | the spike and its workflow, on the throwaway branch only | standard | yes |

**P1 in detail.** Hits, misses and false hits of both candidates follow the rule of section 2. `oom` and `oom_kill` of the scope and of the child are printed; the child never makes a hit. A VOID verdict ends the job red. Nothing of trials 1 and 2 is added to the new sample.

**P2 in detail.** No assertion is removed or loosened; `limit.memory` stays required, so both tests can stay red until P3.

- `t10d`: hold the agent with its existing `wait` step before `alloc`, record the container id and its scope, then release it.
- **Start marker:** the last line of the kernel log, with its time stamp, read just before the agent is released. It is compared and never printed. Afterwards only lines behind it count. If the log cannot be read, was empty, or no longer holds that line, it counts as unreadable. Nothing is written to the kernel log.
- **Counting:** each `Killed process` line since the marker is one kill. It is paired by pid with its own `oom-kill:` line.
- **Ours** is a kill only if its `oom-kill:` line has `constraint=CONSTRAINT_MEMCG` and an `oom_memcg` that is exactly the scope of this container. `task_memcg` and `cpuset` never decide.
- **Forged names:** a process chooses its own name, and the name stands in both lines. So `constraint` and `oom_memcg` are read only from the part before the first `task=`. The pid stands behind the name in the `oom-kill:` line: it is read from the fixed end of the line (`,pid=<n>,uid=<n>`), and in the other line directly after `Killed process`. A line that does not fit this form attributes nothing.
- **Unattributed:** a kill without its `oom-kill:` line (the kernel limits the rate of those) or with any other `oom_memcg`, the child of the scope included.
- **Use in `t12e10k_`:** its branch for an unreadable parent allows at most one host kill today, so it would stay red after P3 when the worker is killed too. The count may stand in for that limit only when the log was readable, every kill since the marker is ours, and their number equals the growth of the host's `oom_kill`. In every other case the limit of one host kill stays. The branch for a readable parent stays unchanged. In `t10d` the same check is new and only adds strictness.
- **Printing:** only on a failure, only filtered OOM lines, only since the marker, at most 60 lines in all, behind `guard_machine()`. Kills outside the scope are printed as a number only. `KillEvidence` prints more than this today (60 lines from each of two sources, without a marker) and is narrowed for both tests.
- Both tests run under `machine_lock()`. Unit tests with made-up log text, on every system: a forged name with `oom_memcg=` or `pid=` in it, a missing `oom-kill:` line, a kill in another scope, a kill of the whole machine, a lost marker.

**P3 in detail.** Covers A to I. Unit tests (also: a wake of the child alone leads to a read of the scope; a watch that cannot be set on the child is a failed arming):
- both levels with the same `memory.max`: the scope is taken, and evidence only in the child gives none;
- a path without the scope, with the id in another component, with two such components, with a wrong `memory.max`; a process that is dead before arming;
- `oom` or `oom_kill` alone, and each of them in a different read; missing, malformed and later unreadable `memory.events`;
- each end of D against evidence; 137 without evidence; evidence with another code; evidence and then code 72; a container that exits 73;
- 73 in no event, also when a guard wins; an arming failure is never code 71 and withdraws no profile; its log line is the fixed word only;
- a slow watch: the last read brings the evidence after the container is seen as ended but within the limit (73); the watch never finishes, with evidence already kept (73) and without (`SIGKILL`, no 73), and the launcher mode ends at the limit in both; no wait for a code other than 137 or without a watch;
- the order started, arm, read, forward stdin, with the line of a failed arming before the first byte of stdin; the call count against `RUNTIME_CALLS`; the probe arms nothing.

**P4 in detail.** Uses the scripted worker that `d_container.rs` already runs in its own test image, with a new step: a child takes memory, and after its death pid 1 goes on taking it. This makes the worker the victim without a test switch in the product.
- **A proves its own shape.** The test asserts from the kernel log, with the helpers of P2, exactly two kills in this scope, first the child and then the worker by its host pid; and `SIGKILL` in `WORKER_EXITED` with no end event of the worker. Without this it can pass when only one process was killed.
- A does not prove the tight timing: the kill of the child gives the evidence long before the worker dies. P8 measures that. The hold on the `container` profile ends with P4 and P8 passed and `t10d` and `t12e10k_` green on podman, by a recorded decision.
- In `t12e10k_` a stale sample of the parent can show one kill when two happened, and then the branch "the parent counted" fails although both kills are ours. P4 enters that branch only when the parent was readable after the end.
- On podman B, E and F are only worth something if the watch stood. Docker has no watch, so there they run without this proof. On podman each proves it in the same test, before the kill: from outside, the launcher process holds `memory.events` of exactly this scope open and has a watch on that file and on that of its child (`/proc/<pid>/fd` and `fdinfo`). E proves it for both containers. If it is not seen, the test fails; it is not skipped. If P3 chooses another kind of event than inotify, P3 and P4 agree first on how it is seen from outside.
- B: SIGKILL through the runtime. E: two containers. F: each forgery, then a real SIGKILL from outside, so that the container ends with 137; exit code 73 is a case of its own. H: on Docker.
- C, D, G and I are proven by unit tests. G has no hosted proof, because no test may exhaust the runner's memory.

**For the security-reviewer:** where the evidence is read and that the agent cannot reach it; the level and pid checks of step 2; code 73 as a channel; no path or kernel text in events or in the log line; what P2 prints. **For the code-reviewer:** the order of steps 1 and 3; the end of the watch thread; that P2 loosens nothing.

Not runnable on a Mac: P1, the container tests of P2 and P4, and the Linux half of P3. The proof of P2 to P4 is the hosted job `sandbox-container`.
