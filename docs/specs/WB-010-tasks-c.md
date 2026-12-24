# WB-010 tasks, part C: the `process` profile on Linux

Split written 2026-12-25 by the architect. Status: revised the same day with the security review. C-01 and C-02 may start. The security-reviewer has agreed to C-03; it starts when C-01 is done and the measurement of section 9 is known. Scope: criteria 10C-01 to 10C-21 of `WB-010.md` only. Nothing here was built or run by the architect.

Numbers such as "10.6" and "section 14" mean `WB-010-tasks.md`. "The launcher" is the internal mode of `wb-daemon` of ADR-0029 point 2. Three words mark how sure a statement is:
- **measured**: SP-08 saw it on the hosted runner;
- **believed**: known from the documentation or the source of the kernel, not tried here;
- **open**: nobody knows yet. Section 9 says which test answers it.

New in total: one AppArmor file, one module in `wb-domain` (C2 hash changes), one field in the open contract C7, one file `grants.toml`, one command `grant`, three third-party crates (`landlock`, `seccompiler`, `libc`). No new binary, workspace member, migration, route, permission, proto field or error code. No new ADR: ADR-0029 already decides the shape. C1 and C3 to C6 stay.

What does not change: only the test feed of 10.1 starts a worker. A normal build still has no feed before M4.

## 1. Order of the start

### 1.1 In the daemon, before the launcher

One thread per attempt does all of this, and the same thread starts the launcher. That thread lives until the launcher is collected. This is a condition, not a style: the kernel sends the parent-death signal when the *thread* that started the child ends.

| # | Step | If it fails |
|---|---|---|
| 1 | Admission: the steps of 10.2, plus step 5 with the real profile, plus consent and the always-blocked list (section 4), plus the deny rules of 3.3 | `TASK_REJECTED` with the reason of the step. No process, no workspace |
| 2 | The set of denied files (3.3). Then workspace, plain copy (without the content of denied files), agent configuration moved away (10.7) | `worker.spawn_failed` (`workspace`). A failure or a hit of the set: `sandbox.setup_failed` (`setup`) |
| 3 | The denied places of 3.3 looked at again: each exists in the copy or in the `readOnly` folder, with the same type, and no part of its path is a link | `sandbox.setup_failed` (`setup`) |
| 4 | Proxy listener on a Unix socket in `run/` (section 5) | `sandbox.setup_failed` (`setup`) |
| 5 | Self-check targets proven from outside: a probe file in the data directory, outside `work/`, is written; a TCP listener of the daemon on a loopback port is connected to. The listener stays open until the worker has ended | `sandbox.setup_failed` (`setup`) |
| 6 | Cgroup for this worker, if the daemon has a delegated subtree (section 6) | `sandbox.setup_failed` (`setup`). Without a delegated subtree this step does not exist |
| 7 | Worker stream, record, line `spawned` (10.3) | As 10.6 |
| 8 | Start of the daemon's own executable in launcher mode: resolved path, empty environment, three pipes, arguments of 1.4. Not in a process group of its own, as 10.6 does today: a group leader cannot call `setsid` | `sandbox.setup_failed` (`setup`), `workerSpawned` false |

**Which failures withdraw the profile.** A failure in the steps 2 to 7 does not: it can come from the input of one execution, and one bad policy must not turn the node off. After a failure in step 8, code 71 or exit 30, the daemon takes the profile out at once and runs the probe of 1.5 right away. If the probe passes, the fault was in that execution and the profile comes back; else it stays out until the next probe.

### 1.2 In the launcher

It needs no privilege on the machine. The only thing that the machine must give is the permission to create a user namespace: on Ubuntu 24.04 the AppArmor profile of ADR-0029 point 4. The capabilities that the mounts need exist only inside the new user namespace, and all of them are dropped before the worker starts.

It is one process with one thread until step 5, and two after it.

| # | Who | Step |
|---|---|---|
| 1 | Outer | Refuses uid 0 and effective uid 0. Checks every argument. Closes every descriptor above 2. New session (`setsid`) |
| 2 | Outer | Joins the cgroup of this worker, if one was named. Before the namespaces, because afterwards the cgroup tree is not reachable |
| 3 | Outer | Creates the user, mount, pid, network, IPC and UTS namespaces. Maps its uid and gid to themselves, never to 0; `setgroups` is denied first |
| 4 | Outer | Sets the parent-death signal to SIGKILL, *then* compares its parent with the pid that the daemon gave. A different parent means that the daemon is already dead: it exits. (After step 3, because a change of credentials can clear the signal; believed) |
| 5 | Outer | Opens a pipe, close-on-exec at both ends, and forks. The child is process 1 of the new pid namespace. The outer process then closes its descriptors 0 to 2, empties its capability sets, sets `no_new_privs`, and only waits |
| 6 | Inner | First closes its own copy of the outer process's end of the pipe; otherwise the pipe would never show a death. Sets its own parent-death signal, then looks at the pipe: if the other end is closed, the outer process is dead, and it exits. (It cannot compare a parent pid: that is 0 inside the namespace) |
| 7 | Inner | Makes all mounts private. Builds the new root on an empty tmpfs from the list of 3.1. A source of the list that is marked mandatory and is missing is an error |
| 8 | Inner | Puts the masks of 3.3 on the denied places. It opens each target itself, one component at a time, and follows no link. Sets read-only recursively, with `nosuid` and `nodev` |
| 9 | Inner | Mounts a new `/proc`, changes the root, detaches the old root, makes the new root read-only, changes to `/work/repo` |
| 10 | Inner | Brings the loopback interface up |
| 11 | Inner | Limits: core size 1 byte, `maxFileBytes`. (0 would not stop a machine whose core dumps go to a program; 1 stops both ways. Believed.) The signal of the file limit (`SIGXFSZ`) is ignored, so that a write fails with `EFBIG` as 08 §5 says; worker and agent inherit both. The limit then also holds for the files of the worker, among them the transcript: it must treat `EFBIG` there like its own cut |
| 12 | Inner | Empties the bounding set. Sets `no_new_privs`. Applies Landlock; anything but "fully enforced" is an error. Empties the other four capability sets |
| 13 | Inner | Closes every descriptor above 2 again. Applies the seccomp filter (section 2). It is the last step before the start of the worker |
| 14 | Inner | Executes `wb-worker` next to the daemon's own resolved path, with the environment of 1.4. It accepts no other program: the path is not an argument |

**Failure in steps 1 to 14.** Nothing is skipped and nothing is retried. The process writes one line to stderr with the fixed name of the step and the number of the error, never a path, and exits with code 71. The outer process passes that code on. The daemon records `EXECUTION_FAILED` `sandbox.setup_failed` (`setup`) with `workerSpawned` false, withdraws the profile as said above and deletes the workspace. Code 71 is new in the table of 04 §11. The worker never uses it.

**End of the outer process.** It leaves only after process 1 was collected. If the worker exited, it exits with the same code. If a signal killed the worker, it ends itself with the same signal, so the table of 10.6 stays as it is.

### 1.3 In the worker, after its start

