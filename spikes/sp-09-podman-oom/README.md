# SP-09: proof of a kernel memory kill on podman (throwaway)

Throwaway spike code, not product code, not a workspace member. The number SP-09 was free (`spikes/` held 01 to 03,
branch `wip/sp-08-linux-sandbox` holds 08, no SP-09 in `docs/p0/10` §4). Section 4 of that document has no SP-09 entry yet;
this branch does not edit it.

**Never merge this folder or `.github/workflows/sp-09.yml` to `main`.** The workflow runs only for pushes of the branch
`wip/sp-09-podman-oom`. `workflow_dispatch` does nothing while the file is absent from the default branch, so the push is the
real trigger.

## Question

In the `container` profile on rootless podman (cgroup v2, runner of the job `sandbox-container`), after an agent exceeds the
memory limit, can the daemon's side get reliable proof that the kernel OOM-killed that container, when the worker (pid 1) is
killed too (main run 52224548743: the agent, then the worker about 1 ms later)? Podman's own `OOMKilled` mark is recorded
for each repeat but is not a candidate.

- **Candidate 1.** Arm a watch on the host and read `memory.events` of the scope (`oom`, `oom_kill`) on every wake. The wake
  sources are inotify on `memory.events` of the scope and of its `container` child, and a pidfd of pid 1. Record whether the last
  successful read saw `oom_kill > 0` before the scope was removed (`watch.py`).
- **Candidate 2.** A parent slice per attempt outlives the container (`--cgroup-parent`; the slice is started empty with `systemctl --user start`, so the parent is empty of processes
  after the container ends; if the runner refuses that, a transient service holds it and the `SHAPE` line says so).
  Read the parent's `memory.events` after the container is gone, at 0 s and at 10 s.

## Method

One container per repeat, with the options of `crates/wb-daemon/src/container/options.rs` as command line flags: memory 512 MiB,
memory plus swap 512 MiB (no extra swap), 256 pids, 1 cpu, no network, all capabilities dropped, `no-new-privileges`, read-only
root, `--userns keep-id`, a numeric user. No `oom-kill-disable`, no `oom_score_adj`. The image is the pinned Debian digest of the
`Dockerfile`. The host's cgroup parent is the podman default (`user.slice` below the user manager), as the daemon leaves it.

Pid 1 is `sp09-worker`. It waits for a gate file, holds about 100 MB, starts `tail -c 4000000000 /dev/zero` (the "agent", the
largest task, killed first), waits for it, then starts 40 `sp09-holder` processes of 12 MB each (the "second process" that keeps
touching new pages). The next kill must be pid 1, because the kernel kills the largest task and pid 1 is larger than any holder.

### Forcing pid 1 to be a victim, and why it is not exactly the wording of the task

A single second process that touches pages would be the largest task and would be killed instead of pid 1. So the second
process is a stream of small holders, each smaller than pid 1. The gap between the two kills is not 1 ms and is not known before the run: each line prints `gap_ms`
(the kernel log's own clock, previous `Killed process` line to pid 1's), and the tally keeps the minimum. The sizes are an estimate (a shell variable); `p1rss_kB` in each line shows what the kernel compared. A repeat where pid 1
was not killed is void (below), never a pass.

### Arming is after `start`, not before

The scope and its `memory.events` do not exist before the container starts. So the gate stands in for "before the worker runs":
`podman start`, read the host pid and the cgroup of pid 1 (`/proc/<pid>/cgroup`, never a built path), arm the observer (inotify
watches, pidfd, a first read), and only then the observer creates the gate file. The worker has done nothing before that. A real
daemon would have this same window (it learns the pid after `start`). Only the shape of the first repeat is printed (`SHAPE`);
a pid 1 whose cgroup is not `libpod-<id>.scope` (with or without `/container`) is void.

### Validity

A repeat is valid only if the kernel log shows `Memory cgroup out of memory: Killed process <host pid of pid 1>` (read with
`sudo dmesg` after the repeat; only the lines with `Killed process` and `oom-kill:` are looked at, and only in the smoke phase
are the lines of the container printed, as `OOMLINE`). The names in `victims=` come from the `oom-kill:` header lines that name
the container id (`?` if the kernel rate-limited the header); pid 1 is marked `[1]`. Observer failures (not armed) are void too.
A phase runs until it has the planned number of valid repeats or 1.5 times as many attempts. Fewer valid than planned is VOID, and `run.sh verdict` then exits non-zero.

### Output of a repeat

`R<n> valid= victims= gap_ms= p1rss_kB= scope_oom/kill= ctr_oom/kill= watch= exit= gone_ms= p0= OOMKilled= exit_code= p10=`

