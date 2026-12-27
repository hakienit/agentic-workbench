# Operator note: running the Workbench from the compose stack

This note is for the person who runs the stack on a machine (a laptop for a trial, or a server). It
covers milestone M1. Some files it names (`compose.yaml`, `Dockerfile`, `scripts/gen-secrets.sh`,
`.env.example`) are written by other tasks of the same ticket; the commands below follow their
contract and are proven only when the part B checks have run.

## What you need

- A container engine and Docker Compose. Use `docker compose` (the plugin) if it exists. Some
  machines have only the standalone `docker-compose` binary and no `docker compose` subcommand; the
  commands are the same with that binary. Below, `<COMPOSE>` stands for whichever of the two works
  on your machine (`docker compose version` tells you).
- Only rootful engines are tested (Colima, Docker on a Linux host). Rootless Docker and Podman are
  not tested and not claimed. Hosts that enforce SELinux are not tested and not claimed.
- Free disk space (see "Disk" below).

## Start

1. `scripts/gen-secrets.sh` creates `./secrets/` with three password files, the master key
   `wb_master_key` and the database URL file `wb_database_url`. It never prints a value, and it keeps
   every file that already exists (an older installation gets only the new files).
2. `cp .env.example .env`, then edit `WB_PUBLIC_URL` and `WB_HOST_PORT` together. In local mode the
   port in `WB_PUBLIC_URL` must be the port of `WB_HOST_PORT`: the browser and the login check send
   that `Host` and `Origin`. `WB_NODE_GATEWAY_URL` is required (the server does not start without it):
   it is the `https://` address that node daemons dial, a host and an optional port, no path. Locally
   keep its port equal to `WB_HOST_NODE_PORT`.
3. `<COMPOSE> up -d --build`. The stack is `postgres`, `wb-migrate` (runs once, then exits) and
   `wb-server`. `wb-server` is published on two ports, both on `127.0.0.1` only: the web and API port
   `<WB_HOST_PORT>` (8080) and the node channel port `<WB_HOST_NODE_PORT>` (8443, gRPC with TLS).
   Postgres publishes no port at all. The image also carries the web build (in `/srv/web`, set by `compose.yaml`), so
   `wb-server` serves the pages on the same port as the API. This is the first start. For a new
   version of an existing installation use "Upgrade" below, not this command alone.
4. Create the first administrator (next section), then open `http://127.0.0.1:<WB_HOST_PORT>/` in a
   browser and sign in with that email and password.

Hosted mode: set `WB_PUBLIC_URL=https://...` and put an edge proxy in front of `127.0.0.1:<port>`.
You run that proxy yourself; it is not part of the compose file. Between `wb-server` and Postgres
the traffic is clear text inside the compose network at M1 (a decision of ticket WB-003);
`sslmode=require` is refused.

The node port carries TLS that `wb-server` makes itself (a certificate for each node, checked on every
call). An edge in front of it must forward plain TCP and never terminate that TLS.

Connections per address: `WB_NODE_CONNECTIONS_PER_ADDRESS` (1 to 256, default 32, in `.env`; `.env.example`
has it as a comment) limits the open node connections from one client address (a /64 block for IPv6).
- Plan two places for each daemon: after a cut, the old connection can keep its place until the server
  notices, while the daemon already opens a new one. Raise the value when more than about 15 daemons reach
  the server from one address: behind one NAT, behind an L4 edge, or through the port publishing of the
  container engine (all daemons then look like one address). The sign is a growing
  `wb_node_connections_refused_total` and the log line `node_connection_refused` with `limit="address"`,
  while daemons keep reconnecting.
- The cost: behind a shared address, one client without a certificate can fill all places of that address
  and keep every daemon there out. The value 256 removes this protection (the limit of all connections is 256
  and has no setting).
- The limit of 10 `Enroll` calls per minute is shared by all machines behind one address and has no setting.
  Running daemons are not affected by it.
