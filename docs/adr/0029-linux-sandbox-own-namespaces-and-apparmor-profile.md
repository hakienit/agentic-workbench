# 0029: The Linux sandbox is built by our own binary, and an administrator installs one AppArmor profile for it

Status: accepted 2026-12-24. Point 4 (an administrator step on each node) approved by the PM (`docs/p0/00-gaps.md`, approval 39); the technical points accepted after the security review of the same day, whose seven findings are in the text. The code itself (launcher, filter, self-check) is read by the security-reviewer before part C of WB-010 merges. Details ADR-0003 points 3 and 4; the evidence is `docs/p0/spikes/sp-08-linux-sandbox.md`.
Ticket: WB-002 (SP-08), WB-010 (10-T-10)

Update 2026-12-25 (WB-010 part C, task C-01; the decision does not change, the text below stays as accepted):
- **Point 1.** Every call number above the highest one that was read answers `ENOSYS`. The highest number read is 462, from the tables of Linux v6.12 for x86_64 and aarch64. The unused numbers below it answer `ENOSYS` too (x86_64 336 to 423; aarch64 244 to 259 and 295 to 423; built and checked with C-04), because a newer kernel could fill them. Point 1 says `EPERM` for every other refused call; this rule refuses calls that point 1 let through, and `ENOSYS` lets a program fall back as on an older kernel. It narrows the consequence "a call that a newer kernel adds passes". Exception on x86_64: a kernel that has `uretprobe` (335) and `uprobe` (336) lets both pass every filter (`docs/p0/08` §16). The family rule also holds for `socketpair`.
- **Point 1, one more rule.** `prlimit64` with a pid other than 0 is refused, because the agent could otherwise change the limits of the worker (cut its transcript or kill it).
- **Point 3.** The shared function is `crates/wb-domain/src/seccomp.rs`, behind a feature that only daemon, worker and tests switch on. It gives three programs, because `seccompiler` has one error code per program and knows neither x32 nor "above a number".
- **Point 5.** The self-check also counts the filters: the number must grow by exactly three when the worker applies its own. Only the growth counts, because a runtime or a unit can have filters of its own.
- **Consequences, AppArmor.** Borrowing the permission through `aa-exec -p wb-daemon` is now measured on the hosted Ubuntu 24.04 runner (commit 8ece577, run 51648324827): a program of an ordinary user got its user namespace that way, and without it the kernel refused. "Reasoned, not tested" no longer holds. The PM accepted this risk with this ADR.
- Details: `docs/specs/WB-010-tasks-c.md` sections 2 and 9.

Update 2026-12-25, second (WB-010 part D, being built and not accepted yet; the decision does not change). Measured on the hosted Ubuntu 24.04 runner with rootless podman 4.9.3 and rootful Docker 28.0.4 (runs 51697360608, 51700883511, 51704694580):
- **Point 3 and Consequences, the two filters.** Our filter loads on top of the default profile of both runtimes, and our error wins. "Believed" and "not proven yet" no longer hold for this. The JSON profile of Alternatives is not needed.
- **Point 5.** In a container the self-check also asks for at least one filter before ours. On podman the profile that its `/info` names proves nothing: it says `default` also when podman is configured without one.
- **Point 6, "without podman's automatic tmpfs".** The API that Docker and podman share has no switch for it. The aim is met another way: an empty read-only tmpfs of ours lies over `/var/tmp` and over `/dev/mqueue`, which both runtimes leave writable. Podman's tmpfs at `/run` stays, and the worker cannot write there. `/dev/shm` does not exist, through the IPC mode `none`.
- **Point 6, `StdinOnce`.** It is always asked for, but podman shows `false`. On both runtimes the worker still gets the end of stdin when the process that holds the connection is killed.
- Details: `docs/specs/WB-010-tasks-d.md` sections 1 and 2.

## Context
- ADR-0003 asks for namespaces, Landlock and seccomp on Linux. It leaves the crates and the way to build namespaces open.
- Ubuntu 24.04 refuses unprivileged user namespaces through AppArmor. On the unchanged machine neither our code nor `bwrap` starts. With a small profile both pass the same 38 checks.
- Landlock and seccomp alone need no machine change, but do not cover the network, host sockets, process arguments and detached children.
- The default seccomp profile of podman lets 12 of the calls of 10C-16 through.
- In every profile, a process of the same user reaches the worker's memory unless the worker sets `PR_SET_DUMPABLE = 0`.
- The agent inherits our AppArmor label, which allows `userns`. For the agent, seccomp is therefore the only barrier against new user namespaces.