- `scope_oom/kill`, `ctr_oom/kill`: `oom` and `oom_kill` of the last successful read of each level (`-`: never readable).
- `watch`: `HIT` if a read after an inotify wake saw `oom_kill > 0`. `exit`: the read taken when pid 1's pidfd fired:
  `HIT`, `NONE` (read worked, `oom_kill` 0) or `GONE` (the scope could not be read any more).
- `gone_ms`: milliseconds from the death of pid 1 until the scope directory is gone (`-1`: still there after 10 s).
- `p0`, `p10`: `memory.events` of the parent slice (candidate 2) at the moment the scope is gone and 10 s later
  (`gone`: the slice is removed; `nofile`: no `memory.events`). For candidate 1, `-`. The line of a candidate 2 repeat is
  printed when its 10 s have passed.

Candidate 1 hit: any last successful read has `oom_kill > 0` (the `hit=` field of `watch.py`). Candidate 2 hit: the parent shows
`oom_kill > 0` at 0 s. A miss is a valid repeat without a hit. A pass of candidate 1 that rests on the `watch` read holds only for gaps at or above the
observed minimum; the `exit` read (taken when pid 1 dies) does not depend on the gap, so the tally also keeps `exit_miss`
(valid repeats whose `exit` read was not `HIT`), `gap_min` and `gone_min`. `unstable` in a tally counts valid repeats whose 10 s value
disagrees with the 0 s value.

## Phases (one job each, one runner each)

| Phase | Repeats | Observer for the verdict |
|---|---|---|
| `smoke` | 3 + 3 + 2 docker + 1 of each control | none; fails the run (and the other jobs do not start) if a kind has no valid repeat |
| `c1-idle` | 300 valid | candidate 1 |
| `c1-load` | 300 valid, one busy loop per core | candidate 1 |
| `c2-load` | 300 valid, under load, parent slice per attempt | candidate 2 |
| `docker` | 50 valid, rootful Docker of the runner | the `OOMKilled` mark (confirmation, not in the verdict) |
| `controls` | 50 valid each | both candidates, parent slice shape |

