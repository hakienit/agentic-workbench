# The worker image

The daemon runs a worker of an `isolation = container` execution in this image
(`docs/specs/WB-010-tasks-d.md` 1.7). You build it on the node. It is never published, and nothing here
pushes it anywhere. Linux only.

The image holds `wb-worker` and, later, the agent program. **It holds no agent program yet** (the real CLI
comes with part E of WB-010), so today no real agent can run in it.

## Build

```sh
deploy/worker-image/build.sh podman /usr/local/bin/wb-worker    # or: docker
```

Copy the line that it prints into `daemon.toml`:

```toml
[container]
socket = "/run/user/1000/podman/podman.sock"
accept_rootful = false

[adapters.claude-code]
image = "sha256:..."
```

- Build **a new image for each new version of the daemon**, from the `wb-worker` of the same build. Another
  version is refused. The old image stays until you remove it (`podman rmi` or `docker rmi`).
- `wb-worker` must be a Linux build for the architecture of the node, without features (a test build is
  refused), and linked against a glibc that is not newer than the one of Debian trixie. A build in the
  Rust image of the `Dockerfile` at the repository root fits.
- The first build pulls the Debian base image, pinned by digest. The daemon itself never pulls.

`build.sh <engine> <wb-worker> fake <wb-fake-agent>` and `build.sh <engine> <wb-worker> probe` build the two
test images. They are for the test job, not for a node.

## What the administrator must do

The runtimes measured so far are rootless podman 4.9.3 and rootful Docker 28.0.4, both on x86_64 with
cgroup v2. Rootless Docker is not supported. Below, `<user>` is the user that the daemon runs as.

**1. The socket.** `socket` is the absolute path of a Unix socket; TCP and `DOCKER_HOST` are not used. It
must belong to `<user>` (or to root, with `accept_rootful`), and neither it nor a folder above it may be
writable by everyone.

- Rootless podman, as `<user>`: `systemctl --user enable --now podman.socket`; the path is
  `/run/user/<uid>/podman/podman.sock`. (The
  measurement started the podman service by hand; the socket unit has not been tried.)
- Docker: `/var/run/docker.sock`, and `<user>` needs the right to use it.

**2. Rootless podman: a login session that stays.** Without it the socket and the containers end at
logout: `sudo loginctl enable-linger <user>`.

**3. cgroup v2 and the controllers.** A node without cgroup v2 has no `container`. For rootless podman, the session of `<user>` needs `cpu`, `memory` and `pids`. A limit
that the runtime cannot set means that the node does not report `container`. Check:

```sh
cat /sys/fs/cgroup/user.slice/user-<uid>.slice/user@<uid>.service/cgroup.controllers
```

If one is missing, create `/etc/systemd/system/user@.service.d/delegate.conf` with the two lines below, run
`sudo systemctl daemon-reload`, and restart the machine.

```ini
[Service]
Delegate=cpu cpuset io memory pids
```

**4. Docker: decide on `accept_rootful`.** With a rootful runtime, whoever can use the socket is root on the
machine, and so is a daemon that has been taken over; an escape from a container then takes the whole
machine. `accept_rootful = true` is your written acceptance of that risk. Without it the node does not
report `container`. Prefer rootless podman, above all on a shared node (`docs/p0/08-security-sandbox.md`
6.4).

**5. Before you replace the runtime** (or change what answers at the socket), make sure that the daemon has
no open attempt. It cannot tell that another runtime now answers at the same path.

**6. With `max_workers = 1`, a container without a confirmed end stops the node.** It keeps its slot, so the
node takes no new work until the runtime answers. `wb-daemon status` names the socket. Start or repair the
runtime; the daemon asks again every 60 s.

`wb-daemon status` names the reason when the node does not report `container`.