- No hosted use before part C of WB-008 is accepted: until then two copies of one node identity are not
  detected.

Browser and plain HTTP: over `https://` the session cookie is always `Secure`. On
`http://127.0.0.1` or `http://localhost` it is sent without `Secure`, because Safari on macOS 26 and
older and WebKitGTK browsers (such as GNOME Web) drop a `Secure` cookie there. So these browsers can
now sign in locally. Behind any proxy, set `WB_PUBLIC_URL` to the `https://` address and never rewrite
`Host` or `Origin`: rewriting them to the loopback form would hand remote users a cookie without
`Secure`. With an `http://` address, never publish the port beyond `127.0.0.1`.

Changing from `https://` to `http://` on the same host: sign out first. Safari on macOS 26 and WebKitGTK
browsers otherwise keep the old cookie, and sign-in returns to the login page. Delete the site's
cookies to fix it; quitting the browser may not be enough. The old session stays valid on the server
until it expires. Do not rewrite `Host` or `Origin` to work around this.

## Create the first administrator

```
<COMPOSE> exec -T wb-server wb-entrypoint admin create --email <email> --display-name <name> < <password file>
```

The password file holds the password as one line. On a terminal, leave out `-T` and the redirect:
the command then asks for the password twice. Name `wb-entrypoint` in this command. A plain
`docker exec` skips the entrypoint, which removes the migration URL variable that `serve` and `admin` refuse.

## Secrets: what protects them and what does not

The passwords live in `./secrets/`: `wb_pg_superuser_password`, `wb_owner_password`,
`wb_app_password`. The fourth secret is the master key `wb_master_key`: 32 random bytes written as 64
lower-case hex characters. Only `wb-server` mounts it (`WB_MASTER_KEY_FILE=/run/secrets/wb_master_key`);
it seals the private key of the internal certificate authority in the database (ADR-0026).
The fifth secret is `wb_database_url`: the database URL of `wb-server`, `postgres://wb_app:<content of
wb_app_password>@postgres:5432/wb`, with no final newline. `wb-server` reads it through
`WB_DATABASE_URL_FILE=/run/secrets/wb_database_url`, so the URL is in no environment variable. The directory is mode 700 and owned by you; the files are mode 644 so that the
non-root users inside the containers (uid 10001 for `wb-server`, uid 999 for Postgres) can read the
mounted files. The directory is git-ignored and excluded from the image build context.

Read this part as it is written:

- On the host, the only protection of the secret files is the mode of the `secrets/` directory
  (700), not the mode of each file. The files themselves are mode 644. A copy made anywhere outside
  `secrets/` is readable by every other user of the machine. Never copy the files out of `secrets/`.
  Never loosen the mode of `secrets/`; `scripts/gen-secrets.sh` refuses to run if it is not 700.
- Inside a container, every process can read the secrets mounted into that container. Each container
  mounts only what it needs: `wb-server` the database URL file and the master key, `wb-migrate` the owner
  password, `postgres` the three passwords (it creates the two roles and runs as the database). No
  container but `wb-server` sees the master key.
- The database URL (with the app password in it) is a file. It is not in the environment of the
  `wb-server` process, not in `docker inspect` and not in any compose file. A process of the same uid
  inside that container can still read the file. `wb-server` mounts the URL file, not
  `wb_app_password`; only `postgres` mounts `wb_app_password`.
- An installation made before this change: run `scripts/gen-secrets.sh` once, before the next
  `<COMPOSE> up`. It makes `wb_database_url` from your existing `wb_app_password` and changes nothing
  else. If `wb_database_url` already exists and does not match `wb_app_password`, the script stops,
  names both files, and creates nothing. Without the file, `wb-server` does not start.
- To change the password of the `wb_app` role, change the database role and both files
  (`wb_app_password` and `wb_database_url`) together. The script does not do it. `wb-server` refuses to
  start when its role is a superuser, owns the database or `audit_record`, or may change `audit_record`.