| # | Step | If it fails |
|---|---|---|
| 1 | First lines of `main`, before a thread exists and before stdin is read. First the guard of part B (`inherited.rs`) marks every inherited descriptor above 2 as close-on-exec. In `run`, a list of descriptors that cannot be read (`/proc/self/fd`) ends with exit 30, not 70 as in part B: in the sandbox it means that the sandbox was built wrong. Then it tries `unshare` without a flag and keeps the result for item 3. Then `no_new_privs`, `PR_SET_DUMPABLE` = 0, the same filter again | Exit 30 |
| 2 | `Hello`, with its own pid. The daemon expects 1 in `process`, and the pid of the child only when the isolation is skipped | Daemon kills: `worker.crashed` (`protocol`) |
| 3 | Reads `Start`. Its worker id must equal the one of its argument (1.4) | Exit 31 |
| 4 | Checks the hash of the snapshot. Moved before the self-check, because the deny entries come from the snapshot | As today |
| 5 | Self-check: the list below | Exit 30, no event |
| 6 | Relay: a listener on `127.0.0.1` inside the namespace, passed on to the proxy socket | `runtime.unavailable`, as other internal starts |
| 7 | `EXECUTION_STARTED`, then the agent | As today |

Self-check, all of it on Linux, each time:
1. The blocked path and the blocked address of `Start` (as today; what makes them meaningful is step 5 of 1.1).
2. From `/proc/self/status`: `NoNewPrivs` 1, `Seccomp` 2, five empty capability sets.
3. The number of filters (`Seccomp_filters`) grew, across step 1, by exactly the number of programs of section 2. Without this line a worker that forgot its own filter would not be noticed, because the filter of the launcher hides it. Only the growth counts, never the total: a container runtime, a unit or a test wrapper can have filters of its own below ours. Kernel 5.9 or newer (believed); a kernel without the field fails the check. In `process` also: the `unshare` of step 1, before the worker's own filter, returned `EPERM`. Without a filter it succeeds, so this shows that the launcher's filter was there. (The worker learns the profile from the snapshot, so it judges the result here.)
4. Dumpable is 0.
5. `ptrace`, `unshare` and a netlink socket return `EPERM`.
6. In `process`: its pid is 1, its parent-death signal is SIGKILL, and `/proc/self/net/dev` names only `lo`.
7. Each denied place inside, from the list of the launcher (1.4), is opened for reading and must fail with exactly `EACCES`; "not found" is a failure, because the mask is then missing. Each `filesystem.deny` entry of the snapshot, as written, is opened too; there only a success is a failure. The second half does not depend on the translation. In `process` a missing variable is a failure; an empty list is sent as an empty list, and is a failure if an entry of the snapshot lies below `/work/repo`. In the test build without isolation there is no launcher and no list, so only the second half runs.

**After the agent has ended**, before `collect`: only if its own pid is 1, the worker sends SIGKILL to every other process and collects all of them, until none is left. Anywhere else that call would kill every process of the user. The worker also collects orphans while the agent runs, without taking the exit of the agent away from the code that waits for it.

### 1.4 What the launcher gets, and what it gives

Arguments, all visible to every user of the machine, so none may be a secret. First, always in this order: the mode, `--id`, the worker id. Then: expected parent pid, attempt directory, adapter program, read-only paths, denied places inside, read-only files of the home folder, `maxFileBytes`, cgroup directory. It takes them from the daemon only, and every value is a value that admission has checked.

Environment of the worker, built from empty as in 10.6, with the paths of the inside: `HOME` = `/work/home`, `TMPDIR` = `/work/tmp`, `WB_OUTPUT_DIR` = `/work/out`, `PATH`, `LANG`, `WB_ADAPTER_<ID>_BINARY`, and one variable with the list of the denied places. That list is no argument, so that the arguments of the worker always have one form. The environment of the agent is built from its own closed list, so the variable does not reach it. `Start.workspacePath` is `/work`.

Arguments of the worker: `run --id <worker id>`, and nothing else in a normal build. On Linux this is how a later start of the daemon finds the process (section 7). The id is no secret. `wb-worker run` without the id stays valid for the tests of part A.

Starting the launcher mode by hand gives nobody anything: it opens no feed, has no consent to offer, and runs only `wb-worker` with fewer rights than the caller has. The usage text does not name it.

### 1.5 When the profile is reported

`isolation/process` is reported only after a probe: the daemon starts the launcher with an empty workspace, and the worker runs in a mode `--self-check` that does the list of 1.3 with targets proven as in 1.1. So the probe uses the same code as a run. The thread rule of 1.1 holds here too: the thread that starts the launcher lives until it is collected. The probe also has one masked file, so that item 7 is tested. Before it, the daemon checks that it can see processes of other users (section 7); if not, the profile is not reported.

- When: at the start of the daemon, every hour, and at SIGHUP, together with the adapter check of 10.8. After a withdrawal the next probe can bring the profile back.
- Not without an `[adapters.*]` entry in `daemon.toml`. Installations of today start no worker and do not change. `status` then says "not probed, no adapter".
- The value of the capability names the Landlock ABI, and whether memory, process and CPU limits are enforced by a cgroup.
- A failed probe, and the failures named in 1.1, withdraw the profile at once, and a new `CapabilityReport` is sent in the running session. A test of 10C-10 keeps its fault on for the probe too, so the profile stays out. `wb-daemon status` names the reason and the step, from a word list, for example `user_namespaces_refused` with the hint to the administrator step.
- With the test switch that skips the isolation the profile is never reported (10-T-3).
- There is no fallback to a weaker profile.
- **Version of the worker** (01 §10), on every system: at its start, with an `[adapters.*]` entry, the daemon runs `wb-worker --version` by absolute path, with an empty environment and a time limit of 10 s. If the version is not its own, no adapter and no profile is reported, and `status` names the reason.

## 2. The filter

One function in `wb-domain`, new file `seccomp.rs`. It takes the error code for refused calls and gives back the finished programs. It does no IO and no system call; daemon and worker install what it returns. It exists only on Linux and only behind the Cargo feature `seccomp`, off by default, which only `wb-daemon` and `wb-worker` switch on. A test shows that the dependency tree of `wb-server` for Linux has no `seccompiler`.

Why there: ADR-0029 point 3 wants one function, and daemon and worker may share only `wb-domain` and `wb-proto` (CI-01). A table of names in `wb-domain` with the translation written twice was considered: it would put the security-critical part in two places.

Content: the refused calls of SP-08 plus `kexec_file_load`, `pidfd_getfd`, `fspick`, `userfaultfd`; `clone` with any namespace flag; every socket family other than Unix, IPv4, IPv6, for `socket` and `socketpair`; every x32 call; `clone3` with `ENOSYS`. New with the review: every call number above the highest one that we have read answers `ENOSYS`, so a call of a newer kernel is refused until somebody has read it. The highest number is a constant per architecture.

`seccompiler` gives one error code per program and knows neither x32 nor "above a number", so there are three programs, one of them written by hand. In that one the x32 rule comes first. The number of programs is a constant per architecture; the self-check uses it.

The function also returns the list of its entries by name. Two tests use it. The test of 10C-16 walks through it, so an entry without a test case fails. A unit test compares it with a fixed list of its own, written from 08 §6.1, so an entry that somebody removes fails too.

## 3. The files inside

