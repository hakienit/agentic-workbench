# SP-08: Linux sandbox (throwaway)

Throwaway spike code, not product code, not a workspace member. Questions and pass conditions:
`docs/p0/10-implementation-plan-acceptance-tests.md` §4. The result note is written after a run.

**Never merge `.github/workflows/sp-08.yml` to `main`.**

## Run

Ubuntu 24.04, as a normal user (not root):

```sh
spikes/sp-08-linux-sandbox/run.sh                  # no sudo, changes nothing on the machine
spikes/sp-08-linux-sandbox/run.sh --second-pass    # may use sudo, prints each command, undoes it
```

Needs: rustup or cargo (1.99.0), a C linker, `bubblewrap`, `curl`, `iproute2`, `procps`. Optional: a
rootless Podman or Docker, Node (checks without it are `NOT RUN`). The container checks pull the pinned
Debian base image and leave it in the runtime's store.

What `--second-pass` may change, each only where the unchanged machine could not do it: an AppArmor
profile in `/etc/apparmor.d/wb-sp08-*` (removed afterwards); if that is not enough, the sysctl
`kernel.apparmor_restrict_unprivileged_userns=0` (restored); a transient systemd unit with
`Delegate=yes`; `loginctl enable-linger` (stays; undo with `loginctl disable-linger`).

## Read the output

`PASS|FAIL|INFO|NOT RUN <question> [<profile> needs=<change>] <what>`, then one `SUMMARY` line.
Exit 0 only without `FAIL` and `NOT RUN`. `needs=none` means the machine was not changed.
A `SUMMARY` with `complete=no` means the script stopped early.

A denial is `PASS` only when the same action succeeded outside and the sandbox is proven to have
started. System calls: our filter answers errno 44 (`ECHRNG`), which names the filter; its control is
the same sandbox without the filter. The product would answer `EPERM`.

| Question | Lines |
|---|---|
| Q1 user namespaces, AppArmor | `Q1`, and `M` for the machine record |
| Q2 seccomp crate, own namespaces or `bwrap`, isolation | `Q2/SEC-xx`, `Q2/10C-xx`, `Q2/limits`, `Q2/container`, `Q2/pass-condition` |
| Q3 `RLIMIT_AS` with a Node program | `Q3` |
| Q4 container stdin EOF when the supervisor dies | `Q4` (the `ANSWER` lines are `INFO`) |

Profiles: `own` (namespaces built by `probe`), `bwrap` (namespaces by `bwrap`, then Landlock and
seccomp from `probe`), `lsm` (Landlock and seccomp only, to show what is left without namespaces),
`container:<runtime>`.

## Not covered

The egress proxy (allowlist, SEC-06 to SEC-09), the daemon's memory watchdog, the real agent CLI,
`bollard` itself (the same attach API is called by hand), Docker Desktop and Podman machine, attacks
on limits beyond one allocation and one burst of forks.