- The script keeps any file that already exists. Never delete a secret file and regenerate it on a
  volume that was already initialised: the new password would not match the role stored in the
  volume. How to rotate a password is not defined at M1.
- The master key. Back it up apart from the database dump, in another place with its own access: the dump
  and the key together let anyone issue node certificates. A dump alone does not give the CA key. A restore
  needs both. A lost key cannot be recovered: every node must then enrol again (ADR-0026). Never regenerate
  it on a database that already has a CA: `wb-server` refuses to start with a key that does not open the
  stored CA, and it never replaces that CA. Hosted: supply the same file yourself with mode 0400 or 0600,
  owned by the user of the server. `wb-server` refuses a file that is writable by group or others. A file
  readable by others gets one `warn` line at start; under compose, which mounts mode 644 from the 700
  directory, that warning is expected. Rotation of the key is not built.

## Postgres access rule

On an empty data volume, `deploy/postgres-init/10-wb-roles.sh` rewrites `pg_hba.conf` to three
rules: local socket connections inside the Postgres container are trusted (that is how you run
`<COMPOSE> exec postgres psql -U postgres`), TCP connections of `wb_app` and `wb_owner` to the
database `wb` need a password (`scram-sha-256`), and every other TCP connection is rejected. The
image default would also trust `127.0.0.1` inside the container and accept every user and database
with a password. Init scripts run only on an empty volume: a data volume created before this rule
keeps its old `pg_hba.conf`. To apply the rule to such a volume, either recreate the volume (this
deletes the data; take a dump first) or replace the file by hand with the same three lines and run
`<COMPOSE> exec postgres psql -U postgres -c 'select pg_reload_conf()'`.

A volume created before this fix keeps the old `pg_hba.conf`: recreate it (`docker-compose down -v` for
the `wb` project only; this is an operator action and destroys the data) or rewrite `pg_hba.conf` by
hand as above.

## Pin bumps (manual at M1)

Every base image and every action is pinned by digest or SHA, so nothing updates by itself and
security patches arrive only when you bump. The bump is manual:

1. Image digests. Dockerfile `FROM` lines (the build stage `rust` image and the runtime `debian`
   image) and the `postgres` `image:` line of `compose.yaml`. Look up the digest of the new tag with
   `docker buildx imagetools inspect <image>:<tag>` and copy the `Digest:` line (the multi-platform
   index digest) after `@sha256:`. Write the tag and the digest together. The `debian` image is on two
   `FROM` lines (the `web` stage and the runtime stage) with one string; change both (7B-01 fails when
   they differ). The same `debian` digest is in a second place, `deploy/worker-image/Containerfile` (the `product` stage, the image of the worker, WB-010 part D 1.7); change it in the same commit.
2. The `rust` image appears twice with one digest: the Dockerfile build stage and the `container:`
   image of the `linux` job in `.github/workflows/ci.yml`. Change both in the same commit.
3. `actions/checkout` in `ci.yml`: `git ls-remote https://github.com/actions/checkout refs/tags/<tag>`
   prints the commit SHA; for an annotated tag also try `refs/tags/<tag>^{}` and use the commit
   it names. Keep the version in the trailing comment.
4. Lint tools and cargo-deny: the versions `actionlint_version`, `shellcheck_version` and
   `deny_version` at the top of `scripts/check-extra.sh` and the two download URLs and SHA-256 values
   in the `workflow-lint` job (and the `cargo install --locked cargo-deny@...` line of the `deny`
   job) change together. Compute the SHA-256 yourself with `curl -fsSL <url> | shasum -a 256`.