### 3.1 What is mounted

| Inside | Source | Mode |
|---|---|---|
| `/usr` | host, mandatory | read-only, recursive |
| `/bin`, `/sbin`, `/lib`, `/lib64` | as on the host: link or folder; those that exist | read-only |
| `/etc` | only the files of 08 §6.1; missing ones are left out, by name | read-only |
| `/dev` | `null`, `zero`, `urandom`, mandatory | as devices |
| `/proc` | new | |
| `/tmp` | new tmpfs with a size limit | read-write |
| `/work` | attempt directory, mandatory | read-write |
| `wb-worker`, adapter program | the single resolved file each, mandatory | read-only |
| each `filesystem.readOnly` entry | same path as outside, mandatory; with a denied place below it, built as in 3.3 | read-only, recursive |
| `/work/home/<file>` | an empty file, for each name the adapter reports; the folders above it are held as in 3.3 | read-only |

Never: `/run`, other homes, the data directory, a socket of the host. A read-only mount does not stop a connection to a socket (08 §6.1).

- **The adapter program is mounted as one file, not with its folder.** 08 §6.1 says "folder". One file gives less away. Whether the real CLI runs that way is open (part E, M4).
- **Files of the home folder.** The daemon may not know the name `.claude/settings.json` (CI-02). So `AdapterHealth` gets a list of such files next to `repoConfigPaths`. It is C7, which is open until G2. This is the duty of section 7 of part A.
- **`filesystem.readOnly`.** An entry must exist, must be reached without a link, must lie inside the granted path, and may not lie at, above or below `/work`, `/proc`, `/dev`, `/tmp`, `/run`, `/var/run`, `/sys`, `/usr`, `/etc` or another system path of the table. An entry below another entry is dropped, since the upper one holds it. The daemon walks each entry once, in step 3 of 1.1, at most 1,000,000 names, also into folders on other devices, because the mounts are recursive. It refuses the execution if it finds a socket or a FIFO. A socket or FIFO that another program creates there later can be reached: known limit, for the security-reviewer.
- **Bounds at admission**: at most 256 `deny` and 64 `readOnly` entries, together at most 64 KiB of text; above that `policy_unsatisfiable`. The translated list of 3.3 has the same limit of 64 KiB, because it travels in one variable.
- **`repo-agent-config/`** gets the mask of 3.3, always. 03 §11.6 leaves open whether the CLI would load a file from there; masked, the question is gone, and a denied file that was moved there cannot be read.

### 3.2 Landlock

Second layer, for a mistake in the mounts. Same rights as the mounts: read and execute below the read-only sources, all rights below `/work` and `/tmp`. Reading below the new `/proc` is allowed too: the worker needs it for the guard of its descriptors and for the self-check. At least ABI 3, as in SP-08; below that the profile is not reported. It enforces no deny entry, because it cannot take a part out of an allowed folder.

### 3.3 `filesystem.deny`

Enforced from the snapshot, never from `permissions`.

**From an entry to its places.** The same file can be visible in more than one place inside, so an entry is translated to all of them. `S` is the resolved path of the repository on the host.

1. Host path of the entry: `/work/repo/x` is `S/x`; every other entry is its own host path.
2. Places inside: if the host path is below `S`, the same place below `/work/repo`; and for each `readOnly` entry that holds the host path, that path itself. All of them are denied. So `/work/repo/x` also denies `S/x` below a `readOnly` entry, and `S/x` also denies the copy.
3. The entry is also resolved as far as it exists, and each existing folder on its way is compared by device and inode with `S` and with every `readOnly` entry. If the resolved path or this comparison meets one of them and the written path of step 1 does not, the entry is refused. The user wrote another name for the same place (a link such as `/home`, a second mount), and must write the real one.
4. An entry without a place needs nothing, because nothing of it is mounted. That holds only if it is also not, as written or as resolved, at, above or below a path that exists inside for another reason: the system paths of 3.1, the two programs, `/tmp`, `/proc`, `/dev`, the other folders of `/work`. Such an entry is refused, for example `/etc` or `/tmp/x`. Of `/etc` only the single files that are mounted count, not the folder: `/etc/shadow` is not mounted, so an entry for it needs nothing.

**Second names of a denied file.** Paths alone do not find a hard link, or a folder that is mounted twice. So the daemon makes one set of device and inode for the execution, before the copy. It holds the target of every entry that exists, also of an entry without a place, and everything inside a denied folder, also on other devices.
- The copier and the walk of the `readOnly` entries (3.1) both check each file and folder against the set. A hit refuses the execution, unless it is at a denied place or inside a denied folder. So a hard link `S/y` to a denied `S/x` is found, and so is `S/sub/secret` when the user denies `/mnt/sub/secret` and both are the same folder.
- The walk also refuses when it meets `S` at another path than `S`. `S` itself below a `readOnly` entry is allowed; rule 2 covers it.
- Making the set reads names only, at most 1,000,000; above that the execution is refused. A folder that the daemon's user cannot list is in the set itself, its content is not: known limit.

**Refused at admission** with `policy_unsatisfiable`: rules 3 and 4; an entry equal to or above `/work/repo`, `S` or a `readOnly` entry; a place that does not exist in the source (choice 3) or has a link anywhere on its path; an entry whose name is moved away as agent configuration, because its place would not exist any more. What only the copier or the walk finds is refused in step 2 or 3 of 1.1.

**The copy.** The copier does not read a denied file or folder. It puts an empty file or folder in its place, and that one is masked. So the content of the denied path is not in the working files at all.

**The mask.** A file or folder of the launcher without any mode bit, on a read-only mount, is bound over the place. Opening it fails, its mode cannot be changed, and it cannot be renamed or removed. All folders between the place and the root of its mount are bound onto themselves (for the copy: `/work/repo` and everything on the way), so that the agent cannot rename a parent and build the denied path anew. A mask in the copy stays: nothing on the host touches the copy during the run.

**Below a `readOnly` entry** a mask alone is not enough. The folder is live on the host: if a host program replaces the denied file, the kernel drops the mask with the old file (believed). So such a folder is not mounted as a whole. The launcher makes an empty folder of its own for the entry and for each folder on the way to a denied place, and binds into it, one by one and read-only, everything that is there except the denied place. Links are made anew with the same text; sockets, FIFOs and devices are left out. Then the mask goes on a placeholder in that folder of ours.
- The host cannot reach our folder, so it cannot drop the mask, and a new file under the denied name has no way in.
- Each name is opened once from a held descriptor, compared by name and by device and inode with the denied one, and the opened thing is bound.
- At most 10,000 such mounts for one execution. The daemon counts them in its walk (step 3 of 1.1) and refuses there, so that one policy does not withdraw the profile. The launcher keeps the same limit as a second check.
- Price: in these folders only, a file that the host adds or replaces after the start is not seen. Everything deeper stays live.

Price of the masks in the copy: a rename across a held folder fails as between two disks, and tools fall back to a copy. An entry hides a path, not a content: a tracked file stays readable through `.git` (08 §3).

## 4. Consent

**File** `grants.toml` in the data directory, 0600, own user, no link. A small strict parser like the one of 10.8; a line that is not understood means that no grant is valid, with one log line. One entry per project: project id, real path, time, and the host and shell scope of 04 §16.

