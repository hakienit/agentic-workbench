# WB-010 tasks, part D: the `container` profile

Split written 2026-12-25 by the architect. Status: revised the same day with the security review (no critical or high finding; its 13 points are in the text). The PM answered D-3, R-1 and R-2 on 2026-12-25 ("Duyệt lần 48" in `docs/p0/00-gaps.md`); D-1 (a) and D-2 (a) were decided for the PM with the advisor the same day ("Quyết định thay PM (advisor) 8", section 8). Scope: criteria 10D-01 to 10D-08 of `WB-010.md` only, on Linux. Nothing here was built or run by the architect.

"C 1.3" means section 1.3 of `WB-010-tasks-c.md`; "10.8" means `WB-010-tasks.md`. **Measured**, **believed** and **open** are used as in part C. Every statement about a runtime that is not marked "measured" is a question for D-01, not a fact.

New in total: one third-party crate (`bollard`, already named by ADR-0003), one module and one internal mode of `wb-daemon`, one recipe for an image, new keys in `daemon.toml`, one capability key. No new binary, migration, route, permission, proto field or error code. No new ADR: D-01 showed that the two filters work together (2.1).

What does not change: only the test feed starts a worker (10.1). No container test runs on the PM's Mac: Docker and Colima stay off there. They run only on the hosted machine.

## 1. Design

### 1.1 What part C already gives

| Part | In the container |
|---|---|
| Admission, consent, copy, denied files, evidence, events, stop and clocks | The same code. Differences: 1.4 |
| Filter, `no_new_privs`, dumpable 0 (C 1.3 step 1, C 2) | The same, set by the worker. The launcher's filter does not exist here (ADR-0029 point 3) |
| Self-check (C 1.3) | The same list, without the items that need our launcher (1.5) |
| Egress proxy and relay (C 5) | The same. `run/proxy.sock` lies in the attempt directory, which is mounted as `/work`. So one mount brings both |
| Report, withdrawal, probe rounds, reasons in `status` (C 1.5) | The same rules, once for each profile |
| Limits (C 6) | Set by the runtime. No cgroup leaf of ours and no watchdog |

### 1.2 Start: a second launcher mode

The supervisor of part C starts one child process, talks to it over three pipes, and reads its exit. The container gets the same shape: an internal mode `wb-daemon container-launcher`, started only by the daemon. So `attempt.rs` keeps one way to run a worker, and the asynchronous client stays out of its threads.