5. The Node version of the web build. `.nvmrc`, the web stage of the `Dockerfile` and
   `scripts/ci-linux-setup.sh` change together, in one commit: the new version in `.nvmrc`, and in both
   other files the `node_sha256` line of the new version and of each CPU (`x64` and `arm64`), taken from
   `https://nodejs.org/dist/v<version>/SHASUMS256.txt`. Check the value yourself: download
   `node-v<version>-linux-<x64|arm64>.tar.xz` and run `shasum -a 256` on it. The static check
   (`scripts/pipeline-check.sh static`, line 7B-02) fails when the three differ.
6. Run the checks again (`scripts/check.sh`, `scripts/check-extra.sh`, and the part A and B check
   scripts) before you rely on the new pins.

## Disk

- The image build also downloads Node and the npm packages of the web build (the `web` stage of the
  `Dockerfile`): about 1 GB more build cache in the engine (an estimate), and network access to
  `deb.debian.org`, `nodejs.org` and the npm registry besides the image registry and crates.io.
- Builds are large. Without a limit, a debug build of the workspace needs roughly 20 GB (an estimate; the first measured run replaces it). The check
  scripts count free space before each build and stop when it is too low; do not remove that gate.
- Lean build environment (smaller target directories; it changes no test result):
  `export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0`. The CI workflow sets the same two
  variables, so local and hosted runs match.
- With Colima, the VM disk is a file under `~/.colima` that grows and does not shrink when images
  are deleted. Free space on the host and free space inside the VM are both limits. Delete images
  and containers by exact name; do not use `docker system prune` or other `prune` commands on an
  engine that holds anything else of yours.
- One cargo build at a time on the machine, and one target directory with content at a time.

## Files that git ignores: what a node still copies

When an agent works on a folder of this machine, the node copies the folder into a workspace for the agent. It leaves out
the files that git ignores, such as a `.env` or `node_modules`, as far as it can tell. The agent can read everything that is
copied. So this is a help and no guarantee; `wb-daemon grant` points here for the gaps. A file that no ignore rule matches is
copied, tracked or not, and so is the `.git` folder with its history and stashes. Keep a secret out of a folder that an
agent works on. With the profile `process` you can also close the place with the policy (`filesystem.deny`); the profile
`container` refuses such an entry for now.

**The node copies more than git would, in these cases.** The node writes a line to its log for most of them, at most 20 lines
for each copy. Read the log after the first run on a new folder.

- **A worktree or a submodule** (its `.git` is a file), or a `.git` that is a link inside the folder (there it can be the same). Its own
  list (`info/exclude`) is not read. What to do: write the rules into a `.gitignore` in the folder, or work on a normal checkout.
- **Settings in `.git/config` that the node does not follow:** `include`, `core.excludesFile`, `core.ignorecase`,
  `core.sparseCheckout` and a worktree configuration. The node looks for these words and logs the one it found. In a
  `.git/config` above 256 KiB, or one that is no file, it cannot look, and the log says so. What to do: put the rules into a
  `.gitignore` in the repository or into `/etc/gitconfig`, and do not rely on those settings for a folder that an agent gets.
- **A sparse checkout, or a `.gitignore` that is in the index but not on the disk.** The node does not see it. A sparse
  checkout gives the log line of the point above; a skip-worktree flag that somebody set by hand gives none. What to do:
  let every `.gitignore` of the repository be on the disk, and do not set that flag by hand on a folder that an agent gets.
- **A relative `XDG_CONFIG_HOME`** in the environment of the daemon. The node treats it as not set, and git may read a file
  there. There is no log line. What to do: set it to an absolute path or leave it unset.

**The service user.** A daemon that runs as a service user (`wb-daemon.system.service`, the user `wb-daemon`) reads the
ignore file of that user, not the one of the person who owns the folder. Rules that you keep in your own global ignore file
(`core.excludesFile` or `~/.config/git/ignore`) do not reach it. What to do: put such rules into the repository (`.gitignore`) or into
`/etc/gitconfig`.

**Folders that cannot be a source.** The node refuses to start the execution, and the log says which case it is, when the
folder:

- has a `.git` that is a link, at the folder itself or above it;
- is a bare repository, lies in one, or is a `.git` folder or lies in one;
- is ignored by git itself, or lies in a folder that git ignores;
- is on another disk than the repository above it (a mount between them);
- has an ignore rule with two or more stars directly after another character and directly before a slash (`a**/b`), or
  at the end of a rule that has a slash elsewhere (`x/a**`). Git before 2.52 and later git read such a rule differently,
  so the node does not guess. What to do: write `a*/**/b` for "at any depth", `a*/b` for "directly below", `x/a*` for
  the names themselves. This also holds for your own global ignore file, where such a line stops every execution on the
  node. A rule whose only slash is at its end, such as `cmake-build-**/`, is fine.

What to do: choose a plain checkout as the source (a folder with a normal `.git` folder, on the same disk as the folders
above it up to the repository).

**A bare repository inside the folder** (a folder with `HEAD`, `objects` and `refs`, whatever its name) is copied like a `.git` folder: with its history, without its settings, remotes, logs and hooks. If it is committed as test data, it looks changed in the copy. A worktree inside it is not copied, and one that points into it by a relative path does not work there. What to do: use a plain checkout for such work.

## Upgrade

Run these in order. Migrations only go forward, and an upgrade that applies one (migration 0002 of
WB-009 is the first since the baseline) cannot be undone by starting the old image.

1. Take a backup first (see "Backup"): the Postgres dump, and the secret files, the master key kept apart
   from the dump. This backup is the only way back.
2. Stop the server: `<COMPOSE> stop wb-server`.
3. `<COMPOSE> up -d --build`. `wb-migrate` runs once with the owner role and applies the new
   migrations; `wb-server` starts only after it has exited 0 (`depends_on` in `compose.yaml`).
4. Check `<COMPOSE> ps` and `GET /readyz`.

Why step 2: `compose.yaml` only orders the start (`wb-server` waits for `wb-migrate`); nothing in it stops
the old `wb-server` before `wb-migrate` runs. With `up -d --build` alone, the old server keeps serving
while the migration changes the tables it uses, and migrations that change triggers wait for its open
transactions. This follows from the file; the order of containers was not observed on a running stack.

After a migration, an older `wb-server` refuses to start: it reports "database schema is ahead: ... use a
newer wb-server". There is no down-migration. To go back, restore the backup into an empty `wb-pg-data`
volume and start the old image; changes made after the backup are lost.

A timeout above 3600 seconds in a definition is now refused at submit with `validation.policy_ceiling` and never
dispatched. Existing definitions with longer timeouts must be updated before the next dispatch. The corresponding
`memoryMb` maximum is 4096 MB.

After this upgrade (workspace version 0.1.1), build the worker image again (`deploy/worker-image/build.sh`) on every `container` node, or the node reports `version_differs` and the profile `container` is not offered. A rebuild alone is not enough: `daemon.toml` pins the worker image by id and the daemon reads it once at start. Copy the `image = "sha256:..."` line that the build prints into `daemon.toml` (under `[adapters.claude-code]`, as `deploy/worker-image/README.md` says) and restart the daemon; until then the node stays at `version_differs` and refuses the profile.

### Upgrade that adds the kind and owner of a node (migration 0003)

After this upgrade every node that was enrolled before refuses all work until it is enrolled again, personal
and shared. This is meant: the node does not know its kind and owner yet, and it does not guess. The log of
the node says so. The migration 0003 is applied, so the old server image does not start again (see above).

Order, and do not change it: upgrade the server first, then the daemon, then enroll. A server of the old
version does not send the kind of the node, so an enrollment there changes nothing.

For each node:

1. Create a re-enrollment token for that same node. An ordinary token makes a new node.
2. On the node, run `wb-daemon enroll --force` with that token. This keeps the node id, the spool and the
   grants.
3. For a shared node, an installation administrator then activates it again.

Also note:

- An older daemon cannot read the new `node.toml`. To go back to an older daemon, enroll the node again.
- Every new enrollment clears the acceptance of a rootful runtime for that node. Accept it again if you
  want it.
- At a clean stop the daemon deletes the folders `home/`, `tmp/` and `out/` of an attempt. It copies the
  evidence first.

## Break-glass: remove a leaked secret from stored data

Use this only when a secret reached the event log or the audit log (both are append-only, and normal
code cannot change them). The command belongs to the operator of the host, uses the owner role, and has
no web screen and no HTTP route.

1. **Rotate first.** Change the leaked secret where it came from (a token, a password, an API key), before
   anything else. Removing it from the database does not remove it from backups, from copies of the dump,
   from logs outside the database, or from whoever already read it. The command says the same when it ends.
2. Find the places that hold the value. The value is read from a prompt without echo on a terminal, or
   from stdin. It is never an argument and never an environment variable. Never type `echo <value> |`: it
   stays in the shell history. Without a terminal, use a file of mode 0600 and delete it after use:

   ```
   <COMPOSE> run --rm --no-deps wb-migrate break-glass search
   <COMPOSE> run --rm --no-deps -T wb-migrate break-glass search < value.txt
   ```

   The output lists the places (events by stream and sequence number, audit records by id), and never the value.
3. Replace each place with a tombstone. Give a reason code, a ticket reference and your name. These are
   stored for ever: never put the secret in them. A ticket or a name that holds `AKIA`, `ghp_`,
   `github_pat_` or a word that starts with `sk-`, and a name with a word over 40 characters, is a usage
   error (exit 2).

   ```
   <COMPOSE> run --rm --no-deps wb-migrate break-glass redact --event <stream>,<seq> --reason secret_leaked --ticket <ref> --operator <name> --confirm
   ```

   Use `--audit <record id>` instead of `--event` for an audit record, and `secret_suspected` when you are
   not sure. Exit codes: 0 done, 1 refused, 2 usage. Keep the `chain_seq` and `hash` of the new audit record
   that the command prints, outside the database. A ticket reference or an operator name that looks like a
   key or a token is refused: these two fields are stored for ever.

   If the command ended without a clear answer (the connection broke, or you cannot tell whether it
   committed), run the same `redact` command again. When the target is redacted already, the command exits 1
   and prints the `chain_seq` and `hash` of the `data.break_glass` record that holds the redaction. Keep both
   outside the database, as after a normal run.
4. Search again with the same value after the last redaction. "Nothing found" is not proof that the secret
   is gone: the search misses other encodings of the value, texts that were cut, and rows written while it
   ran. Rotation (step 1) is what makes the leaked value harmless; the search only shows what is left.

The command runs in a one-off `wb-migrate` container that `run --rm` removes. That container is the only one
besides Postgres that mounts the owner secret, and `wb-entrypoint` builds the owner URL there from the file.
`wb-server` (`serve`) never gets the owner secret and cannot run this command. Outside compose, never type
the owner URL on a command line: it stays in the shell history and in the process list.

## Running the sandbox scripts on a machine that is not hosted

`scripts/sandbox-check.sh` and `scripts/container-check.sh` use `sudo` and change the machine. They run in the hosted
CI jobs. On an ordinary Linux machine they refuse, unless you set one variable to one exact value, as a user that is
not root:

```
WB_SANDBOX_CHECK_MACHINE=this-machine-may-be-changed scripts/sandbox-check.sh
```

Any other value counts as not set, and so does a system that is not Linux. `scripts/service-check.sh` has no such
option. A script that the option admitted refuses again, before the build and before the first change, if `sudo -n true`
fails, if the unit `wb-daemon` is not stopped and disabled (system manager, user manager and `systemctl --global
is-enabled` are all asked; a daemon that keeps failing is `activating` between two restarts, so only `inactive` or
`failed` together with `disabled` or `masked` passes), or if a process named `wb-daemon` runs. The script does
not stop or disable the unit: you do. Units of other accounts are not seen by this check. Then it prints the list below.