**Commands**: `wb-daemon grant --project <id> --repo <path>` and `wb-daemon grant --revoke --project <id>`. `grant` needs a terminal on stdin and stdout; without one it exits 2 and writes nothing. It prints the project, the *resolved* path and the scope, and accepts only the word `yes`. Before the question it says that everything in this folder is copied and readable by the agent, also files that git ignores such as `.env`, unless a policy denies them. It refuses a path on the always-blocked list, above it, or not absolute. `--revoke` only takes rights away and needs no terminal. The file is replaced in one rename.

**Reading.** At every admission, so a revocation holds for the next offer without a signal to the daemon. The daemon reports the list of granted projects as a capability; the report follows within one minute, or at once with SIGHUP. Running workers go on: 10C-15 speaks of a new execution.

**Checks**, in this place of 10.2: after the profile and the adapter, before the limits.
1. Every profile: a path of the snapshot at, below or above an entry of the always-blocked list of 04 §8.2: `consent_missing`. This also holds on macOS (10C-12).
2. `process`: a grant for the project; the resolved repository path is the granted path or below it; each `readOnly` entry too; host and shell rules within the scope: else `consent_missing`.

The copy starts from the path that was resolved and compared, and refuses if the folder there is another one by then. With the test switch that skips the isolation the consent is still checked, so the harness of part B writes a grant.

## 5. The egress proxy

Module `egress.rs` of the daemon. `std` threads as in 10.4, no new crate.

- One listener per execution, on a Unix socket in `run/`. The path of such a socket may have at most about 108 bytes, so the daemon binds it through the held descriptor of the folder. It is closed when the worker is dead. An agent can delete its own socket; that takes only its own network away.
- The relay in the worker passes bytes on and decides nothing. An agent that talks to the socket directly meets the same rules.
- Rules: `CONNECT` with a host and port of `network.allow`; a plain request only with `allowPlainHttp`. `allowIpLiterals` permits only the form: the literal must still be in `network.allow`, with its port. The daemon resolves the name itself, after the match, and connects to an address that it has checked, without resolving again. If one of the addresses is not allowed, the connection is refused.
- One plain request per connection: the `Host` header must name the target, the body has a stated length, `Transfer-Encoding` is refused, and nothing after the body is passed on.
- Addresses, after an IPv4 address inside IPv6 (mapped, NAT64, 6to4) is taken out and checked as IPv4 too:
  - **Always refused**, also with `allowPrivateRanges` and also when written as a literal: loopback, link-local with the metadata address, 0.0.0.0/8, `::`, multicast, broadcast, 240.0.0.0/4, and the metadata addresses outside link-local: fd00:ec2::254, 100.100.100.200, 168.63.129.16, 192.0.0.192. 08 §3 today puts loopback and link-local under the flag; this is stricter.
  - **Only with the flag**: RFC 1918, 100.64.0.0/10, 198.18.0.0/15, unique local IPv6, and every address of the node itself, public ones too. An address is the node's own if a socket can be bound to it; that needs no list of interfaces.
- `upstream_proxy` is not built in part C. The parser of 10.8 already refuses that section of `daemon.toml`; a test keeps it so.
- The parser and the address check are pure and must not panic, because a panic ends the daemon (10.4). They get a test with random bytes.
- Bounds: 64 connections per execution, 16 KiB of request head, 10 s for the head, name resolution and connection. An unfinished resolution holds one of the 64 places.
- A refusal answers 403 and counts. The log line and the event name host and port, redacted and cut to a fixed length, never a path or header. The event is `EXECUTION_PROGRESS` `policy.denied` on the daemon's stream, at most one in 10 s per execution, with the count. The last count is written before `WORKER_EXITED`.
- At `maxPolicyDenials` the daemon kills the worker: `policy.violation`.

`Start.egressProxyUrl` is the address of the relay, `http://127.0.0.1:<port>`; the daemon chooses the port, because the network inside is empty. No proto change. SNI (10-T-9) stays due before M4 closes.

## 6. Limits

- **With a delegated cgroup** (systemd unit with `Delegate=yes`): the daemon moves itself into a leaf at its start, then switches the controllers on, then makes one leaf for each worker. `memory.max` with the whole leaf killed at once, no swap, `pids.max`, `cpu.max` if the controller is there. A leaf left by an earlier start is removed. `pids.max` counts threads; a refused `fork` does not end the run.
- **Without one**: a watchdog looks every 2 s at the processes of the pid namespace, adds memory and counts processes, and kills above the limit. CPU is not limited, and the capability says so.
- Records: `limit.memory`, `limit.processes`. The usage goes into `WORKER_EXITED`: CPU time and highest memory, from the cgroup, else from the samples.
- The attack tests SEC-14 and SEC-15 are not part of C (`WB-010.md`, "Not proven at M3"). C has one test for each limit that the limit is set and that passing it gives the right code.

## 7. The detached child (10C-09)

The rule of the kernel that everything rests on: when process 1 of a pid namespace ends, the kernel kills every process of that namespace, and process 1 can be collected only when no other is left. The first half is measured. The second half is believed; test 2 below would show the opposite.

| Case | What kills the child | What proves that it is dead before the daemon reads or deletes |
|---|---|---|
| Worker killed by the daemon | SIGKILL to the outer process; its death sends SIGKILL to process 1; the kernel kills the rest. The look of 10.6 also names process 1 as a child of the outer one and kills it directly | The loop below finds nothing in two looks |
| Worker ends by itself | The worker kills and collects all others before `collect`. If it cannot, the kernel does it at the end of process 1 | The outer process leaves only after it collected process 1. Its end is the proof. The loop below runs as well |
| Daemon killed, later started again | The parent-death signal of the outer process, then of process 1. The closed stdin is the second way | The start looks for process 1 (below), kills it, and goes on only when it is gone |

**How the start finds process 1.** Neither of today's two ways works here. The record holds the pid of the *outer* process, which is dead at once. The marker in the environment cannot be read, because the worker is not dumpable. So, on Linux:
- **Key: the arguments.** Launcher and worker both carry the worker id (1.4), from the first moment of the launcher until the end. The daemon compares argument by argument, never a part of a text: for the worker the whole list, for the launcher `argv[0]` and the first three arguments, because the start does not know the rest any more. On Linux `argv[0]` is a fixed name for each of the two, independent of the path; otherwise a worker of an older installation at another path would look like "nothing found". The program itself is still started by its absolute path. On macOS `argv[0]` stays the path. In the `failpoints` build the known switches of the worker, and only those, may follow the id; otherwise a worker with a switch would look like "nothing found". The user must match, and for the worker the pid inside must be 1. The user is read from `status`, not from the owner of the folder in `/proc`: for a process that is not dumpable that owner is root. Then it takes pid and start time and kills through a pidfd as today. It needs no record, so a crash before the record is written is covered. The arguments of a process that is not dumpable can be read by others: believed, first test of the fast loop.
- **Fallback**, only if that test fails: the session number in `stat` equals the recorded pid of the outer process, together with the same boot, the user and the inner pid 1. With a delegated cgroup also: the leaf says `populated 0`. Then a crash before the record is covered only by the next rule.
- **A process that is ending** has no arguments any more, but is not collected yet, and its namespace may still be emptied. So a process counts as "unsure", and the look is repeated as 10.6 does already, if all of this holds: it belongs to the daemon's user, it is process 1 of an inner pid namespace (the last number of `NSpid` in `status` is 1), it is no zombie, and its arguments read as zero bytes or cannot be read. "Unsure" is never "dead". The rule stops at process 1 on purpose. An agent can probably empty its own arguments, and would then hold up the end of every other attempt; it can never be process 1. A foreign program outside such a namespace blocks nothing.
- **A look that sees nothing** may only mean that `/proc` hides other users' processes (`hidepid`). So each look must also see a process of another user: `/proc/1/stat` is readable. If not, the look has failed, which is not "nothing found": the attempt stays open.
- **A child between fork and start of the launcher** still carries the arguments of the old daemon and is not found. It has touched nothing. In step 4 of 1.2 it sees another parent and exits.