The mode does this, in order:
1. The guard of C 1.2 step 1, and the same parent-death signal and check of the parent.
2. Looks for the image in the runtime's list of image ids, then creates the container with the options of 1.3, under the name `wb-<worker id>`. It never pulls an image. An id that is not in the list ends the mode with `image_missing`. The list is used because the runtimes answer differently to a lookup of an id that is not there: podman with 500, not 404 (measured in run 51716298245). The list only gives the refusal its name. If the client cannot read it, the create call decides; if the call for the list fails, the name is `create_call`.
3. Inspects the created container and compares it with what was asked, before the start. This finds what the image or the machine's runtime configuration adds or weakens. Every field below is compared. A value that is not the expected one is a refusal, and so is a missing one where a value must be there. The comparison is closed for these fields only: a field of the answer that is not listed is not judged, and one that the client library (`bollard`) does not know is not seen at all. A warning in the answer to the create call is an error too.
   - image id (with or without the prefix `sha256:`), program, arguments, working directory, variables;
   - user and groups, privileged, capabilities added and dropped, security options, namespaces (pid, IPC, UTS, user, cgroup), network;
   - mounts with source, target and options, tmpfs with options, volumes, devices, masked and read-only paths, sysctls, read-only root;
   - all limits, restart policy, automatic removal, init, health check, log driver, stdin options, labels;
   - `Runtime`, the program that builds the container, and `CgroupParent`, its place in the cgroups. Only the measured values pass: `runc` and empty on Docker, `oci` and `user.slice` on podman (the answers of the run of 2.2). Any other value is a runtime or a place that nobody has looked at (section 8, known limits). `Runtime` names the program on Docker only. Podman is believed to answer `oci` whatever OCI runtime it is configured with (the measurement fits: `crun` ran and the answer was `oci`; not checked in podman's source). So on podman another OCI runtime is not noticed here, and the worker's self-check (1.5) tests what really holds.

   The two runtimes show the same container differently (measured, 2.1), so there is one table of expected values for each. For podman it differs in these fields:
   - `CapDrop` is a list of names, not `ALL`; accepted only if `CapAdd` is empty. That no capability is left is checked by the worker (C 1.3).
   - `Env` has one more entry, `container=podman`.
   - pid, UTS and user namespace are `private`; Docker shows an empty text. "Host" is refused for both.
   - The image is `Image` at the top level; `Config.Image` can be a name.
   - Not shown rightly: `StdinOnce` is `false` although it was asked for, and masked and read-only paths are empty. The first is accepted for podman (1.6). The masks are checked from inside (1.5), for both runtimes.
   - Not shown at all: an added device, the host's cgroup namespace and a sysctl (measured in run 51720954219: a container created with each of them looks the same in `inspect`. Asked from inside, run 51727377642: the device and the sysctl are there and only not shown; the request for the host's cgroup namespace is dropped, the container keeps its own). So on podman the comparison cannot find them. We never ask for them; only root or the user that podman runs as can add them, in `containers.conf`. What is left for each:
     - A device: without root podman binds it like a file, so it is a mount point (seen in the same run, in a privileged container). One that is not on the list of 1.5 fails the self-check (`mounts`) and ends the run. A device put at a place that is on the list is not found. Not proven with a device from `containers.conf`.
     - The host's cgroup namespace: believed to fail the self-check (`memory_events`), because `/sys/fs/cgroup` would then show the top of the tree, which has no `memory.events`. Not proven: a request through this API is dropped, and `containers.conf` was not tried.
     - A sysctl: not detected. Believed to change only the container's own namespaces. Not proven.

   `Ulimits` are not sent to either runtime (1.3), so the field must be empty for both. Every tmpfs is in `HostConfig.Tmpfs`. The options there are compared as a set. Docker shows them as sent. Podman shows them without `notmpcopyup` and adds `rprivate`, `nosuid` and `nodev` to each (measured, 2.4); `tmpcopyup` there is a failure.

   After the start podman shows more than before it: the variable `HOSTNAME` (the first 12 characters of the container's id) and the ulimits `RLIMIT_NOFILE` and `RLIMIT_NPROC`, with numbers that depend on the machine (measured in run 51716298245). `container=podman` is there from the creation on. This changes nothing here, because the mode compares before the start. Whoever inspects a running container, as 10D-03 does, must expect it. Docker adds nothing.

   Before the create call the mode checks that every source of a bind is there, is of the right kind (folder or file) and is no link. The typed form does not do this for us: Docker refuses a source that is missing, podman makes a new folder (both measured, 2.2).
4. Attaches stdin, stdout and stderr, then starts it. It copies bytes between the three streams and its own pipes, and always reads both output streams, because they share one connection. The length in the header of a stream frame never sets the size of a buffer: it copies in pieces of a fixed size.
5. Waits for the end and exits with the same code. A code above 128 becomes the signal it stands for (C 1.2, "End of the outer process"). If the connection is lost before the end of the container is known, it exits with 72, never with 0 or 71. Our worker never ends with 71 or 72; if the container does, the mode exits with 70.

Every failure in steps 1 to 4 ends with code 71 and one line with a fixed name, without a path, as in C 1.2. The daemon then asks for the state (1.6), records `sandbox.setup_failed`, removes the container and withdraws the profile. `workerSpawned` is false only if the state is *created* or *gone*. A start call that failed or ran out of time can still have started the container; then it is true. The mode never removes the container: the daemon does that (1.6).

After code 72 the daemon asks for the state and kills the container if it still runs (1.6, "End"). `workerSpawned` is true, and the profile is not withdrawn. An end event that arrived before counts as always; without one the attempt ends with `worker.crashed`, reason `exit`.

Each call to the runtime has a time limit of 10 s. The mode makes seven before the worker can say hello: version, info, image list, create, inspect, attach, start. So the hello limit of a container is 80 s, the 10 s of `process` plus seven times 10 s; a slow runtime is then a failed setup and not a worker that broke the protocol. Every call has the API version 1.41 in its path, one constant for both runtimes: it works on both, while the default of the pinned `bollard` (1.57) is refused by Docker 28 (measured).

**The socket** is an absolute path of `daemon.toml` to a Unix socket; TCP is refused, and `DOCKER_HOST` is never read. Its owner must be the daemon's user, or root if `accept_rootful` is set. The socket and every folder on the way to it must not be writable by everyone, and each folder must belong to root or the daemon's user (the walk that `config.rs` has for programs). Writable by a group is a warning, as there: Docker's own socket is. This is checked at each connect, not only at the start.

### 1.3 Options of the container

| Option | Value |
|---|---|
| Image | The id of 1.7, never a name or tag. Podman gets the 64 hex digits alone, Docker with `sha256:` in front (both measured) |
| Program | The create call always sends both parts itself, although the image has the same entrypoint: `Entrypoint` = `["/usr/local/bin/wb-worker"]`, `Cmd` = `["run", "--id", "<worker id>"]` (in the probe: its own arguments). `inspect` must show exactly these two. Health check off, no init, no restart, no automatic removal |
| Variables | Those of C 1.4, sent by the daemon: `HOME`, `TMPDIR`, `WB_OUTPUT_DIR`, `PATH`, `LANG`, and `WB_ADAPTER_CLAUDE_CODE_BINARY` = `/opt/wb/adapters/claude-code` (for another adapter its id in both). Not the list of denied places: there is none here (1.5). The image sets none |
| User | uid and gid of the daemon, never 0. Always sent; the 65534 of the image holds only if nobody sends one, and in `inspect` it is a failure. Rootless podman: with `keep-id`; then the files of the workspace belong to it, and the daemon can delete what the agent made (measured; without `keep-id` the agent cannot write) |
| Binds | The attempt directory at `/work`, read-write, and the read-only files of the home folder (below). Nothing else. Sent in the typed form `Mounts`, never as `Binds`, because with `Binds` Docker makes a missing source as a folder of root (measured). Docker shows `Binds` empty; podman shows the typed mounts there again (measured), so for podman that field must hold exactly ours |
| Tmpfs | `/tmp`, the mask over `/work/repo-agent-config` (C 3.1) and the two closed places (next row but one). Nothing else. Sent as texts in `HostConfig.Tmpfs`, never as typed mounts. Reason below |
| Root | Read-only |
| Closed places | An empty tmpfs over `/var/tmp` and over `/dev/mqueue`, for both runtimes: `ro`, 4 KiB, mode 0755, owner root. Reason below |
| `/dev/shm` | Not there, through the IPC mode `none` (measured on both) |
| Rights | All capabilities dropped, `no-new-privileges`, the runtime's default seccomp profile, not privileged, no device, own pid, IPC and UTS namespace |
| Network | `none` |
| Limits | Memory, with swap equal to memory; pids: `maxProcesses` + 160 as in C 6; CPU: the smaller of `cpuCores` and the number of processors in the runtime's `/info` (`NCPU`; on both it was the number of the machine, measured). Docker refuses a create call with more than the machine has (measured), and one such task would withdraw the profile; the smaller number limits the same. All of these hold in the cgroup on both runtimes (measured). Neither runtime refuses a pids limit of 0 or below, and Docker then shows none (measured); ours is always above 160. Core size and `maxFileBytes` are set by the worker (1.5), because podman ignores `Ulimits` without a warning (measured) |
| stdin | `OpenStdin` and `StdinOnce` true (measured), no terminal |
| Log | Driver `none`. Otherwise the runtime writes every frame of the worker, not redacted, to a file of its own |
| Labels | `wb.node_id`, `wb.boot_id`, `wb.worker_id`, `wb.execution_id` |

**Closed places.** With a read-only root podman mounts a tmpfs of its own at `/run`, `/tmp` and `/var/tmp`, and the Docker-compatible API has no switch for it.
- `/var/tmp` was writable there (measured). `/dev/mqueue` was writable on both runtimes (measured).
- `/run` belongs to root with mode 0755, so the worker cannot write there (measured). It stays as it is.
- `/run/lock` was a gap in that: podman fills its tmpfs at `/run` from the image, with the modes, and in the base image everyone can write to `/run/lock`. In our image, whose recipe takes the right away from every folder except `/tmp`, the worker cannot write there (both measured). So it is no third closed place. The self-check tries it all the same (1.5).
- Chosen: our own tmpfs over both places. It replaces the one of the runtime: one mount at each place, `ro` kept, creating a file fails, on both runtimes (measured in the form below; a remount, measured with typed mounts, fails too). With mode 0755 and the owner root the place stays closed even if `ro` were ignored.
- Not chosen: podman's native API. It has the switch, but `bollard` does not speak it, so we would keep a second client for one runtime.
- The call `mq_open` still works without the mount, in the container's own IPC namespace, as in `process`.

**Why every tmpfs is sent as a text.** The typed form went wrong in three ways (measured in 2.2):
- Docker reads the typed mode 0 as "not given" and takes the mode of the folder below. In the measurement the agent could then list the mask over `/work/repo-agent-config`. The hidden files stayed hidden, but the self-check wants `EACCES`.
- Podman reads a mode that is not given as 0. So `/tmp` could not be used at all.
- Podman copies what lies below into the tmpfs (`tmpcopyup`). With mode 000 nobody can read it. But the mask has 4 KiB: with a file of 8 KiB below it, for example a long `CLAUDE.md`, the start fails with "No space left on device" (measured, 2.4), and that would withdraw the profile. The typed form has no switch against it that Docker's API and podman 4.9.3 are known to pass on.

As texts:

| Place | Options |
|---|---|
| `/tmp` | `rw,size=67108864,mode=1777` |
| `/work/repo-agent-config` | `ro,size=4096,mode=000` |
| `/var/tmp`, `/dev/mqueue` | `ro,size=4096,mode=0755` |

For podman each one also gets `notmpcopyup`; Docker does not copy and refuses the word at the start. Measured in this form on both (2.4): `/tmp` can be written; the two closed places are `ro` and refuse a file; the mask is `ro` and gives "Permission denied"; the container starts with a file of 8 KiB below the mask.

**Read-only files of the home folder** (`readOnlyHomeFiles` of the adapter, for example `.claude/settings.json`; C 3.1). Without them the agent could write its own user settings. For each file:
- The names come from the image (`--capabilities`), so they are data that nobody has checked. Before the daemon creates anything, each must pass the check that the launcher of part C has (`clean_parts` in `sandbox/mod.rs`): relative, no empty part, no `.` or `..`. One bad name: the adapter is not offered.
- Before the container is created, the daemon makes the folders and an empty file at that place in `home/` of the attempt, so the runtime creates nothing. It works from the held folder of the attempt, one part at a time, and follows no link.
- The file is bound onto itself, read-only. It has no other path inside, because the mount covers its only one.
- `/work/home` and each folder between it and the file are bound onto themselves, read-write. A mount point cannot be renamed, so the agent cannot move the folder away and build the path anew.
- Every source lies in the workspace, so these binds show nothing more of the machine. 10D-03 allows them in the reading of section 7.
- Measured on both runtimes without the binds of the folders: the file holds, but the folder above can be renamed, and then the agent can build the path anew. So the file alone is no protection.
- Measured on both runtimes with them, exactly as here: append, truncate, remove, rename and replace of the file fail; rename and remove of `.claude` and of `home` fail; other files in both folders can be written, made, renamed and removed. After all tries the file was there and empty.

**What `inspect` may show:** the image id, the worker id, the labels, the limits, the path of the attempt directory, and the variables of C 1.4. Never a prompt, a key, a proxy password or a variable of the machine. Prompts travel over stdin. A proxy variable of the podman service did not reach the container through this API (measured); step 3 refuses one all the same. The interim way of ADR-0016 point 6, a key in the environment of the worker, is never allowed here, because `inspect` would show it. Admission must refuse `credentialInjection = env` for this profile before a first key can reach a node. This is not built: no code of the daemon reads that field yet, and no key exists before M4 (section 8, "Duties before M4"). So shared nodes, which run only containers, cannot use that interim way at all; they need the relay. ADR-0016 has a note.

### 1.4 What admission does differently

- `isolation = container` needs the proven profile `container` and an adapter with an image.
- `filesystem.readOnly` with an entry: `policy_unsatisfiable`. 10D-03 allows the workspace and the proxy socket only.
- `filesystem.deny`: the same translation as `process` (C 3.3), with its refusals. After it:
  - An entry with a place in the copy: `policy_unsatisfiable` (choice D-2, section 8).
  - An entry without a place, such as `~/.ssh`, needs nothing and is accepted (C 3.3 rule 4). An entry at, above or below a system path or another folder of `/work` is refused, as in `process`.
  - One rule more, because the image holds more than the mounts of `process`. It looks only at the path as written, after C 1.1 has rebuilt it. Refused: a path with one component, whatever it is, and a path below `/etc`, `/opt`, `/var`, `/run` or `/sys`. With the resolved path, `/home/u/.ssh` would be refused on a machine where `/home` is a link to `/var/home`. (`~/.ssh` in this file stands for such an absolute path: the daemon expands no `~`, and refuses an entry that is not absolute.)
  - Why: the self-check opens each entry (1.5). If the image has something readable there, the worker ends with 30 and the profile is withdrawn until the next probe passes. So each such task would take the profile away for a moment, and other tasks would be refused.
  - The price: natural entries of a careful administrator refuse every container execution, among them `/root`, `/home`, `/etc/shadow`, `/run/docker.sock` and `/var/run/docker.sock`. They open nothing in a container, and the always-blocked list covers the sockets anyway. Entries such as `/root/.ssh` and `/home/u/.ssh` are accepted. A home folder that is itself written below `/var` is refused with all its entries: the service account of our own system unit has `/var/lib/wb-daemon`, so `/var/lib/wb-daemon/.ssh` refuses every container execution. The log names the field.
  - The other top-level folders of the image must be empty or closed to the worker; D-08 checks that.
- Consent: a local source needs it here too (decided by the PM: D-3 (a), section 8). The condition in `consent()` of `grants.rs` is "there is a local path", never the kind of the node, also after M4. An execution without a local path (a clone, M4) needs no grant in `container`; in `process` it stays refused.
- The resolved source folder is held and used for the copy in this profile too.
- Everything else of 10.2 and C 1.1 stays, the always-blocked list included. It also gets the socket path of `daemon.toml`.

### 1.5 Self-check and probe

- `wb-worker --self-check --container --id <id>`: a new argument, because a probe has no snapshot. In a run the worker reads the profile from the snapshot, as today.
- For `container` the self-check has, of C 1.3:
  - items 1 to 5. Of item 3, "the launcher's filter was there" does not apply; instead, at least one filter must exist before the worker sets its own (the runtime's default profile), and the count must grow by exactly the number of our programs;
  - of item 6: pid 1 and "only `lo`". No parent-death signal, because the launcher mode is not its parent;
  - of item 7: the second half, each `filesystem.deny` entry as written must not open. There is no list of places, but `/work/repo-agent-config` must fail with exactly `EACCES`, as in `process`, and it must be a mount point with `ro`. `EACCES` alone proves nothing: the folder below belongs to the agent's own user, who could open it again with `chmod`.
- New in `container`:
  - creating a file in `/usr`, `/var/tmp`, `/run`, `/run/lock`, `/dev/shm` and `/dev/mqueue` fails; a place that is not there passes;
  - `/var/tmp` and `/dev/mqueue` are mount points with `ro`;
  - creating a file in `/tmp` succeeds. This also shows that the tries above can succeed at all;
  - every mount point of `/proc/self/mountinfo` is on a fixed list, one constant (measured on both runtimes). Any other one is a failure with the item `mounts`:
    - ours: `/`, `/tmp`, `/var/tmp`, `/dev/mqueue`, `/work` with the places of 1.3 below it;
    - `/run`, `/run/.containerenv`; `/etc/` with `hosts`, `hostname`, `resolv.conf`, `passwd`, `group`;
    - `/dev`, `/dev/pts`, and `/dev/` with `null`, `zero`, `full`, `tty`, `random`, `urandom`;
    - `/proc` and `/sys` with everything below them, because the runtimes mask different places there by version;
  - `/proc/sys`, `/proc/sysrq-trigger`, `/proc/kcore`, `/proc/keys` and `/sys/firmware` must be mount points, because podman's `inspect` does not show its masks;
  - each entry of `readOnlyHomeFiles` is a mount point with `ro`, and each folder above it up to `/work/home` is a mount point. This holds in a run and in the probe; in the probe the adapter is the one whose variable `WB_ADAPTER_<ID>_BINARY` is set;
  - in `/proc/self/limits` the core size is exactly 1, soft and hard, and the file size is not above the asked value.
- The worker sets these two limits itself, soft and hard, for both runtimes.
  - The core size in `harden`: exactly 1. 0 is not enough, because only 1 stops a core dump that goes to a program. If it cannot be set, for example because the hard limit is already 0: exit 30 with the item `core_limit_refused`. The worker does this in `process` too, because it does not know its profile yet at that moment. The launcher has set the same value there, so nothing changes; that the launcher sets it is proven by the launcher's own test.
  - The file size when it has read the snapshot and before the self-check. Only here a hard limit that is already lower is kept.
- Our filter allows a process its own limits. The probe has no snapshot and uses 1 MiB, as the probe of part C.
- One filter below ours does not prove that it is the runtime's: a unit can have one too. So the probe also reads two answers of the runtime. In `/info`, seccomp must be named, with the profile `default` (podman) or `builtin` (Docker). In the container's `SecurityOpt` there must be `no-new-privileges` and nothing else. On podman the answer of `/info` proves nothing: it says `default` also when podman is configured without a profile (measured). There the number of filters alone carries the proof: at least one before ours. Without a profile it was 0 (measured), so the self-check refuses that. A filter of the unit, or a weaker profile in podman's configuration, can be taken for the default profile; this is a known limit (section 8).
- The worker ignores `SIGXFSZ` itself, because no launcher did (C 1.2 step 11).
- The probe is a real container with the options of 1.3 and an empty workspace. In it the probe itself first makes `home` and `repo-agent-config`, so the runtime makes nothing. It puts one file of 8 KiB into `repo-agent-config`: if the runtime copied it into the mask of 4 KiB, the container would not start, and the probe finds that instead of the first real task. `--capabilities` runs before the self-check, because it names the files of the home folder; the probe checks these names, makes the files and binds them as in a run. It runs for each configured image at the start, each hour and at SIGHUP. In the same round `--version` and `--capabilities` run in the image, with the same options, the labels and a time limit of 10 s; the version must be that of the daemon (C 1.5).
- The probe also compares the limits that really hold, because a runtime may drop one without a word (podman does, 2.1). In `--self-check --container` the worker prints one line of JSON on stdout before it exits 0, with four files of its own cgroup (`/sys/fs/cgroup`, readable there: measured), each as text without the line end: `{"memoryMax":"…","memorySwapMax":"0","pidsMax":"…","cpuMax":"100000 100000"}`. D-04 writes it, D-03 reads it. The daemon compares it with what it asked for. A missing file is a failure, so a node without cgroup v2 has no `container`. An unknown answer to "rootless?" counts as rootful.
- An image passes by its self-check, its limits and its version. Whether the agent program is there and healthy is the answer of `--capabilities`; it decides only about the adapter. So the product image, which has no agent before part E, passes the probe, and its adapter is not offered.
- If one image fails, its adapter is not offered. If none passes, `isolation/container` is absent.
- Value of the capability: `{"runtime": "podman"|"docker", "version": <text>, "rootless": <bool>, "images": {"<adapter>": "sha256:…"}}`, at most 16 images. It is a third key of the host next to those of C 4, so at most 58 adapters fit.
- `status` names the reason as one word, with the adapter behind it. The words:
  - socket: `no_socket`, `socket_path_not_absolute`, `socket_not_readable`, `not_a_socket`, `socket_open_to_others`, `socket_of_another_user`;
  - runtime: `runtime_no_answer`, `unknown_runtime`, `rootless_docker`, `rootful_podman`, `rootful_not_accepted`, `seccomp_not_named`;
  - image: `image_missing`, `version_differs`, `no_adapter`, `home_file_name`, and `too_many_images` for each one after the first 16 (in the order of the adapter ids), which is not probed;
  - container: `bind_source`, `create_call`, `create_warning`, `create_answer`, `inspect_call`, `differs_` with the field of 1.2 step 3, `attach`, `start_call`; before the create call also `workspace_path`, `root_user` and `limit_zero`;
  - result: `limit_not_set`, `self_check_` with its item (`self_check_failed` for an item that is not on our list), `probe_timeout`, `probe_protocol`, `probe_failed`;
  - adapter of an image that passed: `adapter_unavailable` (its health is neither `healthy` nor `degraded`, for example because the agent program is missing) and `report_too_big` (the control plane would refuse its entry). The profile is reported; only this adapter is not offered;
  - withdrawal after a run, without an adapter behind it, until the probe that follows has ended: `sandbox_setup_failed`, `self_check_failed`.
- After `no_socket`, `runtime_no_answer`, `probe_failed`, `probe_timeout`, `create_call`, `inspect_call`, `attach` and `start_call` the probe runs again after a minute, because these can go away by themselves. The other reasons wait for the next hour, a SIGHUP or a restart.
- A limit that the runtime cannot set, for example CPU in a rootless session, is a failure of the probe. The profile is then absent; it is never reported with a limit missing.

### 1.6 End, kill and orphans

- **States.** The answer of the runtime becomes one of four states. *Created*: it never ran, so `workerSpawned` is false. *Running*: also `paused`, `restarting` and podman's `stopping`. *Ended*: `exited`. *Gone*: "no such container" (404). Measured: `created`, `running`, `stopping`, `exited` and 404; `paused` and `restarting` come from the description of the API. Everything else, also "removing", a state that we do not know, and a container with our name but without our labels, is an error and never "gone".
- **"Gone" counts only after the launcher mode is dead**: collected, or after a restart no longer in the process table (C 7). A create call can still arrive after that: both runtimes finished every create and every start call whose client was killed (measured). Such a container never runs, because the start is only sent after the answer to the create call, by the process that is dead. So the evidence is safe, and the container is removed by the round below.
- **End.** The launcher mode has ended. The daemon asks for the state; if the container still runs, it kills it. It reads the exit code and the mark for memory, and removes the container. Evidence is read only after the state is "gone". A stopped container has no process left.
- **Every 60 s**, as 04 §15 says, the daemon lists the containers with its `wb.node_id` and removes those of no living attempt, also of the same boot. It makes the list first and reads the living attempts after it, so it never hits one that has just begun. The containers of a running probe (1.5) count as living; without that the round would kill them.
- **Kill.** Every kill of C 7 also kills the container by its name. If the runtime does not answer, the death is not confirmed: no evidence is read, no workspace is deleted, and the cleaning is tried again as for any leftover.
- **Remove** never uses the runtime's `force`. On podman it first asks the program to stop and waits: the container was still `stopping` after 2 s (measured), and the wait is believed to be as long as our time limit of a call. So `remove` does: kill if it runs, ask until the state is *ended* or *created*, delete, ask until *gone*. Measured on both with a program that ignores SIGTERM: *ended* less than 0.1 s after the kill, 404 less than 0.1 s after the delete (2.4).
- **Memory.** The limit itself holds on both runtimes. The mark of the runtime does not carry the code: podman 4.9.3 leaves `OOMKilled` false in every case, Docker sets it also when only the agent was killed (measured). Instead:
  - When only the agent was killed, the worker lives. After the agent has ended it reads `memory.events` of its own cgroup. If `oom_kill` is above 0, the run ends with `limit.memory`, also when the agent reported a success, as in part C. A cancel, a deadline, a shutdown and a `policy.violation` go first. The agent cannot write that file. So the code comes from the worker here, as `limit.output` already can; 09 §1 gets a note. The daemon needs no change for it: `supervisor/frames.rs` checks no list of codes (read in the code).
  - Not the rule of C 6, which also wants `oom` above 0: podman puts the limit on a cgroup above the one that the worker sees, so there `oom` stayed 0 while `oom_kill` was 1 (measured; Docker shows 1 and 1). The price is a known limit: a kill because the whole machine had no memory left also counts as `limit.memory`. The rule of `process` does not change.
  - If the file cannot be read after the run, although the self-check could read it: a success becomes `sandbox.setup_failed`, because nobody can vouch for it, and a failure keeps its own code. This is an end event of the worker, so the agent counts as having run and the profile is not withdrawn.
  - When the worker itself was killed there is no end event. If Docker's mark is set, and the daemon had no reason of its own to stop it, the code is `limit.memory`. On podman it is `worker.crashed` with `signal`. The daemon does not guess from code 137. Known limit: such a run can be tried again, up to the bounds of the retry rules.
- **Usage.** Only the duration is reported. CPU and memory stay empty, as in C 6 where nothing was measured.
- **Daemon killed.** The launcher mode dies with it, the connection closes, the worker sees the end of stdin and exits 20 (measured in SP-08 and again in 2.2, with an attach over the API and a kill of the process that holds the connection: podman with and without `StdinOnce`, Docker only with it). This is only the fast way; the next start of the daemon is the sure one.
- **Start of the daemon.** The start itself never asks a runtime, because a runtime can hang. It takes a slot for each open attempt of a container and hands all of them to the thread of the cleaning round above. That thread begins at once and repeats every 60 s. For each such attempt it looks for the container by its name, with the node id of the attempt, kills and removes it, and only then records `worker.orphaned` as in C 7. Until the end is confirmed the attempt stays open and holds its slot. Meanwhile other work goes on in the slots that are left; when none is left (`max_workers = 1`), a command is refused with `capacity`. An attempt whose line `ended` is already in `commands.log` does not ask the runtime again: that line is written only after the end of the container was confirmed. The same round then removes every container of this node without a living attempt.
- **Record.** It gets the profile, the socket of the runtime, and whether root was accepted as its owner. Only the runtime at that socket may answer "gone" for this attempt, also when `daemon.toml` names another one by now or none. If it cannot be reached, the attempt stays open, and `status` names the socket. The `spawned` line of `commands.log` has the same two facts, as the optional fields `runtimeSocket` and `acceptRootful`. If the record is missing or cannot be read, the runtime of that line is asked. A line without the fields means `process`. Known limit: another runtime behind the same path is not noticed; the README says that the daemon must have no open attempt when the runtime is replaced.
- A container with our node label and a broken worker label is removed by its id and logged.
- Foreign containers are never touched: neither the label of another node nor a container without our labels.

### 1.7 Image and `daemon.toml`

```toml
[container]
socket = "/run/user/1000/podman/podman.sock"
accept_rootful = false

[adapters.claude-code]
image = "sha256:<64 hex digits>"
```

- An adapter has `binary` or `image`, not both. So one adapter runs in one profile on one node. This is a limit of M3, not a rule of the design.
- The image is built on the node by `deploy/worker-image/build.sh`, and never published (10-PM-4 (a)). An image that was never in a registry has no registry digest, so the pin is the image id, a SHA-256 digest over the content (section 7, choice 2). The script prints the line for `daemon.toml`; a person copies it. The parser takes only `sha256:` and 64 lower-case hex digits, and the image id of the created container is compared with it, without the prefix (1.2 step 3). Podman prints ids without the prefix; `build.sh` adds it. The same recipe gave another id in each runtime (measured), so an id belongs to one build in one store. Every answer to the create call other than 201 is a failure: for an image that is gone Docker says 404 and podman 500 (measured). So a missing image is found in the list of image ids before the create call (1.2 step 2).
- Base: `debian:trixie-slim`, by the digest that `Dockerfile` already uses. Inside: `wb-worker` of the same build as the daemon at `/usr/local/bin`, and the adapter program at `/opt/wb/adapters/<adapter id>`. A new version of the daemon needs a new image.
- **What the image fixes:** entrypoint `["/usr/local/bin/wb-worker"]`, no `CMD`, no variable, label, volume or health check, user 65534. Nothing in it can be written by everyone except `/tmp`, and it has no setuid or setgid file.
- Part D builds the product recipe without an agent program, and on top of it two test images: one with the fake agent, one with the probe agent. They are two, because an adapter has one program path. The real CLI enters the recipe with part E.
- 10D-01, 06 and 10C-16 need test variants: a worker without its filter, one that stays dumpable, one that ignores the end of stdin, and the program `refuse` next to the fake agent. The job builds them on top of the test images (D-08). A variant replaces the file `/usr/local/bin/wb-worker`; another entrypoint would have no effect (1.3).
- **Rootful.** 08 §6.4 allows it only after a written acceptance. On the node that is `accept_rootful = true`; without it the profile is not reported. It is for Docker only: rootful podman was never measured and is refused with its own reason, also with `accept_rootful`. The other half, the flag and the audit record on the server, is due before M4 dispatches a task.

## 2. First task: the measurement

D-01 uses no code of part D: `curl` on the runtime's socket with the options of 1.3, the example `refuse` of part C (it loads our filter with any error code) and the fake agent. It prints facts and judges nothing. Run for rootless podman and rootful Docker, and for rootless Docker if the hosted image can start it.

| # | Question | What follows |
|---|---|---|
| 1 | Which runtimes and versions are on the hosted image, which API version, rootful or rootless, which cgroup controllers a rootless session has, which security options are on | The versions named in section 3. No controller for CPU: the job sets up the delegation, and the README names it as a requirement |
| 2 | The default profile and our filter together: every call of the list of 10C-16, with the runtime's profile alone, with ours at error 44 on top, and with ours at `EPERM` on top. Number of filters before and after | Ours must answer (44, then 1). If the runtime's error wins for a call that the self-check tries, or our filter cannot be loaded: the fallback of ADR-0029 is a JSON profile for the runtime. That replaces the default profile, so it needs a dated note, the security-reviewer, and the PM if a call passes that is refused today |
| 3 | `/dev/shm`, `/run`, `/usr`, `/var/tmp` with the options of 1.3: there, writable? | The option for `/dev/shm`. A place that stays writable is a stop, not a note |
| 4 | Owner of the files in `/work`, seen from both sides; can the daemon delete what the agent made; does the proxy socket answer | The user option for each runtime. Rootless Docker: believed to fail here (choice D-1) |
| 5 | What `inspect` shows that nobody asked for, for every field of 1.2 step 3 (with a proxy variable set for the runtime service). What `/proc/self/mountinfo` shows inside, and which of these mounts the worker can write. Which warnings the create call gives | The comparison of 1.2 step 3; the fixed list of 1.5 |
| 6 | Log driver `none` together with attach; the exit code after the end; the end of stdin when the client is killed, again, with these options | 1.2 and 1.6 |
| 7 | The mark for memory: agent over the limit while the worker lives; worker over the limit | 1.6 |
| 8 | Create with the id of an image that is gone: error, and no pull. What the id is a digest of, in each runtime | 10D-08; choice 2 of section 7 |
| 9 | Capability sets, `no_new_privs`, pid 1, interfaces, as the worker sees them; also whether an unreadable, read-only tmpfs over `/work/repo-agent-config` gives exactly `EACCES`, and whether the agent can change its mode or rename it | 1.5 |
| 10 | The read-only files of the home folder as in 1.3: is the order of the mounts right (`/work`, `home`, `.claude`, the file); do write, replace, remove and rename of the file and of each folder above it fail; can the agent still write other files there | 1.3. If not: due together with D-2 |
| 11 | The limits that really hold, read from the cgroup of the running container and from `/proc/<pid>/limits`: memory, swap, pids, CPU, core, file size. What the runtime says if it cannot set one | 1.5, the probe |
| 12 | The names of the states in the answers of both runtimes, among them right after create, while stopping, and while removing. What happens to a create or start call whose client is killed | 1.6 |

A question without an answer is written down as open, and what rests on it is not built.

### 2.1 Answers

Measured on 2026-12-25 in run 51697360608 (commit 830e68d): rootless podman 4.9.3 (API 1.41, `crun`) and rootful Docker 28.0.4 (API 1.48, `runc`), kernel 7.0, cgroup v2, x86_64. The run had questions 1 to 9 in their first form.

| # | Answer |
|---|---|
| 1 | Both runtimes answer. The session of the rootless user had `cpu`, `memory` and `pids` before the job changed anything. A CPU limit is accepted by both. Rootless Docker cannot be installed there: **open**, so D-1 stays "refused, with the reason" |
| 2 | Our filter works on top of both default profiles: every call of the list gets our error (44, then 1), except `clone3` and unknown numbers, which get `ENOSYS` as designed. Filters: 1 before, 4 after. No JSON profile is needed. Podman's profile alone lets `unshare`, `mount` and `keyctl` through, so ours is what closes them |
| 3 | `/dev/shm` is not there with the IPC mode `none`. `/usr`, `/etc` and `/run` cannot be written. `/var/tmp` can on podman, not on Docker: closed by 1.3 |
| 4 | Podman with `keep-id` and Docker with the user's numbers: the agent can write, the files belong to the daemon's user, the daemon can delete them, the proxy socket answers |
| 5 | The differences of `inspect` stand in 1.2, the mounts in 1.5. No warning in any create call, also not for the limits that podman dropped. `/dev/mqueue` can be written on both: closed by 1.3. AppArmor: Docker `docker-default`, podman unconfined; we do not rest on it |
| 6 | With the log driver `none` an attached client gets both streams and the exit code. The end of stdin at the death of the client: 2.2, e |
| 7 | 1.6, "Memory" |
| 8 | An image that is gone gives an error and no pull. Both runtimes gave the same id for the same base image. So it is believed to be the digest of the image configuration, in both |
| 9 | No capability in any set, `no_new_privs`, only `lo`, own pid namespace. The unreadable tmpfs hides `/work/repo-agent-config`, with "Permission denied". File size: 1 GiB on Docker, unlimited on podman |
| 11 | Memory, swap 0, pids and CPU hold in the cgroup on both; two busy loops got 0.5 CPU as asked. Values that cannot be set: Docker mostly refuses them, at create or at start; podman takes most of them without a word (run of 2.2) |

### 2.2 Second measurement

Measured on 2026-12-25 in run 51700883511 (commit 9423a6f), with the same runtimes and machine as in 2.1, through the API. All mounts were in the typed form.

| # | Question | Answer |
|---|---|---|
| a | The closed places of 1.3 | Both hold on both runtimes: one mount at each place, `ro`, no file can be made, a remount is refused. Control: without our mounts podman lets the worker write in both, Docker in `/dev/mqueue`. Docker drops a typed mode of 000; 0755 is kept by both |
| b | The read-only home files with the binds of the folders | They hold on both, for the file bound onto itself and for one from outside (1.3). The line "replace `.claude` by a link: ok" is no gap: the script removes the folder, which fails, and then `ln` makes the link inside the folder that is still there (`.claude/tmp`). A source that is missing: Docker refuses the typed form, podman makes the folder in both forms |
| c | The mask over `/work/repo-agent-config` with `ro` | The agent cannot change its mode or owner, rename, remove or replace it, on both. "Permission denied" only on podman. On Docker the agent can list the empty mask (1.3). Podman copies the hidden files into the mask. One extra variant ended with exit 1: Docker refuses the option `tmpcopyup`. That does not matter, because Docker never gets such an option |
| d | `memory.events` from inside, agent killed, worker lives | Podman: `oom` 0, `oom_kill` 1. Docker: 1 and 1. Control below the limit: 0 and 0 (1.6) |
| e | The end of stdin when the process that holds the connection is killed | It arrives on both with `StdinOnce` true. Docker with false: it does not, also when the client only closes. SP-08 stands |
| f | States; killed calls | 1.6 |
| g | API version | 1.41 works on both. Docker refuses everything above 1.48; podman takes all that were tried |
| h | `/run/lock` in our image | Mode 1775, also in podman's tmpfs at `/run`; no file can be made. Control: in the base image podman lets the worker write there |
| i | Seccomp in podman's `/info` | It says `default` also without a profile. Filters before ours are then 0, and ours alone still gives its own error for 42 of the 45 calls |

Also: `build.sh` built the product image and both test images on both runtimes, and each answers `--version`. Rootless Docker did not start on the hosted machine within 60 s, so D-1 stays as it is.

### 2.3 What D-03 builds

Closed: nothing waits for a measurement any more. After D-02:
- the connection with the check of the socket, the time limits, and the question which runtime it is; the refusal of rootless Docker and rootful podman;
- the create body as a pure function: every row of 1.3;
- the comparison with `inspect` as a pure function, with one table for each runtime from the log of D-01;
- the launcher mode, steps 1 to 5, with the codes 70, 71 and 72;
- `state`, `kill`, `remove` and `leftovers`. The names of the states stand in 1.6; every other name is an error, and an error never means "gone";
- the probe: the containers, the line with the cgroup limits, version, `/info`, `SecurityOpt`, the reasons.

### 2.4 Third measurement

Measured on 2026-12-25 in run 51704694580 (commit e6a2dd1), with the same runtimes. Every tmpfs was sent as a text, as in 1.3 (the sizes written as `4k` and `64m`).

| # | Question | Answer |
|---|---|---|
| a | The four places | Accepted on both. In `mountinfo` the mask and the two closed places are `ro`, `/tmp` is `rw`; the modes are 000, 0755 and 1777, the owner is root. `/tmp` can be written, the closed places cannot, the mask gives "Permission denied". Control: Docker with `notmpcopyup` does not start ("invalid tmpfs option") |
| | What `inspect` shows | `HostConfig.Tmpfs`: 1.2 step 3. Our binds: Docker in `HostConfig.Mounts`, with `Binds` empty; podman in `HostConfig.Binds`, with `HostConfig.Mounts` empty. `Mounts` at the top level has the binds and no tmpfs, on both |
| b | A file of 8 KiB below the mask | Both start, and the worker cannot open the mask. Control: podman without `notmpcopyup` does not start ("No space left on device") |
| c | `remove` as in 1.6 | Both calls answer 204; the times stand in 1.6 |
| d | `NCPU` | 4 on both, as the machine has |

Rootless Docker was not there in this run either.

## 3. What proves each criterion

**Job K**: new job `sandbox-container` in `ci.yml`: hosted `ubuntu-24.04`, no job container, runner user. It runs `scripts/container-check.sh`: records the machine, builds the images in the job, runs the 8 keys one at a time for each runtime, and counts them itself. A missing or skipped key is a failure. Images are never an artifact or a cache. The script refuses to run anywhere else, as `sandbox-check.sh` does.

Runtimes: rootless podman (4.9.3) and rootful Docker (28.0.4) of the hosted image; the script records the versions of each run. Every key runs on both. All tests are in `crates/wb-acceptance/tests/d_container.rs`, `t10d01` to `t10d08`.

| Criterion | How | Control |
|---|---|---|
| 10D-01 | No socket; image id that does not exist; an image whose worker leaves out its filter, and one that stays dumpable (the test build of part C) | The good image, and `container` is reported |
| 10D-02 | The fake agent runs as in part B; at the moment of the removal the exit code was read; afterwards no container and no workspace | A container without our removal is still there after its end |
| 10D-03 | The test inspects the running container itself and compares fields of the list in 1.2 step 3, `Runtime` and `CgroupParent` among them, with its own code. A few that only the daemon compares have unit tests there; they are named in `WB-010.md`, "Part D, results". On podman it allows what podman adds after the start (1.2) and nothing else. `inspect` shows what was asked for, so the test also reads what holds: seccomp mode, number of filters, capabilities and uid from `/proc/<pid>/status` of the worker, its mounts from `/proc/<pid>/mountinfo` or from inside, the limits of the cgroup, and core and file size from `/proc/<pid>/limits`. It searches the whole answer for a marker that is in the prompt, in the daemon's environment and in the runtime's proxy variable | The same comparison finds each fault in a container that the test starts with that one option changed |
| 10D-04 | Writes to `/usr`, `/var/tmp`, `/run`, `/run/lock`, `/dev/shm`, `/dev/mqueue` and a host path; the actions of 10C-04 to 07, 16 and 17, with the same probe agent. 10C-16 at error 44 and in the product | A container of the same image with the runtime's own defaults, as root where a write needs it. For the network: with a network. 10C-04: the allowed name is reached |
| 10D-05 | Allowed test host through the proxy, as 10C-08 | Without the entry in the allowlist: 403 |
| 10D-06 | Daemon killed with SIGKILL while the agent runs, then started; container gone, `worker.orphaned`. A second case with a container that ignores the end of stdin, so that it still runs at the new start. A stray container with the label of this node, which no record names, so that only the search by label can remove it. A foreign container with another node's label stays | Before the new start, the container of the second case is still running |
| 10D-07 | The report on both runtimes: `rootless` true and false. Rootful without `accept_rootful`: not reported, with the reason | The two runtimes are each other's control |
| 10D-08 | Image removed after the report; another image with the same tag is there. `sandbox.setup_failed`, no container, no pull, the profile is withdrawn | With the image back, the same command runs |

**Not provable there:** another machine or runtime version, arm64, SELinux, Docker Desktop and macOS (S-09), the real CLI, a rootless runtime under the system unit. Rerun on an ordinary machine before M4 closes, together with part C. The script refuses to run there today; how a person starts it on such a machine is open for both parts and is settled before that rerun.

**Lessons of part C, as rules for every task:**
- A denial test without its control is not finished. The control is seen to succeed on the same machine.
- A wait that runs out prints the log of the daemon, the state of the container and its last lines of stderr.
- Each private copy of the repository has its own target folder; the test build and the normal build never share one.
- The full pipeline (`ci.yml`, all jobs) runs on the trial branch three times: after D-02, after D-06, and at the end. Not only at the end.
- The normal build is proven too: the last step of `container-check.sh` installs daemon and image without a feature and runs the probe of 1.5.
- Each test is seen red once, by a fault or by the changed option.

## 4. Tasks

**D-01 Measurement**
- Owner: devops-engineer. Tier: critical. securityReview: true.
- Files: `scripts/container-measure.sh` (new), the workflow file on the trial branch (never merged; read-only permissions, no secret).
- Do section 2. The answers go to the architect as the log of the run, with its commit. The script is deleted with D-08.

**D-02 Manifests and skeleton**
- Owner: backend-engineer. Tier: standard. securityReview: true (new dependency, `daemon.toml`).
- Files: `Cargo.toml`, `Cargo.lock`, `crates/wb-daemon/Cargo.toml`, `crates/wb-daemon/src/{main.rs,config.rs}`; once, then handed over: `crates/wb-daemon/src/container/mod.rs` with the signatures of section 5.
- `bollard` only for Linux and only in `wb-daemon`, without its TLS features. `cargo deny` runs on the trial branch first; a licence outside the list stops the task.
- The check of the socket (1.2) is a function in `config.rs`; D-03 calls it at each connect.
- Unit tests: each new line of 1.7; both keys of an adapter; a tag, a short id, upper-case digits and a missing prefix instead of an id; a relative or TCP socket; a socket of the daemon's user, of root with and without `accept_rootful`, and of a third user; a folder above it that everyone can write; `DOCKER_HOST` set and ignored.

**D-03 Runtime client, launcher mode, probe**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-daemon/src/container/`.
- Do 1.2, 1.3, 1.6 (the calls), the probe of 1.5, in the order of 2.3. Tests also for: a connection lost in step 5; a container that ends with 71 or 72; rootful podman with and without `accept_rootful`; a source that is missing, a link or of the wrong kind; `cpuCores` above the processors of the machine; a `remove` of a container that runs. The options and the comparison with `inspect` are pure functions with tests on every system, one test for each field.
- Covers (product): 10D-01 to 05, 07, 08.

**D-04 Worker in the container**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files: `crates/wb-worker/src/{main.rs,run.rs,run/tests.rs,self_check.rs,harden.rs}`.
- Do the worker's side of 1.5. The rules of `process` do not change; a test shows that a snapshot of one profile never gets the rules of the other.
- Do the two limits of 1.5 and `limit.memory` of 1.6. Tests: a hard limit for the file size that is already lower (kept) and one for the core size (`core_limit_refused`); a home file without its mount, without `ro`, and with one folder above that is no mount point; `memory.events` of podman (`oom` 0, `oom_kill` 1), of Docker (1 and 1) and without a kill; the file missing after a success and after a failure; each reason that goes first.
- Unit tests from sample files (the mounts of both runtimes from the log of D-01): no filter before ours; growth by one too few and one too many; a mount point that is not on the list; `/work/repo-agent-config` readable, missing, with `EACCES`, and with `EACCES` but without a mount or without `ro`; a closed place without its mount; a `/tmp` that cannot be written; a `deny` entry that opens.
- Covers (product): 10D-01, 04.

**D-05 Image**
- Owner: devops-engineer. Tier: standard. securityReview: true.
- Files: `deploy/worker-image/` (new: recipe, `build.sh`, README).
- `build.sh` searches the worker of the product image for the texts of the test switches (`scripts/switch-texts.sh`) and stops if it finds one.
- Do 1.7. The recipe has no shell as entrypoint, no volume, no health check and no secret. The README names what the administrator must do: socket, a login session that stays for rootless podman, controllers, `accept_rootful` and what it means.

**D-06 Integration**
- Owner: backend-engineer. Tier: critical. securityReview: true.
- Files, in `crates/wb-daemon/src/`: `supervisor/`, `profile.rs`, `adapters.rs`, `session.rs`, `state.rs`, `grants.rs`, `failpoint.rs`.
- Do 1.4, the report of 1.5, 1.6, and the files of the home folder that 1.3 wants before the container is created. The order of a start in C 1.1 stays; step 6 does not exist here.
- Unit tests: names of home files that are absolute, empty or have `..`, and a link in the place of a folder; code 72 with a container that runs and one that has ended; each refusal of 1.4; `/home/u/.ssh` accepted, also where `/home` is a link to `/var/home`; `/root/.ssh` accepted; `/var/lib/wb-daemon/.ssh`, `/root`, `/home`, a single file below `/`, `/opt/x`, `/sys/class` and `/run/docker.sock` refused; a record whose socket is no longer the one of `daemon.toml`; "gone" while the launcher mode lives; a container of the same boot without an attempt; a container without a grant, with one for another folder, and with the right one; a runtime that does not answer at a kill, at the end and at the start; a record of each profile after a restart; a foreign label; the budget of the capability report.
- Covers (product): 10D-01, 02, 06, 07, 08.

**D-07 Criteria**
- Owner: qa-engineer. Tier: critical. securityReview: true.
- Files, in `crates/wb-acceptance/tests/`: `d_container.rs` (new), `support/`, and `ci11_features.rs` if a switch is added.
- Do section 3, against this file from the start. The harness always writes a grant for the repository, because a container needs it too (D-3).
- 10D-04 also tries the read-only files of the home folder: write, replace, and rename of the folder above. Control: another file in the same folder.
- One more test without a criterion, as part C has: an agent above `memoryMb` ends with `limit.memory`, and a file above `maxFileBytes` is cut off, on both runtimes. Control: below the limit both succeed.
- The test repository has more than 4 KiB of agent configuration, for example a `CLAUDE.md` of 8 KiB, and 10D-02 runs with it (1.3).

**D-08 Job**
- Owner: devops-engineer, after D-01 and D-05. Tier: critical. securityReview: true.
- Files: `scripts/container-check.sh` (new), `scripts/pipeline-check.sh`, `.github/workflows/ci.yml`; removes `scripts/container-measure.sh`.
- `container-check.sh` builds the test variants of 1.7. In a container with the options of 1.3 it lists every folder that the worker's user can write; only `/tmp` and `/work` with what is below them may be there (`/proc` is left out). This also finds a place that nobody thought of. `/tmp` must be on the list: that shows that the search works.
- It also searches the product image for the texts of the test switches, and checks from inside, as the worker's user, that each top-level folder that 1.4 does not name (such as `/root`, `/home`, `/mnt`, `/srv`) is empty or closed.

**D-09 Full run and results**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: none. All jobs on the final tree, the mutation proofs, the list of what is NOT RUN, for the EM.

No file has two owners at the same time.

**Order.** At once, in parallel: D-01, D-02, D-04, D-05 (one devops-engineer takes D-01 first; D-05 is a second one or follows) and D-07. D-06 starts after D-02, against the signatures. The second measurement (2.2) belongs to D-01 and comes first. D-03 starts after D-02; the security-reviewer has read this file and agreed. All three measurements are done (2.1, 2.2, 2.4). D-08 follows D-01 and D-05. D-09 is last. Critical path: D-01, D-03, D-06, D-09.

The architect's dated notes are written (2026-12-25): 01 §9.2, 02 §3, 04 §5, §7.2, §8.2, §9.3, §9.4 and §15, 08 §5, §6.4 and §16, 09 §1, ADR-0003, ADR-0016, ADR-0029, and 10.8. They point to `WB-010.md` for the status, so the acceptance does not change them. After the PM's answer to D-3, also: 01 §4.4 and §5.4, 04 §8.2 and §16, 05 (guard of E3), 08 §4 and §16, and a fourth note in ADR-0003. "Matching at dispatch" in 08 §4 has the same condition; it is a duty before M4 (section 8).

## 5. The signatures between D-03 and D-06

D-02 writes them, D-03 fills them, D-06 calls them. All calls block, with the time limit of 1.2.

```rust
/// Arguments of the launcher mode. All are visible to every user of the machine: no secret.
pub struct Launch { pub worker: Uuid, pub execution: Uuid, pub node: Uuid, pub boot: Uuid,
    pub parent: u32, pub runtime: Socket, pub image: ImageId, pub attempt_dir: PathBuf,
    pub adapter: AgentFrameworkId, pub limits: Limits,
    pub home_files: Vec<PathBuf> }                   // relative to /work/home
impl Launch { pub fn command(&self, daemon: &Path) -> Command; }

pub fn launch(args: &[OsString]) -> ExitCode;        // the mode; 71 for each failure

/// Also kept in the record. The owner is checked at each connect.
pub struct Socket { pub path: PathBuf, pub accept_rootful: bool }
/// `wb-<worker id>`, or the id of a container that `leftovers` gave.
pub struct Name(String);
impl Name { pub fn of(worker: Uuid) -> Name; }

/// `out_of_memory`: the mark of the runtime. Podman never sets it, so `false` says nothing.
pub enum State { Created, Running, Ended { code: i32, out_of_memory: bool }, Gone }
// `node`: a container without this label is an error, and is never touched.
pub fn state(at: &Socket, node: Uuid, name: &Name) -> io::Result<State>;  // Err: not known
pub fn kill(at: &Socket, node: Uuid, name: &Name) -> io::Result<()>;
pub fn remove(at: &Socket, node: Uuid, name: &Name) -> io::Result<()>;    // Ok only when gone

/// Every container with the label of this node. `None`: the label is missing or broken.
pub struct Leftover { pub name: Name, pub worker: Option<Uuid>, pub boot: Option<Uuid> }
pub fn leftovers(at: &Socket, node: Uuid) -> io::Result<Vec<Leftover>>;

/// `health`: from `--capabilities` in the image.
pub struct Proven { pub runtime: Runtime, pub version: String, pub rootless: bool,
    pub health: AdapterHealth }
/// `worker` names the containers of the probe.
pub fn probe(config: &Container, image: &ImageId, adapter: &AgentFrameworkId, node: Uuid,
    boot: Uuid, worker: Uuid, data: &Path) -> Result<Proven, &'static str>;
```

`Err` never means "gone". A caller that gets it treats the container as alive. `Gone` counts only after the launcher mode is dead (1.6).

Which runtime answers is no argument: the mode asks for the version at each start and takes the options and the table of expected values (1.2) from the answer. An answer that names neither podman nor Docker is a failure. `ImageId` always holds the form with `sha256:`; only `container/` turns it into podman's form.

## 6. Risks and who verifies

| Risk | Verifies |
|---|---|
| The runtime or the image adds a mount, a variable or a right that nobody asked for | security-reviewer on the comparison of 1.2; 10D-03 |
| The two filters do not work together and nobody notices | D-01 question 2; the self-check (growth of the count, `EPERM`); 10D-04 at error 44 |
| Evidence is read or a folder deleted while the container runs | code-reviewer and security-reviewer on 1.6; the tests with a silent runtime |
| Another runtime answers "gone" after `daemon.toml` was changed, or somebody else answers at the socket | security-reviewer on the record (1.6) and the socket check (1.2); unit tests of D-02 and D-06 |
| The agent writes its own user settings in the home folder | The self-check of the mounts (1.5); 10D-04 |
| A container stays after a crash | 10D-06, second case |
| A foreign container is killed | code-reviewer on `leftovers`; 10D-06 |
| Frames of the worker are on the disk in a log of the runtime | 10D-03: the log driver |
| Who can use a rootful Docker socket is root on the machine, and so is a daemon that was taken over | 08 §6.4; `accept_rootful`; the README; 10D-07 |
| Between `exec` and the first lines of `main` only the default profile holds | Accepted with ADR-0029; only our own code runs then |

## 7. Choices of the architect

How 10D-03 is read: "only the workspace and the proxy socket are mounted" means that no other place of the machine is mounted. The empty tmpfs of 1.3 show nothing of the machine; 08 §6.4 names the one at `/tmp`. The same holds for the files and folders of the workspace that are bound onto themselves (1.3), and for what the runtime adds itself (1.5). The PM confirmed this reading on 2026-12-25 (R-1, section 8).

1. **How the supervisor talks to the container.** (a) A launcher mode as a child process: one shape for both profiles. (b) The client inside the threads of an attempt: one process less, but a second kind of worker in every step of `attempt.rs`. Chosen: (a). Reversible, because only `container/` knows it.
2. **Pin by image id, not by a registry digest.** Follows from 10-PM-4 (a): an image that is never published has no registry digest. The id fulfils "pinned by digest" of 10D-02 and 08 §6.4, so their wording does not change: it is itself a SHA-256 digest over the content, the runtime finds the image by it and by nothing else, and another content has another id. A name or a tag is refused by the parser. What it is a digest of: believed, the image configuration, because both runtimes gave the same id for the same image (2.1). Another store of Docker is believed to use the manifest. Both name every layer by its hash. The id says nothing about who built the image: that is the person who copies it into `daemon.toml`. The PM confirmed on 2026-12-25 that the id counts as "pinned by digest" (R-2, section 8).
3. **No resource usage.** Reading it needs a second, running connection. Later, if somebody needs the numbers.
4. **SELinux** is not handled: on a machine that enforces it, the probe is believed to fail, and the profile is not reported.

## 8. Decisions for the PM

All points are decided. D-1 (a) and D-2 (a): "Quyết định thay PM (advisor) 8" of 2026-12-25; the PM can reverse them. D-3 (a), R-1 and R-2: the PM, "Duyệt lần 48". One change still needs the PM's approval: the text of 10D-03, when the lock of D-2 is built.

**Weaker than 08 or ADR-0029: none is planned.** The default profile of the runtime does not have to be replaced (2.1). No place stays writable that should be closed (2.2, a and h). ADR-0029 already accepted that no filter of ours holds before the first lines of the worker.

**Readings that the PM confirmed** (2026-12-25, "Duyệt lần 48"). Both are built. No text of a criterion changes.
- **R-1.** "Only the workspace and the proxy socket are mounted" (10D-03) means "no other place of the machine is mounted" (section 7). The container also has empty tmpfs, files of the workspace bound onto themselves, and what the runtime adds itself.
- **R-2.** "Pinned by digest" (10D-02, 08 §6.4) is fulfilled by the image id (section 7, choice 2).

**To tell the PM, no answer needed:**
- An execution with a `filesystem.readOnly` entry is refused in a container, because 10D-03 allows no other folder of the machine. Later together with D-2.
- Some blocked paths that are natural to write, such as `/root`, `/home`, `/etc/shadow`, the Docker socket or anything below `/var` (also the home folder of our own service account), refuse a container execution instead of being accepted (1.4).
- `WB-010.md` ("Part D"), 08 §6.4 and ADR-0029 point 6 say that podman's automatic tmpfs is off, that only `/tmp` is a tmpfs, and that `StdinOnce` is true. The effect is the same, the way is another: podman's tmpfs at `/run` stays but cannot be written, two empty closed ones lie over `/var/tmp` and `/dev/mqueue`, and `StdinOnce` is asked for but podman shows `false`. No criterion changes: 10D-03 and 10D-04 name none of this.
- Known limit: the agent can read the name of the daemon's user. In `process` it can stand in the path of the data directory. With rootless podman it is always there: podman writes the user into `/etc/passwd` of the container, and `/proc/self/mountinfo` shows podman's storage below the home folder. Moving the data directory, as in part C, does not help. A service user of its own does; on a personal machine the name is that of the person.
- Known limit: on podman a worker that is itself killed for memory is recorded as `worker.crashed` and not `limit.memory` (1.6). The limit holds.
- Known limit: on podman nothing proves that the filter below ours is the runtime's default profile (1.5). A container without any filter is refused. Ours holds in every case.
- Known limit: when the whole machine has no memory left and the kernel kills the agent, a container run ends with `limit.memory` too, and is not tried again (1.6).
- Known limit: if the connection to the container never closes and no end event comes, the attempt lasts until its wall clock limit. The launcher mode waits for the end of the streams and does not ask for the state meanwhile.
- Known limit: `enroll --force` with an ordinary token makes a new node with a new id. A container of the earlier node that belongs to no open attempt is then not removed, because the round looks for the new id only. One with an open attempt is removed. A person removes the others by their label `wb.node_id`. With a re-enrollment token (it names the node) the id stays, and so this limit does not arise. The server decides it: `node_gateway/enroll.rs` takes the id of the token, or makes a new one.
- Known limit: a machine whose Docker uses another default runtime than `runc`, or whose podman runs its containers outside `user.slice`, offers no `container` (1.2 step 3). `status` says `differs_runtime` or `differs_cgroup_parent`.
- Known limit: on podman another OCI runtime than the measured `crun` is not noticed, because `Runtime` is believed to be `oci` for each of them (1.2 step 3). The self-check of the worker tests what holds.
- Known limit: a container whose end the runtime does not confirm keeps its slot (1.6). With `max_workers = 1` the node then takes no work until the runtime answers: after a restart each command is refused with `capacity` until the old attempt is confirmed. `status` names the socket.

**Duties before M4** (not built; in the list of `WB-010-tasks.md` section 7 too):
- Admission refuses `credentialInjection = env` for `container`. Due before a first key can reach a node (1.3).
- The lock of `filesystem.deny` in the container (D-2 (a)). Due before M4 dispatches a task. It needs more mounts, so the text of 10D-03 must then name them, and that change needs the PM's approval.
- The dispatcher sends an execution whose source is a folder of the machine to a personal node only if the project is in the node's capability `consent/projects`, in both profiles (D-3; 08 §4, 05 E3). Otherwise the server sends tasks that the node always refuses. Without such a node the execution waits, and the UI says that the consent of the machine's owner is missing. The check of the daemon stays; it is the one that protects the machine. Limit: the capability holds project ids and no path, so a consent for another folder of the same project still ends in `consent_missing`, and the only node that fits is asked again after each wait (05 E5). M4 must show that reason to the user. Due before M4 dispatches a task.

**Functions that are missing, closed and not open:**

- **D-1. Which runtimes count in M3? Decided: (a).** 08 §6.4 names rootless Docker next to rootless podman. In rootless Docker a user that is not root is believed to have no right to the files of the workspace, and running as root inside is against 10D-03.
  Not measured: D-01 could not install it on the hosted machine. Until it is measured, a node with rootless Docker reports no `container`, with the reason in `status`. 10D-07 does not depend on it: rootless podman is its rootless case and rootful Docker its rootful one.
  (a) Recommended: rootless podman and, with a written acceptance, rootful Docker. Rootless Docker stays refused. If a later measurement shows that it works, it is added.
  (b) Support rootless Docker too: needs a way to change the owner of the files, more code and a new security review.
- **D-2. What happens with blocked files (`filesystem.deny`) in the container? Decided: (a).** The content is never copied, so the agent cannot read it from the working files in any case. But the lock on the path itself, as `process` has it, needs more mounts than 10D-03 allows. Shared machines will run only containers.
  Ordinary executions are not touched: the default of `readOnly` and `deny` is empty (08 §3), the unset ceiling for `readOnly` is empty too, and nothing in the server builds a snapshot or fills `default_policy` before M4 (read in the code, 2026-12-25). Only an organization, project, agent or task that sets such an entry itself is refused. 10D-02 therefore runs with the default of both fields.
  (a) Recommended: such an execution is refused for now, never run with half a lock. The lock is built before M4 dispatches a task; 10D-03 then names these mounts too, which needs the PM's approval.
  (b) Build the lock in part D: the same change of 10D-03 now, and a longer critical path.
  (c) Run without the lock: the content stays out, but the agent can create a file at the blocked path. This is weaker than 08 §3.

**Decided by the PM on 2026-12-25 ("Duyệt lần 48"):**

- **D-3. Must the owner of the machine agree before a folder of it is used in a container? Answer: (a), yes.** It replaces the part of ADR-0003 point 2 on a repository without consent. The approved texts disagreed; the reasons of the question stay here:
  - Yes, by the product goal §6 (running on a person's machine needs their confirmed access to repository, filesystem and shell) and 08 §16 (a control plane that was taken over cannot open a folder without consent). 04 §9.1 and 01 §5.4 say it in passing: the source is a local path "within the consent".
  - No, by ADR-0003 point 2, which the PM had accepted: a repository without consent goes to `container`. So did 04 §8.2 row 7, 04 §16 step 5, 01 (the overview of the node kinds) and the table of 08 §4, for Linux, macOS and Windows (with `allow_personal_nodes`), and the code of part C. All of them now have a dated correction.
  - Without the check, such a control plane could have any folder of the daemon's user outside the always-blocked list copied into a container, and sent to a host that its own policy allows.
  - (a) Chosen and built: every local source needs the consent, in both profiles.
  - (b) Not chosen: no consent in a container, as ADR-0003 said.
  - Shared and hosted nodes: nothing changes. Their source is a clone over `https` (04 §9.1), never a local path, and a clone needs no consent. The daemon does not know the kind of its node before M4, so until then a local path without a grant is refused on every node.
  - What (a) changes for a user: a personal node has only local sources. Without consent it then runs nothing at all, also not in a container. The way that ADR-0003 left open for a repository without consent is closed on personal nodes, on every system. It weakens no criterion.