What `sandbox-check.sh` changes and leaves behind:

- It replaces `wb-daemon` and `wb-worker` in `/usr/local/bin`, writes `/etc/apparmor.d/wb-daemon` and loads it, and
  can tighten the owner and mode of the folders above them. A failed run, an interrupted run (INT, TERM, HUP) and the
  run of one named test leave **neither program installed**, also when a release build was there before: an EXIT trap
  removes both. Install the release build again afterwards (part G of WB-011 does it before the key is typed). If the
  permission of `sudo` has run out by then, the trap prints the command and the script exits with a code other than 0.
- While its tests run it sets `kernel.yama.ptrace_scope=0`, `net.ipv4.ip_unprivileged_port_start=80` (the DNS test
  `t12e07p_` sets `net.ipv4.ip_unprivileged_port_start=53` instead) and `user.max_user_namespaces=0`, adds the
  addresses `169.254.169.254` and `198.51.100.53/32` (`t12e07p_`) on `lo`, makes mounts, unloads the AppArmor profile
  of the daemon (one test), and adds lines of the form `<address> h<32 hex digits>.test`,
  `<address> a.z<32 hex digits>.test` and `<address> b.z<32 hex digits>.test` to `/etc/hosts`.

What `container-check.sh` changes and leaves behind:

- It turns on lingering for your user and writes `/etc/systemd/system/user@.service.d/delegate.conf`, then **restarts
  the session manager of your user**, which ends your running user services and can end a desktop session and the
  terminal that runs the script. Run it from SSH or a text console.
- It writes `/etc/systemd/system/docker.service.d/wb-marker.conf` and **restarts Docker**, which can stop running
  containers. It **leaves Docker with a proxy setting that points nowhere**, so image pulls fail until you run
  `sudo rm /etc/systemd/system/docker.service.d/wb-marker.conf && sudo systemctl daemon-reload && sudo systemctl restart docker`.
  To undo the rest: `sudo rm /etc/systemd/system/user@.service.d/delegate.conf`, `sudo systemctl daemon-reload` and, if
  lingering was off before, `sudo loginctl disable-linger <user>`.
- It leaves images in the stores of podman and Docker, and adds the same lines to `/etc/hosts` while its tests run.
  The DNS test `t12e07k_` also adds the address `198.51.100.53/32` on `lo` and sets
  `net.ipv4.ip_unprivileged_port_start` to `53`.

**Only the test process puts the settings back.** If it is killed (`kill -9`), the machine loses power, or a test
hits its limit of 900 s, they stay and the machine is weaker than before. A test whose undo fails (for example the
permission of `sudo` ran out) prints `NOT RESTORED` with the command. Then:

1. Restart the machine. This puts back the sysctl settings, the address on `lo`, the mounts and the AppArmor profile.
2. A restart does not clean `/etc/hosts`. Look into it and delete the lines that the tests added (the names have the
   form `h<32 hex digits>.test`, `a.z<32 hex digits>.test` and `b.z<32 hex digits>.test`):
   `sudo sed -i -e '/ h[0-9a-f]\{32\}\.test$/d' -e '/ [ab]\.z[0-9a-f]\{32\}\.test$/d' /etc/hosts`.
3. After a `kill -9`, or when the trap could not remove them, delete both programs:
   `sudo rm -f /usr/local/bin/wb-daemon /usr/local/bin/wb-worker`. A `kill -9` runs no trap.
4. After a run of `container-check.sh` that was killed, a restart is enough for the address and the setting. Without a
   restart: `sudo ip addr del 198.51.100.53/32 dev lo` and
   `sudo sysctl -w net.ipv4.ip_unprivileged_port_start=<the old value>` (usually `1024`; `80` after `sandbox-check.sh`).
5. Install the release build again after a failed run or the run of one named test (part G of WB-011 does it).