**The search itself is tested.** After a real kill of the daemon the parent-death signal has done the work already, so that case never exercises the search. One more test starts the launcher by hand with the test as its parent, writes a matching open attempt, and then starts the daemon. The daemon must find that worker and kill it before it deletes.

The look for the marker in the environment stays for macOS and for the agent of a run without isolation. There the worker on Linux is found by its arguments too, because step 1 of 1.3 makes it not dumpable also in the test build; its pid inside is then not 1. If something survives, nothing is copied or deleted: 10.6 "End", step 2.

**The order is proven, not only the death.** A test that sees the child dead after the run says nothing about the order. The `failpoints` build therefore gets two stops, just before the first evidence file is copied and just before the first deletion (also the deletion of `run/` at a start). There the daemon waits until the test has looked at the machine's process table and lets it go on.

## 8. Decided against, and duties settled here

| Duty | Answer |
|---|---|
| Git (10C-18, 04 §9.1) | The daemon runs no git at all: the plain copy of part B stays. A program that is not started needs no sandbox. Effect: files that git ignores reach the workspace, which 04 §9.1 (approved) does not want. Part C runs only the fake agent, and `grant` warns (section 4). The copier has no list of names of its own: no approved spec names one, and it would also hide tracked files. The PM decides before a real agent runs (section 13) |
| `openat2` (10.7) | Not needed. Nobody can make a mount in the daemon's view: the agent's mounts are refused, and its mount namespace is gone before the daemon reads |
| Deleting (10.7) | The rules stay. The sandbox makes the "detached process still alive" case impossible in `process`; the code does not rely on it |
| Units (section 14) | `Delegate=yes`, `KillMode=mixed`, stop time 75 s; launchd: the same stop time. `ExecReload` sends SIGHUP. No `NoNewPrivileges=`, no `RestrictNamespaces=`, and no directive that hides a part of `/proc`: a new `/proc` could then not be mounted (believed). Read on 2026-12-25: both units have only `UMask=0077` and no directive for hardening, so nothing has to be removed. A later one that makes the cgroup tree read-only or hides homes would break the limits or the copy of the repository; the unit files get a comment that says so |
| Descriptors on macOS | A child can inherit a socket or pipe that another thread opens at that moment. Part B gives daemon and worker a guard at their start. The launcher still closes its descriptors itself (1.2) |
| `unsafe` | `wb-daemon` and `wb-worker` refuse it for the whole crate, with two named exception files in each: `inherited.rs` of part B and the new one of part C. `rustix` is used wherever it has a safe function. The security-reviewer reads both files of each crate line by line |

## 9. What proves each criterion

**Jobs**
- **L**: `linux` in `ci.yml`, in a container. It cannot build the sandbox: Docker's default profile is believed to refuse user namespaces and a new `/proc`, and there is no delegated cgroup. No criterion rests on this belief, because no [L] criterion is counted there. Our filter, `no_new_privs` and dumpable 0 need no privilege, so they stay active there (believed; the first run shows it).
- **M**: `macos`. Runs only what is not marked [L].
- **X**: new job `sandbox-linux`: `ubuntu-24.04`, no container, runner user, `sudo` for the written administrator step. It installs the shipped AppArmor file, `wb-daemon` and `wb-worker` at `/usr/local/bin`.
- **S**: `service-linux`, extended: the same, through the installed system unit and the user unit.

A test marked [L] is `#[ignore]` elsewhere, and X counts the 21 keys itself: a missing one is a failure. So a skipped test cannot look like a pass.

X runs its tests one at a time. 10C-01 changes the machine (the switch for user namespaces, the profile) and 10C-02 mounts; each puts the machine back also when it fails. Every test that uses `sudo` starts with the guard of `s_service.rs`, so it refuses anywhere but on a hosted runner. A shell on the runner has no delegated cgroup (measured), so X proves the watchdog half of section 6 and S the cgroup half.

| Criterion | Job | Allowed there? | How, and its control |
|---|---|---|---|
| 10C-01 | X | yes, measured for AppArmor | *User namespaces*: the runner's own switch set to 0, then back. *AppArmor*: the profile unloaded; also a daemon at another path. *Landlock, seccomp*: a wrapper refuses exactly these calls to the daemon; Landlock once with `ENOSYS` and once with `EOPNOTSUPP`, the two real answers. The wrapper starts with `sudo`, loads its filter as root and then becomes the runner user, so it needs no `no_new_privs`, which could keep the AppArmor profile away. Control: the same wrapper refusing one harmless call, and `process` is reported. *Landlock ABI below 3*: a filter can only return errors, not a lower number, so this case is a fault of the launcher. Each case also checks the reason in `status` |
| 10C-02 | X | measured | Three cases. The submount is made by the test with `sudo` |
| 10C-03 | X | measured | Two executions at once |
| 10C-04 | X | yes | Names through `/etc/hosts` of the runner; no outside network. Event read from the spool |
| 10C-05 | X | measured | A listener on the runner's private address |
| 10C-06 | X | measured | The real Docker socket of the runner, a test socket, an abstract socket, the socket of a second execution |
| 10C-07 | X, S | measured for a shell | In S also the marker in the unit's own environment |
| 10C-08 | X, S | yes | The test host is a name for the runner's private address, with `allowPrivateRanges` |
| 10C-09 | X | first half measured | Section 7: the outer process killed; process 1 killed; worker ends by itself; daemon killed and started again; the search by hand. Only X proves our mechanism: under a unit systemd kills the rest itself. S runs the daemon case as an extra |
| 10C-10 | X | yes | One fault per run (below), each exit 30; then `process` is gone from the report |
| 10C-11 | X | yes | No grant; path outside. Control: with the grant it starts |
| 10C-12, 13, 14, 15 | L, M, X | yes | Admission tests and `grant` on a pseudo terminal |
| 10C-16 | X | measured for most | The whole list of section 2, twice: once with our filter alone and an error code that the kernel never gives for these calls, which proves that our filter answers; then in the real sandbox with `EPERM` (`ENOSYS` for `clone3` and for a call above the highest number) |
| 10C-17 | X | measured in a stand-in | With the real worker |
| 10C-18 | X | yes | The programs named in the git configuration leave a marker; none exists. Control: git started by the test leaves it. Also a trace of every program start of the daemon and its children up to the start of the worker: only the daemon itself and `wb-worker` are allowed. (Whether the tracer is on the runner is open; the job installs it if not) |
| 10C-19 | X | open | Table of file or folder, copy or `readOnly`, five operations, agent or child; sibling as control. Entry written as host path and as `/work/repo` path, each with the repository also below a `readOnly` entry. During the run the test replaces and removes the denied file from outside; it stays unreadable. A second name of a denied file (hard link; folder mounted twice), in the repository and below `readOnly`: refused |
| 10C-20 | X | open | Missing, link, link in a parent, another name for the same place: refused with the reason. During the run: rename the parent, then create the path |
| 10C-21 | X | yes | Fault "one deny entry left out": the mask is not made, the place stays on the launcher's list. In the copy and below `readOnly` |