## Decision
1. **Own namespaces, no `bwrap`.** Crates: `landlock` and `seccompiler` (no C library). Two rules are written by hand: refuse x32 calls, and answer `clone3` with `ENOSYS`, so that libc falls back to `clone`. Every other refused call returns `EPERM`. Refused: the calls of the spike, `io_uring`, every socket family other than Unix, IPv4 and IPv6 (so netlink too), and also `kexec_file_load`, `pidfd_getfd`, `fspick` and `userfaultfd`. The list is in `docs/p0/08` §6.1.
2. **A launcher mode in `wb-daemon`.** Namespaces must be built by a single-threaded process, so the daemon starts its own binary in an internal mode. There is no fourth binary. That mode:
   - refuses root, and maps the uid to itself, never to 0;
   - starts from an empty environment, closes every descriptor above 2 and calls `setsid`; its arguments hold no secret;
   - builds the namespaces and mounts. A missing required mount is an error. Read-only is set recursively (`mount_setattr`), so a submount is read-only too;
   - sets `no_new_privs`, the limits and Landlock, and empties the five capability sets (inheritable, permitted, effective, bounding, ambient);
   - applies the seccomp filter last, then executes only the `wb-worker` next to it. It accepts no other program.
3. **One set of rules, applied twice.** One shared function holds the filter. In `process` the launcher calls it just before `exec` (as SP-08 measured). The worker calls it again in both profiles, first in `main`, before any thread and before it reads stdin. There the worker also sets `no_new_privs` itself and `PR_SET_DUMPABLE = 0`, which `exec` resets. In a container the filter adds to the runtime's default profile. If a step fails, the worker exits 30.
4. **AppArmor profile.** We ship one small file for `/usr/local/bin/wb-daemon` that allows `userns` only. The machine's administrator installs it once, with the binary. The daemon never installs it, and neither the daemon nor our documentation changes the sysctl that opens the whole machine.
5. **Fail closed, with a self-check.** The self-check runs at daemon start for each profile, `container` included, and in every worker before the agent starts. Besides the blocked path and address of `docs/p0/04` §9.4 it verifies:
   - from `/proc/self/status`: `NoNewPrivs` is 1, `Seccomp` is 2, the five capability sets are empty; from `prctl`: dumpable is 0;
   - `ptrace`, `unshare` and a netlink socket return `EPERM`, the error we set. It does not probe `clone3`, which answers `ENOSYS`;
   - in `process`: only the loopback interface exists, read from `/proc/self/net/dev`, because the usual library call needs netlink.

   A failure withdraws that profile, and `wb-daemon status` names the reason and the step. The daemon never falls back to Landlock and seccomp alone. Without `process` the node offers `container` if that passes its own check, otherwise it takes no agent work.
6. **Container profile.** The entrypoint is `wb-worker` itself: no shell, no health check, no `exec` into the container. Read-only root without podman's automatic tmpfs, a sized tmpfs on `/tmp` only, `/run` and `/dev/shm` not writable, `OpenStdin` and `StdinOnce` true. Removal by label at daemon start stays the guarantee (ADR-0009).
7. **Limits.** Part C of WB-010 adds `Delegate=yes` to both systemd units. The daemon moves itself into a leaf cgroup first. Without delegation the watchdog of ADR-0003 applies. `RLIMIT_AS` is not used.

## Consequences
- Every Ubuntu 24.04 node that wants the `process` profile needs one administrator step. A binary at another path is not covered.
- **The administrator must know this.** Any local program can probably use the permission that the profile gives: with `apparmor_restrict_unprivileged_unconfined=0` a program may enter the profile with `aa-exec` (reasoned, not tested). On such a machine Ubuntu's restriction on user namespaces no longer protects against local programs. They get no root and no access to our data, but they reach more of the kernel. The written step says so.
- The filter is a deny list. A call that a newer kernel adds passes until we add it. The list is read again with every new kernel or image version.
- We own security-critical code for mounts and namespaces. The security-reviewer reads it, and every denial test has a positive control.
- In `container`, the worker runs without our filter between `exec` and the first lines of `main`, under the runtime's default profile. Only our own code runs then.
- When both filters refuse a call, the kernel is believed to return the error of the filter installed last, which is ours. The self-check would fail, not pass, if that is wrong.
- Not proven yet: another kernel, arm64, the filter on top of a runtime's default profile, the real CLI without netlink and under the four calls added by the review, the AppArmor profile at the product path, the systemd units with `Delegate=yes`. If the CLI cannot live without netlink, first try another error code; allowing netlink needs a new security review.
- New dependencies pass `cargo deny` before the merge; licences were not checked.
- No schema, protocol or data change. Local and hosted behave the same.
- Reversible: `bwrap` can replace the launcher without a change for callers.

## Alternatives
- **`bwrap`:** less code of ours. It needs a distribution package, and its profile lets every local program open user namespaces. It stays the fallback.
- **Sysctl `kernel.apparmor_restrict_unprivileged_userns=0`:** one line, but it removes the protection for the whole machine.
- **Landlock and seccomp alone:** no administrator step, but no network isolation; fails AC-12.
- **A JSON seccomp profile given to the container runtime:** covers the time before the worker starts, but it is a second copy of the rules and replaces the runtime's default. It is the fallback if stacking the filters fails.
- **The filter set only by the worker, or only by the launcher:** the first (our first draft) leaves `process` without a filter between `exec` and `main`; the second leaves `container` with the runtime's default only.