## Disable a node: what stays on the machine

Disabling happens in the control plane, not on the machine. After you disabled the node there, clean up the machine:

1. Stop the service on the machine where the node runs, and disable the unit so that it does not start again at
   boot:
   - For a system unit: `sudo systemctl stop wb-daemon` and `sudo systemctl disable wb-daemon`
   - For a user unit: `systemctl --user stop wb-daemon` and `systemctl --user disable wb-daemon`
2. Check that no `wb-worker` or agent process is left running. The node halts all child processes during
   a stop; verify with `ps` that none remain. If a process is stuck, signal it with `kill -9`.
3. Delete the `work/` data directory of the node: `rm -rf <data-dir>/work/`. The identity and the key of the
   node are in `identity/`, not in `work/`; `work/` holds only execution attempts, workspace copies and
   intermediate files from the work that was done. A daemon that runs again sweeps leftovers of `work/` itself;
   deleting it now leaves nothing of the old attempts on the machine.

## A stolen or copied node identity

After M4, a machine that holds a copy of the private key and the certificate of a node can open a session as
that node, and fetch the provider key of the installation (the one key that every project of the
installation uses). Until M4 it can only disturb the node. The copy keeps working until the control plane
disables the node: stopping the daemon on the real machine does not stop it.

### Traces

These are records of the control plane. None of them proves a copy, and the copy may leave none, so act on
the first one that you cannot explain.

- `node.quarantine_flood`: the node reached its limit of 1,000 placeholder events in an hour. A copy of the key
  can fill that limit and keep the real daemon out until its certificate ends.
- `event.integrity`: an event of the node did not fit what the control plane had stored, for example a known
  event id under another number or with other content. A copy that takes sequence numbers first can cause it.
- `secret.denied`: the real daemon asked for a secret and was refused, for example because that secret was
  already fetched once for the same run. Another holder of the identity may have fetched the provider key.
- `node.cert_renewed` that nobody asked for: a new certificate was issued to this node. A re-enrollment writes
  `node.reenrolled`, not this record. Compare the record with the log of the node: the daemon logs "the certificate
  was renewed" when it renews its own certificate, so a record without that line on the node is a renewal that
  nobody asked for.

### What to do

1. Disable the node in the control plane first. Stopping the service on the machine does not stop the copy.
2. Rotate the provider key of the installation right after the disable, at its source, and give the new value
   to the installation. Do not wait for the new enrollment. Do it also when you cannot tell when the copy was made
   or when it last fetched the key: a holder of the identity can read the provider key and forge results and
   evidence until it is rotated.
3. Enroll the node again: create a re-enrollment token for that node and run `wb-daemon enroll --force` on
   the machine. An ordinary token would make a new node. `--force` replaces the identity of the node on that
   machine and keeps the node id, the spool and the grants (see the upgrade note on migration 0003).
4. Enable the node only after the new enrollment: re-enrolling keeps a disabled node disabled. A shared node
   must then be activated again by an installation administrator.

The first dispatch to any node starts only after the security review of these controls and the
fixes of the foundation. Never send real credentials to a node until this gate is passed and you are ready
for hosted use.

## Backup

Backup is a set of three things taken at the same moment: a Postgres dump, the artifacts volume and
the master key (`docs/p0/01-system-context-deployment.md` section 8). At M1 there is no artifacts
volume. The master key (`secrets/wb_master_key`) exists since WB-008; copy it apart from the dump (see
"Secrets"). A dump of the database, taken while the stack runs:
`<COMPOSE> exec -T postgres pg_dump -U postgres -d wb --format=custom > wb.dump` (run it with `umask 077`; the
file holds all data). No restore procedure is given, and the dump command was not run on a stack at M1.

## Data licence of the password list

The common-password list inside `wb-server` comes from a third-party collection. Its source, licence
and the decision that accepts it for M1 are in `deploy/data-licences.md`.