**Controls.** "The same action succeeds without the profile" is run with the skip switch of 10.1 and the same agent on the same machine.

**Faults for 10C-01, 10, 17 and 21**, only in the `failpoints` build. Launcher: no network namespace, a writable place outside, capabilities kept, its own filter left out, one deny entry left out, Landlock ABI reported as 2 (code 71, not exit 30). Worker: dumpable kept, its own filter left out.

X and S install the normal `wb-worker` for every criterion. Only for the two worker faults the script puts the test build in its place, and puts the normal one back. The daemon is the `failpoints` build, because only that has the feed.

**No hosted runner can prove**
- a kernel that really lacks Landlock or seccomp (10C-01 emulates it);
- arm64, another kernel or distribution, an ordinary machine: rerun before M4 closes (10-PM-2);
- the real CLI in the sandbox, without netlink, as one mounted file: part E and M4;
- a power loss. And no test proves that the deny list of the filter is complete for a later kernel.

**How the results speak of 10C-01**: the Landlock and seccomp cases are reported as "emulated", never as proven on a kernel that lacks them.

**Measured by the first push of the fast loop, before C-03 or C-10 build on it**: whether another process of the same user can read, of a process that is not dumpable, the arguments, and the user and `NSpid` in `status`; once plain and once as process 1 of new user and pid namespaces. If not, section 7 takes its fallback, and the architect changes this file first.

**Open until the first run**, in this order, because the design rests on them: two filters and `Seccomp_filters`; parent-death signal after the start of the worker; the masks and the folders of 3.3, with a file replaced from outside; the core limit; what `/proc` shows of a process that is ending; the profile at the product path; the system unit; the `cpu` controller in the user unit.

**Fast loop.** A workflow file on the trial branch only, never merged, like `sp-08.yml`: one job without a container, started by a push to that branch, a newer push cancels the older. It runs clippy and the unit tests of the three Linux crates, then `scripts/sandbox-check.sh`, with an optional test name, and nothing else: no Postgres, no web, no macOS. No pull request is open on that branch while the loop is used, so `ci.yml` does not start with each push. Compile errors of Linux code show here first. It prints kernel, Landlock ABI and AppArmor settings, as X does.

## 10. Tasks

Order: C-01 and C-02 first, together, with the measurement of section 9 on the first push. Then C-03 to C-09, C-12 and C-13 in parallel. C-10 needs C-03 to C-07. C-08 and C-13 write their tests against this file from the start, and turn green after C-10. C-11 is last.

**Critical path: C-01, C-03, C-10, C-08, C-11.** One cargo build at a time on the Mac; Linux code compiles only in the fast loop, so C-03 to C-07 share it and push one after another.

**C-01 Manifests, filter, skeleton**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `Cargo.toml`, `Cargo.lock`, `Cargo.toml` of `wb-domain`, `wb-daemon`, `wb-worker`, `wb-fake-agent`, `wb-acceptance`; `crates/wb-domain/src/{seccomp.rs,lib.rs,adapter.rs}`; `crates/wb-daemon/src/main.rs`; `crates/wb-worker/src/main.rs`. Once, then handed over: the empty new files of C-03 to C-07.
- Do section 2, the new field of C7, the `mod` lines and the dispatch to launcher, `grant` and `--self-check`. The new crates are Linux-only dependencies. `cargo deny` is run on the trial branch before C-03 starts; a licence outside the list stops the task. `wb-worker` gets the feature `failpoints`: never a default, and it does not compile without `debug_assertions`.
- Unit tests: the fixed list of section 2; on Linux each program loaded in a child process, `socketpair` and a call above the highest number among the tries. Also the measurement of section 9, as an ignored test in the new file `crates/wb-daemon/tests/proc_visibility.rs`, which belongs to this task. It is the first thing that C-01 writes; C-02 runs it on the first push and records the answer.
- It records, next to the constant of each architecture, which call numbers were read and from which kernel version.
- After it the architect copies the C2 hash; until then the freeze test is red (planned). The dated note to ADR-0029, by the architect, lands together with C-01.

**C-02 Fast loop and administrator file**
- Owner: devops-engineer. Tier: standard. securityReview: true (AppArmor file).
- Files: `deploy/service/wb-daemon.apparmor` (new), `scripts/sandbox-check.sh` (new), the workflow file on the trial branch.
- The script refuses to run unless it is on a hosted runner, as `service-check.sh` does. It installs, records the machine, runs the ignored tests, counts the keys.
- The AppArmor file holds exactly these lines and comments, nothing else: `abi <abi/4.0>,` then `include <tunables/global>` then `profile wb-daemon /usr/local/bin/wb-daemon flags=(unconfined) { userns, }`. No wildcard, second path, local include or sysctl. The comment says that it confines nothing, and that any local program can probably borrow it through `aa-exec`. Installed as root, mode 0644.
- The trial workflow has read-only permissions and no secret.

**C-03 Launcher and probe**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-daemon/src/sandbox/` (new).
- Do 1.2, 1.4, 3, the launcher faults and the probe of 1.5. The plan (what is mounted where, which masks) is a pure function with unit tests on every system; only carrying it out is Linux.
- The translation of 3.3 is also a pure function here; C-10 calls it at admission, so it exists once.
- Unit tests: each refused argument; a missing mandatory source; order of the plan; deny and parents; another parent pid. For the translation: each rule of 3.3, both directions, a linked parent folder, a repository below a `readOnly` entry, a second name with the same inode, a system path.
- Covers (product): 10C-01, 02, 03, 05, 06, 07, 10, 16, 17, 19, 20, 21.

**C-04 Worker in the sandbox**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files, in `crates/wb-worker/src/`: `harden.rs`, `relay.rs`, `failpoint.rs` (new), `main.rs`, `run.rs`, `run/tests.rs`, `self_check.rs`, `process.rs`, `artifacts.rs`, `adapter/` (the new C7 field). Not `crates/wb-worker/tests/`: that is C-08.
- Do 1.3, the relay of section 5, `run --id`. On macOS the added checks do not exist. The tests of part A use the `failpoints` build and its switches (choice 2).
- Unit tests: a list of descriptors that cannot be read gives exit 30 in `run`; each item of the self-check from sample files; kill and collect only as process 1; an orphan collected while the agent's exit is still seen.
- Covers (product): 10C-09 (second case), 10, 17, 21.

**C-05 Egress proxy**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-daemon/src/egress.rs` (new).
- Unit tests, on every system: each rule; a name with a good and a bad address; a name that changes between check and connection; each address range of section 5 with and without the flag; the three forms of IPv4 inside IPv6; a literal that is not in the list; the node's own address; a second request on one connection; random bytes; a slow head; the 65th connection; the grouping of events; a hostile host name in the log.
- Covers (product): 10C-04, 08.