Controls (container A is observed; there must be no memory verdict for A): 1, a container below the limit (about 250 MB, ends with
code 0); 2, SIGKILL of pid 1 without OOM; 3, the same SIGKILL of A while a second container B in another scope hits the limit
(A is killed when B's `memory.current` passes 450 MB). A control is valid only if the kernel log shows no OOM for A (and, for 3,
shows B's pid 1 killed) and A ended as the control says (exit 0, or 137). A false hit is a valid control where candidate 1's
observer has `hit=1` or the parent of A shows `oom_kill > 0`. Controls use the parent slice shape; both observers run in them.

## Verdict rule (`run.sh verdict`, from the tallies of the jobs)

- Candidate 1 passes with 0 misses in 600 valid repeats (300 idle, 300 load) and 0 false hits.
- If candidate 1 has any miss or false hit, candidate 2 passes with 0 misses in 300 valid repeats and 0 false hits.
- If both fail: "no code, wording to the PM".
- Fewer valid repeats than planned (in a phase, or in a control) is VOID, never a pass. A run with `repeats` set by hand is VOID.

## Run

On the hosted runner only (the script refuses elsewhere). Push the branch, or: `spikes/sp-09-podman-oom/run.sh selftest` anywhere
(parsing and verdict on canned text, no container). The phase jobs use sudo (lingering, a delegation drop-in for the user manager
and its restart, `dmesg`) as `scripts/container-check.sh` does; they remove only containers and units named `sp09*` and the
drop-in. Needs: podman, Docker, `python3` 3.9 or newer (inotify through `ctypes`, `os.pidfd_open`), `systemd-run`, `dmesg`.

## Second trial: the tight gap (`smoke-tight`, `t1-idle`, `t1-load`, `t2-load`, controls, `verdict-tight`)

The first run passed, but the two kills were seconds apart (3.4 s for candidate 2, 6.2 s for candidate 1), not the ~1 ms of the
red production run (kernel log of main run 52224548743: the agent killed at 448.869370, the worker invoked the OOM killer itself
at 448.870206 and was killed at 448.870544, same scope; the worker held 720 kB, the agent 522 MB). A pass that rests on the
`watch` read only holds for such gaps. This trial forces the gap under 10 ms.

- **Why the second kill follows within milliseconds (the idea).** The OOM reaper frees only private anonymous memory of the killed
  agent; shared memory (shmem, mapped files) is freed when the process exits, some milliseconds later. The reaper then marks the
  agent as skipped. If the worker asks the kernel for a new page in that window, the cgroup is still full, the agent is no
  longer a candidate, and the only task left to kill is the worker. This is a guess that matches the production log (agent 522 MB,
  worker 720 kB); the trial tests it.
- **Shape (`sp09-worker tight:<cap KiB>:<step KiB>`).** `sp09-worker` waits for the gate and then becomes `sp09-tight`, a static
  C program (`sp09-tight.c`, built on the runner with `gcc -static`, so it runs in any image). Pid 1 forks the agent
  (`sp09-agent`), which maps 2000 MiB of shared anonymous memory and touches it page by page until the kernel kills it (it is far
  the largest task, hundreds of MB). At the same moment pid 1 loops: map a chunk of `step` KiB, touch every page, unmap the oldest
  chunk, never holding more than `cap` KiB (a few MB), so it always asks for fresh pages and stays small. If pid 1 is not killed
  within 20 s it prints to stderr and exits 3, never 0. (Versions that failed: 3000 steps of one chunk exited 0 after 12 MB; then a
  loop of shell variables grew to the limit and was itself the largest task, so the agent was never killed.)
- **Choosing the setting.** `smoke-tight` tries three settings, 5 valid repeats wanted each: A `tight:4096:4` (cap 4 MiB, step 4 KiB),
  B `tight:16384:4` (cap 16 MiB, step 4 KiB), C `tight:16384:64` (cap 16 MiB, step 64 KiB). It prints a `YIELD` line for each and
  `BEST valid=<n> setting=<mode>` (the most valid repeats; the first wins a tie), writes the setting to `best.txt`, and the job passes
  it to `t1-idle`, `t1-load` and `t2-load` as `SP09_TIGHT_MODE`. No valid repeat at all: `SMOKE-TIGHT VOID` and the later jobs do not start.
  A repeat line shows `agent_shmem_kB`, the shared memory of the agent when it was killed.
- **Logs of a void repeat.** Every invalid repeat prints the last 5 lines the container itself printed (`LOG[<name>] ...`,
  `podman logs --tail 5` or the Docker equivalent) before the container is removed.
- **What it cannot promise.** Whether the kernel kills pid 1 within milliseconds of the agent depends on the shared memory of the agent
  still being charged when the worker asks, which is the guess above. The shape may not force it; the trial then ends VOID.
- **Gap.** `gap_ms` is the kernel timestamp of pid 1's `Killed process` line minus that of the previous kill *in the same container*
  (a pid named in an `oom-kill:` header line with the container id). A kill with no earlier kill in the container has gap `-`.
  The tally counts, over all repeats where pid 1 was killed, how many had a gap under 10 ms, 10 to 99 ms, 100 ms or more, and not
  measurable (`gap_lt10`, `gap_lt100`, `gap_ge100`, `gap_none`).
- **Valid repeat for this trial.** pid 1 killed in the kernel log, observer armed, the agent (`sp09-agent`) killed first in the same
  container, AND gap under 10 ms. A phase runs until it has
  100 valid repeats or 300 attempts, and stops after 60 attempts without one valid repeat.
- **Phases.** `t1-idle` (100 valid, candidate 1), `t1-load` (100 valid under one busy loop per core, candidate 1), `t2-load` (100 valid
  under load, candidate 2), controls (the same `controls` phase as before: 50 each, container B hits the limit in the old shape,
  because only container A is judged). `verdict-tight` applies the first rule with 100 instead of 300: candidate 1 passes with 0 misses
  in the 200 valid repeats and 0 false hits; else candidate 2 passes with 0 misses in its 100 and 0 false hits; both failing gives
  "no code, wording to the PM". Fewer than 100 valid in any phase is VOID, never a pass, and the verdict step exits 1. The achieved
  number of tight-gap repeats is printed per phase, with the gap buckets.
- **Workflow.** A push runs only this suite. The first suite (`smoke`, `c1-idle`, ... `verdict`) runs only by `workflow_dispatch` with
  `suite = full`, so it is not repeated.

## Contract note for the EM

Candidate 2 sets `HostConfig.CgroupParent` to a per-attempt slice (if the `SHAPE` line says the slice needed a holding process, the daemon would need one too). `differs_cgroup_parent` in
`crates/wb-daemon/src/container/inspect.rs` expects `user.slice` for podman, so adopting it changes that comparison and the
daemon would own the slice's life (create before, remove after the last read). This spike changes no product file.

## Not covered

`bollard` and the API socket (the CLI is used with the same options), the real agent CLI, `Init`, the `/work` binds and tmpfs of the
daemon's options, IPC mode on podman (`--ipc none` is passed to Docker only), Docker Desktop and podman machine, hosts other than the hosted Ubuntu 24.04 runner.