**C-06 Consent**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-daemon/src/grants.rs` (new); after C-01 also `crates/wb-daemon/src/main.rs` (arguments of `grant`; a test there still says that `grant` is a usage error).
- Do section 4 except its place in the admission. The checks are pure functions over grants, home folder and snapshot.
- Unit tests: each refused line; a link, a folder replaced after the check; path equal, below, above; `/a/bc` against `/a/b`.
- Covers (product): 10C-11 to 15.

**C-07 Limits**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-daemon/src/limits.rs` (new).
- Do section 6. Unit tests with a folder that stands for the cgroup tree, and with made-up samples.

**C-08 Harness and criteria**
- Owner: qa-engineer. Tier: critical. securityReview: false.
- Files: `crates/wb-worker/tests/`; in `crates/wb-acceptance/`: `tests/d_sandbox.rs` (new), `tests/d_supervisor.rs`, `tests/s_service.rs`, `tests/ci11_features.rs`, `tests/support/`, `examples/` (the worker of 10.9 learns `--id` and `--self-check`; a new wrapper for the cases of 10C-01 and the odd error code of 10C-16).
- One test per criterion, `t10c01` to `t10c11` and `t10c16` to `t10c21`; each is seen red once, by a fault or by the skip. The tests of part A keep their assertions; only the build of the worker that they start changes.
- 10B-03 in `d_supervisor.rs` reads the absolute path from the arguments today. On macOS that stays. On Linux the arguments show the fixed name, so the test takes the program from `/proc/<pid>/exe` of the worker of 10.9, which is dumpable, and puts another `wb-worker` first in `PATH`, which must not start.
- `ci11_features.rs`: today it asserts that `wb-worker` has no feature `failpoints`. It then asserts what 10B-02 says: a release build with it does not compile. New there: the default build has no `failpoints`, a normal worker refuses each of the three switches, and the tree of `wb-server` has no `seccompiler`.

**C-09 Service files and jobs**
- Owner: devops-engineer. Tier: critical. securityReview: true (units, `sudo` in jobs).
- Files: `deploy/service/` (units, plist, README), `scripts/service-check.sh`, `scripts/pipeline-check.sh`, `scripts/check.sh`, `scripts/check-extra.sh`, `scripts/ci-linux-setup.sh`, `.github/workflows/ci.yml`.
- Two low points of part B: the loop in `ci-linux-setup.sh` that takes over the parent folders runs only when `GITHUB_ACTIONS` is `true` (the working tree of 2026-12-25 has this already; confirm it); the search for test switches covers `wb-worker` and the release binaries.
- Units of section 8; the written steps install `wb-worker` and the AppArmor file, with the warning of ADR-0029, and a step that removes it. Job X. `check.sh`: `wb-worker` with `failpoints` into the acceptance directory, its tests from there, the search for test switches in all three normal binaries, each of the worker's three switches by its text and with the test build as control, the four keys 10C-12 to 15. `sandbox-check.sh` counts all 21.

**C-10 Integration**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files, in `crates/wb-daemon/src/`: `supervisor/`, `session.rs`, `adapters.rs`, `failpoint.rs`, `state.rs`, `workspace.rs`.
- Do 1.1, 1.5 (report, withdrawal, hourly, SIGHUP), the refusals and the walk of 3.1 and 3.3, the set of denied files in walk and copier, the placeholders in the copy, the fixed `argv[0]`, the version of the worker (1.5), the place of the consent, section 7, `policy.denied` and the kill at the limit, usage, the stops of section 7, faults passed on to the launcher.
- Unit tests: each new row of the admission and its order; code 71; exit 30 withdraws; a record whose outer process is dead; a process 1 without arguments and one that cannot be read; a foreign process that cannot be read does not block; an id inside a longer argument does not match; a hidden `/proc/1`; two offers around a revocation; the content of a denied file is not in the copy; a hard link to a denied file, and one into a denied folder, in the repository and below `readOnly`; an entry without a place whose file is also in the repository; `S` below a `readOnly` entry is accepted; `/etc/shadow` is accepted; a worker of another version.
- Covers (product): 10C-09, 10, 11, 12, 15, 18, 20.

**C-11 Full run and results**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: none. All jobs of `ci.yml` on the final tree; mutation proofs; list of what is NOT RUN, for the EM.

**C-12 Fake agent**
- Owner: backend-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-fake-agent/src/main.rs`.
- Modes that try one action and report the error number: file, connection, process table, memory and descriptors of the worker, each call of the list, a detached child with a mark in its arguments. It takes the list of calls as input and fails on a name that it does not know.
- Covers: test side of 10C-02, 03, 05 to 09, 16, 17, 19, 20.

**C-13 Consent criteria**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `crates/wb-acceptance/tests/d_consent.rs` (new). It uses `tests/support/` and does not change it.
- `t10c12` to `t10c15`, on Linux and macOS, with a pseudo terminal for `grant`.

No file has two owners at the same time. `main.rs` of the daemon goes from C-01 to C-06, `main.rs` of the worker from C-01 to C-04.

## 11. Risks and who verifies

| Risk | Verifies |
|---|---|
| A mount, a descriptor or a capability is left over; a step fails and the worker starts anyway | security-reviewer on `sandbox/`, line by line; 10C-02, 03, 06, 10, 17 |
| A test switch weakens a normal build | security-reviewer on both `failpoint.rs`; 10B-02; the search in the binaries |
| The self-check passes without having tested anything | security-reviewer on `self_check.rs` and step 5 of 1.1; the faults of section 9 |
| Evidence is read or a folder deleted while an agent process lives | code-reviewer and security-reviewer on section 7; the two stops |
| A kill hits a foreign process, or a foreign process blocks every kill | code-reviewer on `tree.rs` |
| The proxy reaches an address it did not check | security-reviewer on `egress.rs`; 10C-04 |
| A deny entry is applied to the wrong path, or not at all | security-reviewer on the plan of C-03 and on 3.3; 10C-19 to 21 |
| A program on the host changes a `readOnly` folder next to a denied place during the run | security-reviewer on the folders of 3.3; 10C-19 with the file replaced and removed from outside |
| The consent is given for one path and used for another | security-reviewer on `grants.rs`; 10C-11, 14 |
| Any local program can use the permission of the AppArmor file | Accepted by the PM with ADR-0029; the written step says it |
| Daemon and agent share one kernel | Accepted, 08 §16 |

The security-reviewer reads this file before C-03 starts, and C-01, C-03 to C-07, C-09 and C-10 before the merge.

## 12. Choices

Decided on 2026-12-25: 1, 2, 3, 4, 5, 7 and 8 are (a), with the conditions of the security-reviewer that are in the text; 6 is (a) for part C only. What is still open is in section 13.

1. **Where the filter lives.** (a) `wb-domain`, behind a feature: one function, no new crate; the C2 hash changes. (b) Table in `wb-domain`, translation in both binaries: purer, but the critical part exists twice. (c) A tenth crate: cleanest edge, but needs an ADR and a change of CI-01.
2. **Test build of the worker.** (a) `wb-worker` gets the feature `failpoints`, with exactly three switches: leave out items 2 to 6 of the self-check (only sent by a daemon that skips the isolation), keep dumpable, leave out its own filter. They are arguments, and a normal worker refuses them as unknown. The launcher never passes on the first one; it passes on the two faults only in its own `failpoints` build. With the first one, step 1 of 1.3 and items 1 and 7 of the self-check stay active, and the run is recorded with isolation `none`. Condition of acceptance: `ci11_features.rs` (C-08) and the search in the binaries (C-09) cover all three switches of the worker; otherwise 10B-02 loses its proof. Section 10.9 said that the product worker gets no test switch; `WB-010.md`, "What SP-08 changes", allows this build. (b) No feature: then the real worker cannot run on Linux outside the sandbox, so the tests of parts A and B leave the container job, and two faults of 10C-10 are proven by unit tests only.
3. **A deny entry that does not exist.** (a) Now: refuse the execution. (b) Before M4: one masked empty file there, always a file, so that a rule like "deny `.env`" works over many repositories. 10C-20 allows both.
4. **A deny entry written with the host path of the repository.** (a) It also hides the copy. (b) Only `/work/...` counts: simpler, and a trap for the user.
5. **Loopback, link-local and metadata addresses.** (a) Always refused. (b) Opened by `allowPrivateRanges`, as 08 §3 reads today.
6. **Git.** (a) Plain copy, no git. (b) Git inside the sandbox to leave ignored files out, as 04 §9.1 describes: a second use of the launcher, more code. (a) holds for part C only; see section 13.
7. **Adapter program.** (a) One file. (b) Its folder, as 08 §6.1.
8. **The probe without a configured adapter.** (a) Not run, nothing reported. (b) Always run.

## 13. For the PM or the EM, separately

**Decision of the PM, a hard gate before part E and before M4 dispatches:** how files that git ignores stay out of the copy, as 04 §9.1 (approved) says. Part C does not do that; it only warns in `grant`. The EM writes this gate also where the two start: in the conditions of part E and in the M4 conditions of `WB-010.md`.
- (a) Git runs inside the sandbox and lists the files. Exact, as git itself decides; a second use of the launcher.
- (b) Our own parser for ignore files. No second program; its rules can differ from git's, and a difference shows a secret.
- Recommended: (a).
- Separate question, proposed by the security-reviewer: shall the copier also leave out a short fixed list (`.env`, `.env.local`, `.env.*.local`, `.netrc`, names of private SSH keys) and log the count? It also helps when such a file is tracked, but it then hides a file that the project may need. It does not replace (a) or (b).

**To tell the PM:** addresses of the machine itself, link-local and metadata addresses can never be reached by an agent, also not when a policy opens private networks (loopback, link-local, metadata). Other addresses of the node need that flag. 08 §3 was looser.

**Would weaken an approved criterion:** nothing; compared again with the text of 10C-01, 09, 16 and 19 after the security review. Points to know:
- 10C-19: the denied path stays closed during the whole run, also when the host replaces the file, and existing siblings stay usable. The price is outside the criterion: next to a denied place below `readOnly`, files that the host adds or replaces later are not seen.
- 10C-01: missing Landlock and seccomp are emulated by a wrapper, a Landlock that is too old by a fault of the launcher; user namespaces and AppArmor are the real thing.
- 10C-18 is met by starting no git. If the criterion was meant to say "git works, in a sandbox", choice 6 (b) is needed.
- Part A's tests run on Linux without the sandbox, in the test build, as `WB-010.md` allows. The self-check of a normal worker is proven in X.

**Needs a key or an account:** nothing.

**Needs a change on the PM's machine:** nothing. Linux code is not compiled there. A compile check in the existing container setup of that machine would shorten the loop; it is not part of this plan.

**Needs the usual gate:** a trial branch and pushes to it, and the new job in `ci.yml`.

**Before M4 closes, already known:** an ordinary Linux machine for the rerun.

## 14. Changes that other documents need

Not made here. By the architect, in one pass with C-01 unless noted.

| Document | Change |
|---|---|
| 04 §3 | `grant`, `grant --revoke`, `wb-worker run --id`, `--self-check` |
| 04 §5 | `grants.toml`; no `sandbox/<worker_id>/` on Linux; probe file |
| 04 §7.2, §15 | Capability `isolation/process` and its value; probe with the adapter check |
| 04 §8.2 | Row 7 as in section 4; deny refusals as `policy_unsatisfiable` |
| 04 §9.1 | Dated note: in part C a plain copy without git, placeholders for denied files; the rule on ignored files stays and is due before part E and before M4 dispatches. `openat2` not used |
| 04 §9.3 | Order of section 1; marker on Linux is the argument, not `WB_WORKER_ID` |
| 04 §9.4 | Hash before the self-check; count of filters; parent-death signal; deny entries; outside proof |
| 04 §9.5 | Module name; bounds of section 5 |
| 04 §11 | Code 71 |
| 04 §12, §14.4 | Section 7: how a start finds process 1 |
| 04 §16 | Commands, file, when it is read |
| 03 §3, §11.2, §11.6 | New list in `AdapterHealth`; `repo-agent-config/` is masked |
| 08 §3 | Meaning of a deny entry; addresses that no flag opens |
| 08 §5 | `pids.max` counts threads; no end of the run by a refused fork |
| 08 §6, §6.1 | One file for the adapter program; masks and own folders below `readOnly`; socket and FIFO check; `socketpair`; `ENOSYS` above the highest number; core limit 1 instead of 0 |
| 08 §8 | Bounds; one bad address refuses the name; the address lists of section 5 |
| 08 §16 | Socket created later below `readOnly`; host changes that are not seen next to a denied place; a denied file that the host moves, copies or links into a live sibling folder during the run is readable under its new name (accepted by the security-reviewer: an entry hides a path, not a content); content of a denied folder that the daemon cannot list; `.git` holds denied content; ignored files in the copy until the PM's decision is built |
| 02 §3 | `wb-domain` may hold the filter behind a feature; new crates |
| 01 §9.2, §10 | Administrator step; `wb-worker` is installed next to the daemon |
| ADR-0003 | Dated note: `process` on Linux is built; link to ADR-0029 |
| ADR-0029 | Dated note: three programs, where the function lives, growth of the count, `ENOSYS` above the highest number (point 1 says `EPERM` for every other refused call; this only refuses more) |
| `change-procedure.md`, `freeze.json` | Next entry: C2, one module line. The architect copies the hash after C-01 |
| Contract C7 | New list of home files; no hash before G2 |
| `WB-010-tasks.md` | 10.1 (switches; the known limit on macOS names sockets and pipes, not only sockets), 10.2 (consent), 10.6 (kill on Linux), 10.7 (`openat2`), 10.8 (hourly, SIGHUP), 10.9, 14: links to this file |
| `WB-010.md` | Nothing in the criteria. The EM adds the results, and the gate for ignored files (section 13) to part E and to the M4 conditions |
