# WB-004: task split

Spec: `docs/specs/WB-004.md`, approved by the PM on 2026-12-16 with every recommended default (PM-6 (b), PM-7 (a), PM-8 (a), PM-9 (a), PM-10 (a), T4-1 to T4-13; record in the spec, "Approval record"). Written by solution-architect, 2026-12-16. Where this file differs from the spec, this file wins; each difference is listed in section 6. Decisions with lasting consequences: ADR-0021 (image and secret flow) and ADR-0022 (CI shape and dependency policy).

The architect had no shell when this file was written. Every size, version, digest and tool behaviour below is either a slot for the tech-researcher (`<PIN:...>`, section 2.1) or a statement marked "unverified" that the first task measures.

Subagents cannot start other subagents, so the EM runs the waves in order. Within a wave every task touches files no other task touches. A task that finds it needs a file owned by another task, or anything outside the files listed for it, stops and reports to the EM. It does not edit the file.

Standing rules for every task: Conventional Commits, no AI attribution, LF endings; nothing is committed, pushed or stashed except by the EM after the PM accepts (`CLAUDE.md`). No task creates a remote, adds a remote or pushes. No task binds, publishes or connects to host port 5432 (the developer's own Postgres); the compose-internal `postgres:5432` is not a host port. No task edits `crates/`, `proto/`, `Cargo.toml` or `Cargo.lock` (T4-2 (a) and T4-12 (a) need no backend change; T4-4 (a) adds no harness mode). The Docker and Colima rules of section 2.17 bind every task that runs `docker`, `docker-compose` or `colima`.

Parts A and B are accepted separately and in that order. Part C is a deferred acceptance step (PM-6 (b)): it starts only after the PM creates a remote repository and says so.

## 1. Waves

| Wave | Part | Tasks | Runs cargo? | Starts when |
|---|---|---|---|---|
| W0 | A | R-01 tech-researcher (pins, section 2.1); D-00 devops-engineer (disk baseline, `cargo clean`, tool installs of PM-9 (a), then the three early probes of section 2.2); then, after R-01, D-09 devops-engineer (engine preflight and the secret-mode probe, R-1) | D-00 only, serially; D-09 builds nothing | now; D-09 when R-01 has given the image pins |
| W1 | A | D-01 dependency policy and data notice; D-02 image, entrypoint, Postgres init; D-03 compose, secrets, env files; D-04 workflow, Linux setup, second check script; D-05 part A check script; D-06 part B check script; D-07 operator note; D-08 shellcheck fixes of existing scripts | no (authoring only; `docker-compose config` and `shellcheck` may run, they build nothing) | R-01 done (pins needed), D-00 tool installs done, and D-09's result known (it decides the secret form D-02 and D-03 write; if unreadable, the EM and architect choose the ADR-0021 fallback first). D-00's cargo probes may still be running |
| W2 | A | Q-01 qa-engineer runs part A in the order of section 1.2, one cargo command at a time; fix tasks to the owners of W1 (same files); A-1 architect writes the 4A-18 evaluation record; EM runs `scripts/check.sh` once (regression check of D-08); reviews; PM answers the licence exceptions (4A-01); PM accepts part A | yes, one command at a time | W1 merged |
| W3 | B | Q-02 qa-engineer runs `stack-check.sh preflight`, then `stack-check.sh image`, then `stack`, then, alone and last, `linux` (4B-20); fix tasks to the W1 owners; reviews; PM accepts part B | inside the Colima VM only; host `target/` is empty | part A accepted, host `cargo clean` done, preflight disk gate passed |
| W4 | C | Q-03 qa-engineer and the EM run the jobs on the remote (4C-01 to 4C-09) | on runners | the PM creates a remote and approves it (deferred) |

Part A is done when 4A-01 to 4A-32 pass (4A-01 after every licence exception is answered), the reviews are done, and A-1 has written the 4A-18 record. Part B is done when 4B-01 to 4B-24 pass and the reviews are done. Under T4-4 (a) 4B-25 does not exist.

### 1.1 Disk plan (the Mac has about 22 GB free; unverified estimates, D-00 measures)

Rules:
- One cargo build at a time on the whole machine, including WB-005's builds. Never two cargo commands in parallel in different target directories.
- One target directory with content at a time. Between the default `target/`, `target/msrv`, `target/release` and the Linux container, the runner deletes the previous one (`cargo clean`, or `rm -rf target/msrv`) before the next build. Rust 1.88 and 1.99 artefacts would otherwise coexist.
- A scratch tree that builds gets its own target directory and is deleted at the end of its check. The part A checks build in scratch only for 4A-08, which fails at the `rust-version` check before compiling.
- Before part B: `cargo clean` on the host. Part B builds only inside the Colima VM.
- A wave never starts if `df -h ~` shows less free space than its gate below. The runner reports `df -h ~`, `du -sh target` and `du -sh ~/.colima` at the start and end of each wave.

| Step | Expected peak (unverified) | Gate before it |
|---|---|---|
| D-00 `cargo clean` of the current `target/` | frees about 20 GB (WB-003 builds); free space after: about 40 GB | none |
| D-00 tool installs | Rust 1.88.0 minimal about 0.6 GB; `cargo install cargo-deny` peak about 1.5 GB in a temp directory, freed when it ends (or a Homebrew bottle, R-01 Q7); advisory database about 0.1 GB; Homebrew formulae about 0.3 GB | 10 GB free |
| D-00 MSRV probe (`target/msrv`) | 8 to 12 GB, deleted right after | 15 GB free |
| W2 `check-extra.sh msrv` | same, deleted after | 15 GB free |
| W2 `check-extra.sh release` (`target/release`) | 3 to 5 GB, `cargo clean` after | 10 GB free |
| W2 EM `scripts/check.sh` (default `target/` plus `target/wb-acceptance`) | about 20 GB, `cargo clean` after part A is accepted | 25 GB free |
| W0 D-09 probe | pulls the pinned `debian` and `postgres` images, about 0.5 GB in the VM; builds nothing | 10 GB free on the Mac |
| W3 image build in the VM | `rust` base image about 1.5 GB; build cache with a release build 3 to 5 GB | 30 GB free on the Mac and 15 GB free inside the VM |
| W3 4B-20 Linux container (its own `target/` and `target/wb-acceptance` in the container layer) | about 20 GB in the VM | 25 GB free on the Mac and 25 GB free inside the VM, after the `wb-server:check-*` images are removed |

The Colima VM disk is a sparse file under `~/.colima` (40 GiB limit in the profile), which already holds an unknown amount of the PM's own data. It grows with use and, by assumption, does not shrink when images or containers are deleted (R-01 `<PIN:colima>` asks whether `fstrim` inside the VM returns space). So `stack-check.sh preflight` gates on both the Mac (`df -h ~`) and the inside of the VM (`colima ssh -- df -h /var/lib/docker` and `docker system df`). Build cache: with buildx, `docker rmi` of `wb-server:check-*` leaves the cache layers of the build stage in place, and section 2.17 forbids `docker builder prune` without the EM. This plan therefore budgets the build cache (3 to 5 GB) as permanent unless the EM grants that one command (section 9 item 3). Expected high-water mark after part B: about 25 GB above what the VM holds today. Consequence for WB-005 (section 7): after part B the Mac may hold only about 17 GB free, less than one native target directory. The EM must clear that before WB-005's cargo waves (section 9 item 4).

### 1.2 Order of the part A runs in W2 (Q-01)

1. `scripts/check-extra.sh deny` (4A-01, 4A-03, 4A-04; no build). The first licence run of D-00 already gave the EM the exception list (section 2.2).
2. `scripts/pipeline-check.sh static` (every 4A criterion that builds nothing; section 2.14).
3. `scripts/pipeline-check.sh msrv` (4A-07, 4A-08), then `rm -rf target/msrv`.
4. `scripts/pipeline-check.sh release` (4A-09, 4A-10), then `cargo clean`.
5. The EM runs `scripts/pg-test-cluster.sh start`, `scripts/check.sh` (D-08 changed the existing scripts), then `cargo clean`.

## 2. Contracts

Every task depends on these. A change goes through the EM to the architect.

### 2.1 Pins (R-01, W0)

No digest, SHA, version, codename or runner label is written from memory. The researcher answers each question with its source; D-00 and the W1 tasks copy the answers into the files. The slot names are used in the contracts below.

| Slot | Question |
|---|---|
| `<PIN:debian>` | Codename of Debian stable on 2026-12-16 |
| `<PIN:runtime-image>` | `debian:<PIN:debian>-slim` tag and the `@sha256:` digest of its multi-architecture index (amd64 and arm64) |
| `<PIN:rust-image>` | `rust:1.99.0-slim-<PIN:debian>` exists? Tag and index digest. Does it ship `gcc` and `libc6-dev` (the `ring` build needs a C compiler), `rustfmt` and `clippy`? Does it set `CARGO_HOME`, `RUSTUP_HOME` world-writable? |
| `<PIN:postgres-image>` | `postgres:17.<patch>-<PIN:debian>` tag and index digest; uid and gid of the `postgres` user; is `POSTGRES_PASSWORD_FILE` required for `initdb`; default `pg_hba.conf` (local socket `trust`?); do `/docker-entrypoint-initdb.d` scripts run as `postgres` and see `/run/secrets`; is `PGDATA` `/var/lib/postgresql/data` for 17 |
| `<PIN:compose>` | `docker-compose` 5.8.1 (standalone): does `config` need an engine; are `uid`, `gid`, `mode` of a long-syntax service secret honoured for file secrets outside swarm (copied, or bind-mounted with host owner and mode); does `up` build an image used by a second service with `pull_policy: never` before creating it; `--format json` of `config` |
| `<PIN:buildx>` | Docker CLI 29 without the buildx plugin: does `docker build` still work (legacy builder) or fail; Homebrew formula name of `docker-buildx`; the supported way to make the CLI find it (symlink into `~/.docker/cli-plugins/` or `cliPluginsExtraDirs`) |
| `<PIN:colima>` | Colima 0.10.3 with `vmType: vz`: default mounts (is `~` mounted, writable?), mount type, how a host file's uid and mode appear inside a container bind mount; does the VM disk shrink after `fstrim -a` inside the VM |
| `<PIN:cargo-deny>` | Newest version, its MSRV, Homebrew bottle or `cargo install --locked`; the config keys of that version for: licence allow list, per-crate exceptions, ignoring `publish = false` crates, confidence threshold, advisory `ignore` with a reason, yanked, ban list, duplicate versions, unknown registry and git; whether `--locked` is a top-level flag |
| `<PIN:actionlint>`, `<PIN:shellcheck>`, `<PIN:buf>` | Version and Homebrew name of each; `go install` path and version tag of `actionlint` for the hosted job; does `buf breaking --against` accept a plain `FileDescriptorSet` file (`.binpb`); can `buf lint` and `buf breaking` take the config inline (`--config '{...}'`) |
| `<PIN:checkout>` | `actions/checkout`: newest release tag and its 40-hex commit SHA; does it work inside a job `container:` that has no `git` (REST download fallback) |
| `<PIN:runner-linux>`, `<PIN:runner-macos>` | Runner labels with a version (not `-latest`): Linux x86_64, macOS arm64; is `postgresql@17` preinstalled on the macOS image; is `shellcheck` and `go` preinstalled on the Linux image; are job `container:` and service containers Linux-only |
| `<PIN:pg-deb>` | Debian `<PIN:debian>` package that gives Postgres 17 binaries, and their path (expected `/usr/lib/postgresql/17/bin`) |
| `jq` | Is `/usr/bin/jq` part of macOS 15 and later (the part A and B checks need it; R0) |

### 2.2 Tool installs and early probes (D-00, PM-9 (a))

PM-9 (a) allows exactly these, at user level, no `sudo`, nothing else: `cargo-deny`, `actionlint`, `shellcheck`, `buf`, `docker-buildx`, and the Rust 1.88.0 toolchain. The repository pin 1.99.0 does not change. Commands (run from `$HOME`, not from the repository, so `rust-toolchain.toml` does not apply):

```sh
df -h ~ ; du -sh <repo>/target ~/.colima ~/.cargo ~/.rustup 2>/dev/null     # report
cd <repo> && cargo clean && cd ~                                            # frees the WB-003 target dir
export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_UPGRADE=1 HOMEBREW_NO_INSTALLED_DEPENDENTS_CHECK=1 HOMEBREW_NO_INSTALL_CLEANUP=1
brew install actionlint shellcheck buf docker-buildx                        # into /opt/homebrew (user-owned)
mkdir -p ~/.docker/cli-plugins
ln -sfn "$(brew --prefix docker-buildx)/bin/docker-buildx" ~/.docker/cli-plugins/docker-buildx   # unless <PIN:buildx> says otherwise
rustup toolchain install 1.88.0 --profile minimal                           # ~/.rustup/toolchains/1.88.0-*
cargo +1.99.0 install --locked cargo-deny@<PIN:cargo-deny>                  # ~/.cargo/bin; or the bottle if <PIN:cargo-deny> says so
```

The four `HOMEBREW_*` variables stop Homebrew from upgrading `docker`, `colima`, `docker-compose` or `postgresql@17` as a side effect and from cleaning the PM's other kegs (R-01 confirms each variable name for the installed Homebrew). If the local tap lacks a formula, D-00 stops and reports; it does not run `brew update` without the EM. `~/.docker/config.json` is not edited. D-00 reports each tool's `--version` and where it landed.

Early probes (D-00, after the installs, one at a time; results to the EM, nothing committed):
1. MSRV: from the repository, `cargo +1.88.0 build --workspace --all-targets --locked --target-dir target/msrv`; report the exit code and, on failure, the crate and the `rust-version` it names (spec risk row). Then `rm -rf target/msrv`.
2. Licences: write a draft config with the PM-7 (a) allow list into the session scratchpad (not the repository) and run `cargo deny --locked check --config <draft> licenses`; report every crate outside the list with its licence expression. The EM sends that list to the PM at once (PM-7 exception round, 4A-01).
3. `buf`: from `proto/`, `buf lint` and `buf breaking --against ../crates/wb-proto/tests/baseline/workbench.node.v1.binpb`, both with the inline config `{"version":"v2","lint":{"use":["STANDARD"]},"breaking":{"use":["FILE"]}}` (unless `<PIN:buf>` says another form); report exit codes, `buf --version` and finding counts per rule. No file is added to the repository. A-1 writes them into the spec (4A-18).

### 2.3 Files and owners

All new files are LF. Every shell script starts with `#!/usr/bin/env bash` and `set -euo pipefail`, and is executable in git.

| File | Task | Purpose |
|---|---|---|
| `deny.toml` | D-01 | Dependency policy (2.10) |
| `deploy/data-licences.md` | D-01 | Data licence notice (2.16) |
| `Dockerfile` | D-02 | Image (2.5) |
| `.dockerignore` | D-02 | Build context exclusions (2.9) |
| `deploy/wb-entrypoint.sh` | D-02 | Entrypoint (2.6) |
| `deploy/postgres-init/10-wb-roles.sh` | D-02 | Role and database creation (2.7) |
| `compose.yaml` | D-03 | Stack (2.8) |
| `.env.example` | D-03 | Non-secret settings (2.9) |
| `.gitignore` | D-03 | Adds `secrets/` (2.9) |
| `scripts/gen-secrets.sh` | D-03 | Secret generator (2.4) |
| `.github/workflows/ci.yml` | D-04 | Hosted pipeline (2.12) |
| `scripts/ci-linux-setup.sh` | D-04 | Linux setup shared by the `linux` job and 4B-20 (2.13) |
| `scripts/check-extra.sh` | D-04 | The second check script of T4-13 (2.11) |
| `scripts/pipeline-check.sh` | D-05 | Part A criteria (2.14) |
| `scripts/stack-check.sh` | D-06 | Part B criteria (2.15) |
| `deploy/README.md` | D-07 | Operator note (2.16) |
| `scripts/check.sh`, `scripts/pg-test-cluster.sh` | D-08 | Shellcheck fixes only, no behaviour change (4A-17) |

Owner decision: the spec ("The checks of parts A and B are scripts (owner: devops-engineer, under `scripts/`)") and `.claude/README.md` give `scripts/` to the devops-engineer, so the check scripts D-05 and D-06 are devops tasks. The independence the EM's brief asked for comes from the qa-engineer: Q-01 and Q-02 read every criterion against its check before running it, run the checks, and report any check that passes for the wrong reason as a finding for D-05 or D-06. The qa-engineer owns no file in this ticket.

### 2.4 Secrets and the generator (`scripts/gen-secrets.sh`; 4A-27, 4A-28, 4A-31; T4-11)

- No argument; any argument is a usage error (exit 2). Works on `<repo root>/secrets/`, the root found from the script's own path (as `scripts/check.sh` does), so a check runs it inside a scratch copy and gets the scratch copy's secrets.
- `umask 077`; creates `secrets/` with mode 700 if absent; refuses a `secrets` that is a symlink or not a directory (exit 1, message names the path).
- Exactly three files, named as the compose secrets: `secrets/wb_pg_superuser_password` (bootstrap superuser of the `postgres` image; R-01 `<PIN:postgres-image>` confirms it is needed), `secrets/wb_owner_password`, `secrets/wb_app_password`.
- Each value: 48 lower-case hex characters from `od -An -N24 -tx1 /dev/urandom | tr -d ' \n'` (the method of `scripts/pg-test-cluster.sh`), no trailing newline, written with `printf '%s'`, mode 600.
- A file that exists is left byte-identical (4A-28); it is not rewritten, re-moded or re-read. A file that exists and is empty or not regular is an error (exit 1, names the file).
- Never prints a value. Prints one line per file: `gen-secrets: created <path>` or `gen-secrets: kept <path>`.
- No master key or audit key secret (T4-11).
- `.gitignore` gains `secrets/` (4A-31).

### 2.5 Image (`Dockerfile`; T4-1, T4-3; 4A-19, 4A-20; 4B-01 to 4B-04)

Plain syntax, no `# syntax=` line, no `RUN --mount`, no `COPY --chmod` or `--chown` (T4-1: the build must not depend on BuildKit).

```dockerfile
FROM rust:1.99.0-slim-<PIN:debian>@sha256:<64 hex> AS build
ENV RUSTUP_TOOLCHAIN=1.99.0
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p wb-server \
 && install -m 0755 target/release/wb-server /wb-server

FROM debian:<PIN:debian>-slim@sha256:<64 hex>
RUN groupadd --system --gid 10001 wb \
 && useradd --system --uid 10001 --gid 10001 --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin wb
COPY --from=build /wb-server /usr/local/bin/wb-server
COPY deploy/wb-entrypoint.sh /usr/local/bin/wb-entrypoint
RUN chmod 0755 /usr/local/bin/wb-entrypoint
USER 10001:10001
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/wb-entrypoint"]
CMD ["serve"]
```

- `RUSTUP_TOOLCHAIN` makes rustup ignore `rust-toolchain.toml`, so the build does not try to download `rustfmt` and `clippy`.
- The runtime stage holds `wb-server` and the entrypoint only: no `cargo`, no `rustc` (4B-03), no `curl` (T4-12 (a)), no OpenSSL (T4-8). `bash`, `head` and `grep` come with Debian slim and serve the health check.
- No `HEALTHCHECK` in the image: the health check lives in `compose.yaml` (2.8), the one place 4A-21 reads.
- The image name is local only: `wb-server:<tag>`; never pushed (out of scope).

### 2.6 Entrypoint (`deploy/wb-entrypoint.sh`; T4-2 (a); 4A-25, 4B-14, 4B-23, 4B-24)

```
wb-entrypoint serve                   -> WB_DATABASE_URL from wb_app_password,   exec wb-server serve
wb-entrypoint admin <args...>         -> WB_DATABASE_URL from wb_app_password,   exec wb-server admin <args...>
wb-entrypoint migrate                 -> WB_MIGRATION_DATABASE_URL from wb_owner_password, exec wb-server migrate
wb-entrypoint <anything else>         -> exec wb-server <anything else>   (--version, openapi, usage errors)
```

- URLs: `postgres://wb_app:<hex>@postgres:5432/wb` and `postgres://wb_owner:<hex>@postgres:5432/wb`. Host `postgres`, port 5432 (the compose network, never published), database `wb`. No `sslmode` (clear text inside the compose network at M1, WB-003 T-11; `prefer` and none are forced to `disable` by `Db::connect`).
- A secret is read from `/run/secrets/<name>` into a shell variable with `$(< file)` on its own line (`pw=$(read_secret wb_app_password)`), never inside `export` (an `export` masks the failure under `set -e`). The value must match `^[0-9a-f]{32,}$`; otherwise exit 1 with `wb-entrypoint: secret <name> is missing, unreadable or not hex` (the name, never the value).
- Exactly one URL variable is set per command; the other is unset (`unset WB_MIGRATION_DATABASE_URL` for `serve` and `admin`, `unset WB_DATABASE_URL` for `migrate`), because `serve` and `admin create` exit 1 when the migration variable is present (3A-01).
- Every branch ends in `exec`, so PID 1 is `wb-server` and its exit code is the container's. Exit codes: 1 for a secret error; otherwise `wb-server`'s (0, 1, 2 of WB-003 2.4).
- Never prints a URL, never uses `set -x`.
- `docker exec` skips the entrypoint, so the documented admin command names it (2.16): `COMPOSE exec -T wb-server wb-entrypoint admin create --email <email> --display-name <name> < <password file>`.
- Known trade-off (ADR-0021): the URL lives in the environment of PID 1, readable through `/proc/1/environ` by the same uid inside the container, not in `docker inspect` (4B-18) and not in the compose files.

### 2.7 Postgres init (`deploy/postgres-init/10-wb-roles.sh`; 4B-11 to 4B-13)

Mounted read-only at `/docker-entrypoint-initdb.d/`; the `postgres` image runs it once, on an empty data volume, as the `postgres` user over the local socket.

- Reads `/run/secrets/wb_owner_password` and `/run/secrets/wb_app_password` (same hex check as 2.6; exit 1 naming the secret).
- Sends SQL on stdin to `psql -v ON_ERROR_STOP=1 --username "$POSTGRES_USER" --dbname postgres -X -q`, never a password on the command line. First two statements, as `scripts/pg-test-cluster.sh` does: `set log_statement = 'none';` and `set log_min_error_statement = panic;` so a failing `CREATE ROLE ... PASSWORD` is not written to the Postgres log (4B-18).
- Statements: `create role wb_app login password '<hex>';` (no other attribute: migration 0001 refuses `SUPERUSER`, `CREATEROLE`, `CREATEDB`, `BYPASSRLS`), `create role wb_owner login password '<hex>';` (no `CREATEDB`; it does not need one), `create database wb owner wb_owner;`. `wb_app` exists before `wb-migrate` runs (`docs/p0/01` §8).
- Prints `10-wb-roles: roles wb_owner and wb_app and database wb created`, nothing else.

### 2.8 Stack (`compose.yaml`; T4-1, T4-2, T4-11, T4-12; 4A-19, 4A-21, 4A-23 to 4A-26)

Names are the contract; the YAML layout is the engineer's.

- Top level `name: wb` (so the operator's containers are `wb-*`; the checks override it with `-p`, 2.17).
- Services:
  - `postgres`: `image: postgres:17.<patch>-<PIN:debian>@sha256:<64 hex>`; `environment: POSTGRES_PASSWORD_FILE: /run/secrets/wb_pg_superuser_password`; secrets `wb_pg_superuser_password`, `wb_owner_password`, `wb_app_password` (long syntax, `uid`/`gid` of the image's `postgres` user, `mode: 0400`, if `<PIN:compose>` says they are honoured; see R-1); volumes `wb-pg-data:/var/lib/postgresql/data` and `./deploy/postgres-init:/docker-entrypoint-initdb.d:ro`; no `ports`; health check `["CMD", "pg_isready", "-h", "127.0.0.1", "-p", "5432", "-U", "postgres", "-d", "wb"]` (TCP, so it is not healthy during the image's socket-only init phase), interval 5 s, timeout 3 s, retries 20; `restart: unless-stopped`.
  - `wb-migrate`: `image: wb-server:${WB_IMAGE_TAG:-dev}`; `pull_policy: never`; `command: ["migrate"]`; secret `wb_owner_password` only (uid and gid 10001, mode 0400); `depends_on: postgres: condition: service_healthy`; `restart: "no"`; no `environment` entry holding a URL.
  - `wb-server`: `build: { context: . }`; `image: wb-server:${WB_IMAGE_TAG:-dev}`; `command: ["serve"]`; `environment`: `WB_PUBLIC_URL: ${WB_PUBLIC_URL:?set WB_PUBLIC_URL in .env}`, `WB_HTTP_ADDR: 0.0.0.0:8080`, `WB_LOG_FORMAT: json`; secret `wb_app_password` only (uid and gid 10001, mode 0400); `ports: ["127.0.0.1:${WB_HOST_PORT:-8080}:8080"]`; `depends_on: postgres: condition: service_healthy` and `wb-migrate: condition: service_completed_successfully`; health check (4A-21, T4-12 (a)): `["CMD", "bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/8080 && printf 'GET /readyz HTTP/1.1\\r\\nHost: 127.0.0.1:8080\\r\\nConnection: close\\r\\n\\r\\n' >&3 && head -n 1 <&3 | grep -q ' 200 '"]`, interval 5 s, timeout 3 s, retries 5, start period 10 s; `restart: unless-stopped`.
- The probe's `Host: 127.0.0.1:8080` is accepted because the Host rule always accepts `127.0.0.1:<listen port>` next to the public authority (`EdgeRules::new` in `crates/wb-server/src/api/middleware.rs`). So hosted mode (4B-09) needs no special probe.
- Top-level `secrets`: `wb_pg_superuser_password: { file: ./secrets/wb_pg_superuser_password }`, the same form for `wb_owner_password` and `wb_app_password`. No `environment` secret source.
- Top-level `volumes`: `wb-pg-data` only (T4-11: no `wb-artifacts`).
- No URL variable, no password and no `WB_MIGRATION_DATABASE_URL` anywhere in the file (4A-25 under T4-2 (a)). No `8443` port, no master key or audit key secret (T4-11).
- `WB_PUBLIC_URL` and `WB_HOST_PORT` must agree in local mode: the browser and the login check send `Host` and `Origin` of the public URL (4B-08, 4B-15).

### 2.9 `.env.example`, `.dockerignore`, `.gitignore`

`.env.example` (no secret; comments say so):
```
# Copy to .env. Passwords are not set here: run scripts/gen-secrets.sh (files under ./secrets).
# Local mode: WB_PUBLIC_URL must use the same port as WB_HOST_PORT.
WB_PUBLIC_URL=http://127.0.0.1:8080
WB_HOST_PORT=8080
WB_IMAGE_TAG=dev
```

`.dockerignore` patterns (4A-22): `.git`, `target`, `secrets`, `.env`, `.env.*`, `!.env.example`, `**/node_modules`, `**/.DS_Store`, `spikes`, `private`. `.env.example` stays in the context.

`.gitignore`: add `secrets/`. Existing lines stay (`.env`, `.env.*`, `!.env.example` already there).

### 2.10 Dependency policy (`deny.toml`; PM-7 (a), T4-8; 4A-01 to 4A-05)

The policy is the contract; the key names follow the `<PIN:cargo-deny>` version.

- Licences: allow exactly `MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `Unicode-3.0`, `CC0-1.0`. Everything else is refused, including GPL, AGPL, LGPL, SSPL, MPL-2.0 and a missing licence. Per-crate exceptions only, each entry with crate name, licence and a comment holding the reason and the PM's reply string `WB-004 PM-7 exception: <crate> <licence>` and its date. The list starts empty; entries come only from the PM's answers to the D-00 list.
- Workspace members with `publish = false` (all of `crates/*`; they declare no `license`) are ignored as private crates by the cargo-deny setting for that, not listed as exceptions. Consequence for 4A-02: the scratch crate must not be `publish = false`, or the check would pass vacuously.
- Confidence threshold: the tool's default, unless `<PIN:cargo-deny>` advises otherwise.
- Advisories: blocking; yanked crates denied; `ignore` starts empty; every later entry carries the advisory id and a reason in its comment (T4-8).
- Bans: `openssl`, `openssl-sys` and `native-tls` denied; duplicate versions warn; wildcard rule left at the tool's default (workspace path dependencies have no version).
- Sources: unknown registries and unknown git sources denied; the only allowed registry is crates.io; no allowed git source.
- `cargo deny` runs with `--locked` (4A-01, 4A-03, 4A-04), so it never rewrites `Cargo.lock`.

### 2.11 The second check script (`scripts/check-extra.sh`; T4-13, ADR-0022; 4A-01, 4A-03, 4A-04, 4A-07, 4A-09 to 4A-11, 4A-17, 4A-32)

```
scripts/check-extra.sh deny            cargo deny --locked check licenses ; ... advisories ; ... bans sources
scripts/check-extra.sh msrv            cargo +1.88.0 build --workspace --all-targets --locked --target-dir target/msrv
scripts/check-extra.sh release         git status --porcelain before == after; between them:
                                       cargo build --release --locked -p wb-server -p wb-daemon -p wb-worker
scripts/check-extra.sh workflow-lint   actionlint (on .github/workflows/*.yml) ; shellcheck scripts/*.sh deploy/*.sh deploy/postgres-init/*.sh
```

- One subcommand, no other argument; otherwise usage to stderr, exit 2. Exit 0 when every command of the subcommand passes, 1 at the first failure.
- Runs from the repository root (found from the script's path). Prints `==> <command>` before each command, as `scripts/check.sh` does.
- Fail, never skip: a missing tool exits 1 with `check-extra: <tool> not found; install: <command>` (for `msrv`: `rustup toolchain install 1.88.0 --profile minimal`; for `deny`: `cargo install --locked cargo-deny@<PIN:cargo-deny>`).
- `release` compares the full `git status --porcelain` output taken before and after the build; any difference exits 1 and prints the diff (4A-10). "Clean checkout" in 4A-09 and 4A-10 means this precondition, not a fresh clone: the working tree may hold uncommitted WB-004 files, and the build must not change it.
- `scripts/check.sh` is not touched by this script and does not call it (T4-13 (a)). The script sets nothing in the environment for later steps and deletes nothing; cleaning target directories is the runner's job (section 1.1).
- `msrv` and `deny` read the committed `Cargo.lock`; `--locked` makes a needed change an error.

### 2.12 Workflow (`.github/workflows/ci.yml`; T4-5, T4-6, T4-7, ADR-0022; 4A-11 to 4A-16, 4A-32)

One file. Layout rule so the part A check can read it with `awk` (2.14): jobs are keys at two-space indent under `jobs:`; each step's `run:` is either one line or a `|` block.

- `name: ci`. Triggers: `pull_request`, `push` to `main`, `schedule` weekly (`cron: '0 5 * * 1'`). No `pull_request_target`, no `workflow_run`, no `secrets.` anywhere (4A-16).
- `permissions: contents: read` at the top level; no job has a `permissions` key (4A-15).
- `concurrency: { group: ci-${{ github.ref }}, cancel-in-progress: true }`.
- Every `uses:` is `actions/checkout@<40-hex PIN:checkout> # <tag>` with `with: { persist-credentials: false }`. No other action (4A-14, T4-7).
- Every job has `timeout-minutes` (60 for `linux`, `macos`, `compose`; 30 for the others).
- Jobs:

| Job | `runs-on` | Steps after checkout (`run:` lines) |
|---|---|---|
| `linux` | `<PIN:runner-linux>`, with `container: { image: rust:1.99.0-slim-<PIN:debian>@sha256:<same digest as the Dockerfile build stage> }` | `scripts/ci-linux-setup.sh`; then the Linux check command of 2.13 |
| `macos` | `<PIN:runner-macos>` | install `postgresql@17` with Homebrew only if `<PIN:runner-macos>` says it is not preinstalled; then `export WB_PG_BIN="$(brew --prefix postgresql@17)/bin"`, `scripts/pg-test-cluster.sh start`, `eval "$(scripts/pg-test-cluster.sh env)"`, `scripts/check.sh` in one `run:` block |
| `msrv` | `<PIN:runner-linux>` | `rustup toolchain install 1.88.0 --profile minimal`; `scripts/check-extra.sh msrv` |
| `deny` | `<PIN:runner-linux>` | `cargo install --locked cargo-deny@<PIN:cargo-deny>`; `scripts/check-extra.sh deny` |
| `release` | `<PIN:runner-linux>` | `scripts/check-extra.sh release` |
| `compose` | `<PIN:runner-linux>` | `scripts/stack-check.sh image`; `scripts/stack-check.sh stack` (covers 4C-07's 4B-05, 4B-07, 4B-14, 4B-15) |
| `workflow-lint` | `<PIN:runner-linux>` | `go install github.com/rhysd/actionlint/cmd/actionlint@<PIN:actionlint>` and `echo "$HOME/go/bin" >> "$GITHUB_PATH"`; `scripts/check-extra.sh workflow-lint` |

- The `linux` and `macos` jobs run exactly `scripts/check.sh` (4A-13); `msrv`, `deny`, `release` and `workflow-lint` each call `scripts/check-extra.sh` (4A-32). Rust comes from `rustup` through `rust-toolchain.toml` (the runner images carry `rustup`; `<PIN:runner-*>` confirms), not from an action.
- Postgres in CI is the cluster script on both systems (T4-6); no `services:` key.
- No JS job: WB-005 adds Node and browsers to the `linux` and `macos` setup (section 7).

### 2.13 Linux setup (`scripts/ci-linux-setup.sh`; T4-6; 4B-20, 4C-01)

Runs as root inside a container of the pinned rust image, from the repository root. No argument (exit 2 otherwise).

1. Refuses to run unless uid is 0 and `/etc/debian_version` exists (exit 1, message names the reason).
2. `apt-get update` and `apt-get install -y --no-install-recommends <PIN:pg-deb>`; then checks that `/usr/lib/postgresql/17/bin/postgres` exists (or the path `<PIN:pg-deb>` gives).
3. Creates user `wb` (uid 1000 unless taken, home `/home/wb`) if absent, and `chown -R wb:wb` the repository directory.
4. Prints `ci-linux-setup: done`.

The Linux check command, the same string in the `linux` job and in `stack-check.sh linux`:
```
runuser -u wb -- env HOME=/home/wb WB_PG_BIN=/usr/lib/postgresql/17/bin bash -c 'scripts/pg-test-cluster.sh start && eval "$(scripts/pg-test-cluster.sh env)" && scripts/check.sh'
```
Postgres refuses to run as root, so `scripts/check.sh` runs as `wb` (4B-20 "a non-root user"). `CARGO_HOME` and `RUSTUP_HOME` of the rust image must be writable by `wb` (`<PIN:rust-image>`); if not, the setup script makes them so and says so in its output.

### 2.14 Part A checks (`scripts/pipeline-check.sh`)

```
scripts/pipeline-check.sh static    4A-01..06 (deny via check-extra), 4A-11..17, 4A-19..32
scripts/pipeline-check.sh msrv      4A-07 (check-extra msrv), 4A-08
scripts/pipeline-check.sh release   4A-09, 4A-10 (check-extra release)
```

- Output: one line per criterion, `PASS 4A-nn` or `FAIL 4A-nn: <reason>` (per-case criteria print one line per case, `PASS 4A-02 GPL-3.0-only`), then `pipeline-check: <passed>/<total> passed`. Exit 0 if all pass, 1 otherwise, 2 for usage. Every criterion of the group runs even after a failure.
- Fail, never skip: a missing tool or resource (`cargo deny`, `actionlint`, `shellcheck`, `jq`, `docker-compose`, the 1.88.0 toolchain) gives `FAIL 4A-nn: <resource> not found`.
- `COMPOSE` is `docker compose` if `docker compose version` succeeds, else `docker-compose` if found, else fail naming both.
- Scratch: `mktemp -d "${TMPDIR:-/tmp}/wb-scratch.XXXXXX"`, filled with the existing files of `git ls-files -z --cached --others --exclude-standard` (so uncommitted WB-004 files are included and `target/`, `secrets/`, `.env` are not), removed by an `EXIT` trap. The working tree is never edited.
- Per criterion, the method (the criterion text in the spec is the assertion):
  - 4A-01, 4A-03, 4A-04: `scripts/check-extra.sh deny` once; all three pass on exit 0; on failure the `==>` line shows which.
  - 4A-02: in scratch, a new crate `crates/zz-licence-probe` (publishable: no `publish = false`, `license` set to `GPL-3.0-only`, `AGPL-3.0-only`, or absent per case) added as a path dependency of `wb-server`; `cargo deny check licenses` (no `--locked`) exits non-zero and its output names `zz-licence-probe`.
  - 4A-05: in scratch, git case: a local git repository with one crate, added as `{ git = "file://<scratch>/gitdep" }`; registry case: a dependency from an unlisted registry. If the registry case cannot be set up without a network registry, D-05 reports it to the EM before W2; the EM takes it to the PM as a criterion deviation (section 6 item 5).
  - 4A-06: `deploy/data-licences.md` holds the file path, `SecLists`, the commit `c205c36a445bff37f8e58a9ec829105cd4975c58`, `Mark Burnett`, `public domain`, `MIT` and `PM-10`.
  - 4A-08: in scratch, root `Cargo.toml` `rust-version = "1.89"`; `cargo +1.88.0 build --workspace --all-targets --locked --target-dir <scratch>/target` exits non-zero and its output names `1.89`.
  - 4A-11, 4A-17: `scripts/check-extra.sh workflow-lint`.
  - 4A-12: per case, a scratch workflow with an unknown job key, then one with a malformed `${{ }}`; `actionlint <file>` exits non-zero and names the file.
  - 4A-13, 4A-32: `awk` lists the `run:` lines per job of `ci.yml`; `linux` and `macos` each hold `scripts/check.sh`; `msrv`, `deny`, `release`, `workflow-lint` each hold `scripts/check-extra.sh`.
  - 4A-14: every `uses:` value matches `^[^@]+@[0-9a-f]{40}( +#.*)?$`.
  - 4A-15: the file has `permissions:` with `contents: read` at the top level and no `permissions:` under any job.
  - 4A-16: `grep` for `pull_request_target` and for `secrets.` finds nothing (per pattern).
  - 4A-19: every external `FROM` (not a stage name) and every `image:` of a service without `build:` whose name is not the image of a built service matches `:[^@]+@sha256:[0-9a-f]{64}$`.
  - 4A-20: the last `USER` of the last stage is `<digits>[:<digits>]` with the uid not 0.
  - 4A-21: the `wb-server` health check of the rendered config holds `/readyz`, `127.0.0.1/8080` and `Host: 127.0.0.1:8080`.
  - 4A-22: per path, `.git`, `target`, `secrets`, `.env` are excluded and `.env.example` is not; checked by the patterns of `.dockerignore` (D-05 may build a tiny context with `docker build` only in part B; here it reads the patterns).
  - 4A-23 to 4A-26, 4A-29: in scratch, `cp .env.example .env`, `scripts/gen-secrets.sh`, then `COMPOSE config --quiet` (4A-23) and `COMPOSE config --format json | jq` for ports (4A-24: one published port, target 8080, host IP `127.0.0.1`; none on `postgres`), secrets (4A-25: `wb_owner_password` only on `postgres` and `wb-migrate`; no service has an environment key ending in `DATABASE_URL`), `depends_on` (4A-26), and a `grep -F` of each secret value in the full `config` output (4A-29).
  - 4A-27, 4A-28: in scratch, run the generator, check three files, mode 600, 48 hex each (at least 32), pairwise different; record `shasum -a 256`, run again, compare.
  - 4A-30: no CR byte in the files of section 2.3, `docs/specs/WB-004.md`, this file, `docs/adr/0021-*.md`, `docs/adr/0022-*.md`, `docs/p0/00-gaps.md`, `docs/p0/10-implementation-plan-acceptance-tests.md`.
  - 4A-31: `git check-ignore -q` for each of the three secret paths, in the real repository (the files need not exist).
- 4A-18 is not in the script (a discovery record, A-1).

### 2.15 Part B checks (`scripts/stack-check.sh`)

```
scripts/stack-check.sh preflight   engine and disk (no criterion; prints and gates)
scripts/stack-check.sh image       4B-01, 4B-03, 4B-04
scripts/stack-check.sh stack       4B-02, 4B-05..19, 4B-21..24   (4B-02 needs the running stack)
scripts/stack-check.sh linux       4B-20
```

- Output and exit codes as 2.14 (`PASS 4B-nn`, `FAIL 4B-nn: <reason>`, summary, 0, 1, 2). Fail, never skip.
- Every subcommand except `preflight` works in a scratch copy (2.14), so the build context and the secrets are the scratch's, never the working tree's.
- Names (2.17): project `wb-check-<pid>`, image `wb-server:check-<pid>` (through `WB_IMAGE_TAG`), Linux container `wb-check-linux-<pid>`. An `EXIT` trap runs `COMPOSE -p wb-check-<pid> down -v --remove-orphans`, removes the container `wb-check-linux-<pid>` and the image `wb-server:check-<pid>` (by those exact names), and deletes the scratch directory.
- Host port: the first free port in 18080 to 18999 (a port is free if `bash -c 'exec 3<>/dev/tcp/127.0.0.1/<p>'` fails). `.env` in scratch: `WB_HOST_PORT=<port>`, `WB_PUBLIC_URL=http://127.0.0.1:<port>`. 4B-09 uses `WB_PUBLIC_URL=https://wb.example.test` in a second `up` of the same project.
- `preflight`: prints `docker context show`, `colima status` (if `colima` exists), `docker version --format '{{.Server.Version}}'`, `docker system df`, `df -h ~`, `du -sh ~/.colima` and, when the context is `colima`, `colima ssh -- df -h /var/lib/docker`; exits 1 if the engine is unreachable (message names the context), if free space on the home volume is below `WB_DISK_GATE_GB` (default 25), or if free space inside the VM is below `WB_VM_DISK_GATE_GB` (default 15; 25 before `linux`). On a non-Colima engine (the hosted `compose` job) the VM gate reads `df` of the Docker root instead. It never starts or stops Colima.
- `image`: `docker build -t wb-server:check-<pid> <scratch>` (4B-01 then `docker run --rm wb-server:check-<pid> --version`); 4B-03 runs `command -v cargo` and `rustc` through `bash -c` with `--entrypoint bash`; 4B-04 writes canary values into scratch `secrets/` and `.env` before the build, then searches every layer of `docker save` (unpacked into scratch) for the canaries and for the paths `secrets/`, `.env`, `.git/`.
- `stack`: `COMPOSE -p wb-check-<pid> up -d --build`, then polls `docker inspect` health of `postgres` and `wb-server` up to 120 s (4B-05; no reliance on `up --wait`). 4B-02 reads the `Uid:` line of `/proc/1/status` inside the running `wb-server`. Requests from the host use `curl` with `--resolve`-free plain URLs on `127.0.0.1:<port>`. `psql` runs inside the `postgres` container through `exec -T postgres psql -U postgres -d wb` (bootstrap superuser over the socket; 4B-11, 4B-12, 4B-21) and `-U wb_app` (4B-13, expects SQLSTATE 42501 with `-v VERBOSITY=verbose` or `\set VERBOSITY verbose`). 4B-14 runs the documented command of 2.16 with a generated 24-character password on stdin. 4B-15 checks the `Set-Cookie` attributes. 4B-16 stops `postgres` and checks `/healthz` 200 and `/readyz` 503 with `database` in the body. 4B-17 and 4B-22 run `down` (no `-v`) and `up -d`. 4B-18 searches `COMPOSE logs --no-color` of every service and `docker inspect` of every container of the project for every seed (three secrets, the admin password, the session cookie value). 4B-23 tests `/run/secrets/wb_owner_password` inside `wb-server`. 4B-24 lists `docker exec <wb-server> env` and the `docker inspect` `Config.Env`. 4B-19 runs `down -v` and then lists containers, networks and volumes with the label `com.docker.compose.project=wb-check-<pid>`; none may remain. The `EXIT` trap still runs after 4B-19.
- `linux`: streams the scratch copy (`tar -C <scratch> -cf - .`) into `docker run -i --name wb-check-linux-<pid> rust:1.99.0-slim-<PIN:debian>@sha256:<digest> bash -c 'mkdir -p /work && tar -x -C /work && cd /work && scripts/ci-linux-setup.sh && <Linux check command of 2.13>'`, captures the output, and passes 4B-20 when the exit code is 0, the summary shows `3A 33/33`, `3B 27/27`, `3C 8/8` (no fewer) and every CI group line has a passing test. No bind mount: the host `target/` never reaches the container. `CARGO_BUILD_JOBS` may be set to limit memory in the 6 GiB VM (R-7).

### 2.16 Operator note and data notice

`deploy/README.md` (D-07), plain prose for an operator:
- Prerequisites: a container engine and compose (`docker compose` or `docker-compose`).
- Start: `scripts/gen-secrets.sh`, `cp .env.example .env`, edit `WB_PUBLIC_URL` and `WB_HOST_PORT` together, `<COMPOSE> up -d --build`. Hosted: `WB_PUBLIC_URL=https://...` behind an edge proxy the operator runs (not in compose).
- The documented admin command (4B-14): `<COMPOSE> exec -T wb-server wb-entrypoint admin create --email <email> --display-name <name> < <password file>` (password as one line; on a terminal, without `-T` and without the redirect, it prompts twice).
- Secrets live in `./secrets` (mode 600, git-ignored, never regenerate on an initialised volume); how to rotate is out of scope at M1 and is said so.
- Clear text between `wb-server` and Postgres inside the compose network at M1 (WB-003 T-11); `sslmode=require` is refused.
- Backup: the `docs/p0/01` §8 trio is named; at M1 only the Postgres dump applies (no artifacts volume, no master key); no procedure is given or tested.
- Pin bumps (T4-1, manual at M1): how to look up a new digest for each `FROM` and `image:`, a new SHA for `actions/checkout`, and that the `linux` job image and the Dockerfile build stage share one digest.
- The data licence of the password list: a pointer to `deploy/data-licences.md`.

`deploy/data-licences.md` (D-01; 4A-06; PM-10 (a)): the file `crates/wb-server/src/api/auth/common-passwords.txt`; source SecLists, `Passwords/Common-Credentials/xato-net-10-million-passwords-1000000.txt` at commit `c205c36a445bff37f8e58a9ec829105cd4975c58`; data by Mark Burnett (2015); collection licence MIT; data licence "public domain per the author's 2015 statement, quoted second-hand; not verified"; decision PM-10 (a), 2026-12-16: accepted for M1, nothing is published or distributed, re-asked before the first external release. It states that it supersedes the header line of that file that still points at "WB-004 licence item PM-7" (the file is accepted WB-003 code and is not edited).

### 2.17 Docker and Colima rules (every task that runs them)

- Engine: only the Colima VM of the default profile, through the `colima` context. No other engine, no other profile, no change to the profile's CPU, memory or disk.
- Colima state: run `colima status` first and report. If stopped, the task starts it with `colima start` (no flags) under PM-8 (a), and the last engine task of the wave (D-09 in W0, Q-02 in W3) stops it with `colima stop` only if this ticket started it.
- Pulls: the pinned `debian`, `postgres` and `rust` images are pulled by tag and digest (D-09, Q-02). They are not `wb-*`; the EM confirms the pulls before D-09 (section 9 item 3).
- Names: every container, compose project and image this ticket creates is named `wb-*` (`wb-check-<pid>`, `wb-check-linux-<pid>`, `wb-server:check-<pid>`, the operator default `wb` and `wb-server:dev`). Base images pulled by digest (`rust`, `debian`, `postgres`) are the only other images; they are removed only by exact reference and only when the EM says so (section 9 item 3).
- Removal: by exact name or by the compose project label only. Never `docker system prune`, never `docker image prune`, `docker volume prune`, `docker container prune` or `docker builder prune` without the EM (they act on the whole engine, which may hold the PM's own containers). Never `colima delete`.
- No published port other than `127.0.0.1:<18080..18999>` during checks; port 5432 is never published or bound.
- Network: pulls from Docker Hub by tag and digest only.

## 3. Tasks

**R-01 Pins and facts**
- Owner: tech-researcher. Tier: standard. securityReview: false.
- Files: none (report to the EM, then the architect records the answers in section 8).
- Do: answer every slot of 2.1 with its source and date. Flag any answer that changes a contract of section 2 (especially `<PIN:compose>` on secret modes, R-1).
- Covers: inputs for D-00 to D-08.

**D-00 Disk baseline, tool installs, early probes**
- Owner: devops-engineer. Tier: standard. securityReview: false.
- Files: none in the repository. Writes only under `/opt/homebrew`, `~/.cargo`, `~/.rustup`, `~/.docker/cli-plugins/`, the advisory database cache, the session scratchpad and the repository's git-ignored `target/`.
- Do: 2.2 in order: report sizes, `cargo clean`, install the six tools (PM-9 (a): nothing else, no `sudo`), report versions and locations, then the three probes one at a time, deleting `target/msrv` after the first. Report the licence list in the form "crate version: licence expression (pulled by <crate>)".
- Covers: preconditions of 4A-01 to 4A-05, 4A-07, 4A-08, 4A-11, 4A-12, 4A-17, 4A-18; first data for the PM-7 exception round and the MSRV risk row.

**D-01 Dependency policy and data notice**
- Owner: devops-engineer. Tier: standard. securityReview: true (supply chain, licence policy).
- Files: `deny.toml`, `deploy/data-licences.md`.
- Do: 2.10 and the data notice of 2.16. Exceptions only from the PM's answers, each with the reply string and date; none invented.
- Covers: 4A-01 to 4A-06.

**D-02 Image, entrypoint, Postgres init**
- Owner: devops-engineer. Tier: critical. securityReview: true (secrets, non-root image, process start).
- Files: `Dockerfile`, `.dockerignore`, `deploy/wb-entrypoint.sh`, `deploy/postgres-init/10-wb-roles.sh`.
- Do: 2.5, 2.6, 2.7, the `.dockerignore` of 2.9. Pins from R-01. Shellcheck clean.
- Covers: 4A-19 (Dockerfile half), 4A-20, 4A-22; 4B-01 to 4B-04, 4B-11, 4B-13, 4B-14, 4B-18 (no password in Postgres logs), 4B-23, 4B-24.

**D-03 Compose, secrets, env files**
- Owner: devops-engineer. Tier: critical. securityReview: true (secret flow, published ports).
- Files: `compose.yaml`, `.env.example`, `.gitignore`, `scripts/gen-secrets.sh`.
- Do: 2.4, 2.8, 2.9. Prove `docker-compose config --quiet` on a scratch copy with generated secrets (no engine needed; report if it does need one).
- Covers: 4A-19 (compose half), 4A-21, 4A-23 to 4A-29, 4A-31; 4B-05 to 4B-10, 4B-12, 4B-15 to 4B-17, 4B-19, 4B-21, 4B-22.

**D-04 Workflow, Linux setup, second check script**
- Owner: devops-engineer. Tier: standard. securityReview: true (CI, supply chain).
- Files: `.github/workflows/ci.yml`, `scripts/ci-linux-setup.sh`, `scripts/check-extra.sh`.
- Do: 2.11, 2.12, 2.13. `actionlint` and `shellcheck` clean. The Linux check command of 2.13 is written once in `ci.yml`; D-06 copies the same string (the EM compares them at merge).
- Covers: 4A-07, 4A-09 to 4A-11, 4A-13 to 4A-17 (workflow side), 4A-32; 4C-01 to 4C-09 (definitions).

**D-05 Part A check script**
- Owner: devops-engineer. Tier: standard. securityReview: true (CI guard).
- Files: `scripts/pipeline-check.sh`.
- Do: 2.14. Each check proves its negative case where the criterion has one (4A-02, 4A-05, 4A-08, 4A-12). Report before W2 whether the 4A-05 registry case is feasible offline.
- Covers: 4A-01 to 4A-17, 4A-19 to 4A-32 (the script); 4A-18 is A-1.

**D-06 Part B check script**
- Owner: devops-engineer. Tier: critical. securityReview: true (engine actions on the PM's machine, secret seeds).
- Files: `scripts/stack-check.sh`.
- Do: 2.15 and 2.17. Written and shellchecked in W1; first run in W3. Only names `wb-*`; cleanup by exact name or project label.
- Covers: 4B-01 to 4B-24 (the script).

**D-07 Operator note**
- Owner: devops-engineer. Tier: mechanical. securityReview: false.
- Files: `deploy/README.md`.
- Do: 2.16. The admin command is copied byte-for-byte into `stack-check.sh` by D-06 (the EM compares).
- Covers: 4B-14 (documented command).

**D-08 Shellcheck fixes of existing scripts**
- Owner: devops-engineer. Tier: standard. securityReview: true (the accepted check command).
- Files: `scripts/check.sh`, `scripts/pg-test-cluster.sh`.
- Do: only what `shellcheck` reports; each change keeps behaviour (quoting, `read -r`, a `# shellcheck disable=` with a reason where the code is right). No new step, no summary change. List each change in the report. If none is needed, no edit.
- Covers: 4A-17.

**Q-01 Part A run**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: none.
- Do: read each 4A criterion against its check in `pipeline-check.sh` and `check-extra.sh` first and report any check that cannot fail or tests something else; then run section 1.2 in order, one cargo command at a time, with the disk gates of 1.1. Report every line `PASS`/`FAIL`, the summaries, the tool versions and `df -h ~` before and after.
- Covers: 4A-01 to 4A-17, 4A-19 to 4A-32 (proof runs).

**A-1 4A-18 evaluation record**
- Owner: solution-architect. Tier: standard. securityReview: false.
- Files: `docs/specs/WB-004.md` (section "Evaluation records" only).
- Do: write D-00's `buf` numbers and the keep, add or replace recommendation (T4-9 default: keep the descriptor tests).
- Covers: 4A-18.

**D-09 Engine preflight and secret-mode probe (W0)**
- Owner: devops-engineer. Tier: critical. securityReview: true (engine actions, secret readability).
- Files: none in the repository (probe files live in the session scratchpad and are deleted after).
- Do: 2.17. Report `docker context show`, `colima status` (start under PM-8 (a) if stopped), `docker system df`, `colima ssh -- df -h /var/lib/docker`, `df -h ~`, `du -sh ~/.colima`. Then the R-1 probe, with no image build: in a scratch directory with mode 700, a throwaway hex file in a mode-700 `secrets/` subdirectory, mode 600 (and, for fallback (b) of ADR-0021, a second copy with mode 644). For each mode and each of two forms, report `readable` or `unreadable` (never the value):
  - plain bind mount: `docker run --rm --name wb-check-probe --user 10001:10001 -v <file>:/run/secrets/probe:ro <PIN:runtime-image> sh -c 'test -r /run/secrets/probe && echo readable || echo unreadable'`, and the same with the pinned `postgres` image as its own `postgres` user;
  - compose: a one-file scratch project `-p wb-check-probe` with one service per image and the long-syntax secret of 2.8 (`uid`, `gid`, `mode: 0400`), command as above, `up --abort-on-container-exit`, then `down -v`.
  Then remove `wb-check-probe` containers and the project by name. Keep the pulled `debian` and `postgres` images (W3 reuses them). Stop Colima only if this task started it and the EM does not want it kept for W1.
- Result rule: if the compose form with mode 600 reads in both images, D-02 and D-03 write 2.8 as specified. Otherwise W1 does not start D-02 and D-03 until the EM and architect choose an ADR-0021 fallback (a PM approval if it changes 4A-27). A plain Linux host behaves like neither Colima nor Docker Desktop for bind-mount ownership, and self-hosted Linux is the primary target (AD-007), so the probe result on Colima is not proof for Linux: 4C-07 is the first Linux proof.
- Covers: precondition of 4A-27, 4B-05 and the secret contract of 2.8 (R-1).

**Q-02 Part B run**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: none.
- Do: read each 4B criterion against `stack-check.sh` first; check that Colima runs (start it under PM-8 (a) if not); then `preflight`, `image`, `stack`; then remove every `wb-server:check-*` image, report `du -sh ~/.colima`, `df -h ~` and the in-VM `df`, run `preflight` again with `WB_DISK_GATE_GB=25 WB_VM_DISK_GATE_GB=25`; then `linux` alone and last (4B-20). Report every line and summary, and the disk numbers before and after each subcommand. Then `colima stop` if this ticket started it.
- Covers: 4B-01 to 4B-24 (proof runs).

**Q-03 Part C run (deferred)**
- Owner: qa-engineer (the EM triggers the runs on the remote). Tier: standard. securityReview: false.
- Files: none.
- Do: after the PM creates the remote: 4C-01 to 4C-09 on the hosted runs (4C-02: rerun `linux` three times on one commit; 4C-09: a pull request with a formatting error, red `linux` naming `cargo fmt`).
- Covers: 4C-01 to 4C-09.

## 4. Coverage

| Criteria | Built by | Proven by |
|---|---|---|
| 4A-01, 4A-03, 4A-04 | D-01, D-04 | `check-extra.sh deny` in `pipeline-check.sh static`; Q-01 |
| 4A-02, 4A-05 | D-01 | `pipeline-check.sh static`; Q-01 |
| 4A-06 | D-01 | `pipeline-check.sh static`; Q-01 |
| 4A-07, 4A-08 | D-04, D-05 | `pipeline-check.sh msrv`; Q-01 |
| 4A-09, 4A-10 | D-04 | `pipeline-check.sh release`; Q-01 |
| 4A-11, 4A-12, 4A-17 | D-04, D-08 | `check-extra.sh workflow-lint` and `pipeline-check.sh static`; Q-01 |
| 4A-13 to 4A-16, 4A-32 | D-04 | `pipeline-check.sh static`; Q-01 |
| 4A-18 | D-00 (runs), A-1 (record) | record in the spec (discovery, no script) |
| 4A-19 | D-02, D-03 | `pipeline-check.sh static`; Q-01 |
| 4A-20, 4A-22 | D-02 | `pipeline-check.sh static`; Q-01 |
| 4A-21, 4A-23 to 4A-29, 4A-31 | D-03 | `pipeline-check.sh static`; Q-01 |
| 4A-30 | every W1 task | `pipeline-check.sh static`; Q-01 |
| 4B-01, 4B-03, 4B-04 | D-02 | `stack-check.sh image`; Q-02 |
| 4B-02 | D-02 | `stack-check.sh stack`; Q-02 |
| 4B-05 to 4B-19, 4B-21 to 4B-24 | D-02, D-03, D-07 | `stack-check.sh stack`; Q-02 |
| 4B-20 | D-04 (setup, command), D-08 | `stack-check.sh linux`; Q-02 |
| 4C-01 to 4C-09 | D-04 | Q-03 on the remote (deferred) |

Counts: 32 + 24 + 9 = 65 firm criteria; 4B-25 does not exist (T4-4 (a)). Every firm criterion has a builder and a check. 4A-18 is proven by its record, not by a script. Deferred acceptance: 4C-01 to 4C-09 (part C), and with them M1's line "the hosted pipeline is green on Linux and macOS".

## 5. Risks and who verifies them

| Id | Risk | Where | Verifies |
|---|---|---|---|
| R-1 | The non-root uid 10001 (and the image's `postgres` uid) cannot read a host-owned mode-600 secret file: compose bind-mounts file secrets with host owner and mode unless it honours `uid`/`gid`/`mode` (unverified, `<PIN:compose>`). 4A-27 (mode 600) and 4A-20, 4B-02 (non-root) then conflict | D-03, D-02 | R-01 answers first; D-09 probes on Colima in W0, before D-02 and D-03 write the secret form. A plain Linux host, the primary self-hosted target (AD-007), cannot be probed locally: the first Linux proof is 4C-07, which is deferred, so part B acceptance on Colima does not prove the Linux secret path. Fallbacks in ADR-0021 (needs the EM, and the PM if 4A-27 changes) |
| R-2 | Secrets reach logs, `docker inspect`, `config` output or image layers | D-02, D-03, D-06 | security-reviewer reads the entrypoint, init script and compose; 4A-29, 4B-04, 4B-18 |
| R-3 | The URL in the environment of PID 1 is readable through `/proc/1/environ` inside the container by uid 10001 (T4-2 (a) trade-off) | D-02 | security-reviewer accepts or rejects for M1; ADR-0021 states it |
| R-4 | `stack-check.sh` or a task removes the PM's own containers, volumes or images, or starts or reconfigures Colima beyond PM-8 (a) | D-06, D-09, Q-02 | code-reviewer reads every `docker`, `docker-compose`, `colima` line against 2.17; security-reviewer too |
| R-5 | Disk exhaustion on the Mac (22 GB free; Colima VM high-water mark does not shrink) | all cargo and engine steps | runners apply 1.1 gates and report sizes; the EM decides on reclaim (section 9 item 4) |
| R-6 | A dependency needs Rust above 1.88 (4A-07 fails, naming it) | D-00 probe | EM takes it to the PM (spec risk row); not decided here |
| R-7 | 4B-20 in a 6 GiB VM: memory for parallel `rustc` and Argon2 tests (19 MiB per hash, permits = CPU count), and the 2-second lifetime tests on an emulated or slow machine | Q-02 | `CARGO_BUILD_JOBS` limit; a failure is reported with its test name, not retried silently |
| R-8 | `scripts/check.sh` on Linux: `mawk`, GNU `stat`, socket path length, `/tmp` rules of `pg-test-cluster.sh` | 4B-20 | Q-02 reports; fixes go to a D-08 follow-up on the same two files (section 7 rule) |
| R-9 | Workflow: least privilege, pinned SHA, no secrets, fork pull requests | D-04 | security-reviewer; 4A-14 to 4A-16 |
| R-10 | First licence run finds crates outside PM-7 (a); part A cannot close until the PM answers each | D-00, D-01 | EM routes the list; the exceptions list in `deny.toml` is read by the security-reviewer |
| R-11 | `docker build` without buildx fails on Docker CLI 29 | D-02, D-09 | `docker-buildx` installed in D-00; plain syntax keeps both builders possible |
| R-12 | Digest and SHA pins stop security patches until bumped | D-02, D-03, D-04 | operator note (manual bump); accepted trade-off of T4-1 |
| R-13 | The `linux` job's container image and the Dockerfile build stage drift apart | D-04, D-02 | one digest in both (2.12); code-reviewer compares |
| R-14 | A check passes for the wrong reason (a vacuous negative case: a `publish = false` scratch crate in 4A-02, a grep on the wrong file) | D-05, D-06 | Q-01 and Q-02 read each check first; code-reviewer |

Security-reviewer reads before part A acceptance: D-01 (`deny.toml`, exceptions), D-02, D-03, D-04, D-08. Before part B: D-06 and the D-09 probe result, and signs `docs/p0/10` §12 items 8 and 13 for M1 (spec Definition of Done). Code-reviewer reads every diff.

## 6. Ambiguities and decisions taken here

1. **"except 4B-21" in the spec's format note.** 4B-21 is a `psql` query, not a Rust test. Read as a stale id for 4B-25 (the only criterion that would be a Rust test, under T4-4 (b)). Under T4-4 (a) every check of parts A and B is a script. The approved spec is not edited.
2. **Check scripts owner.** devops-engineer (spec, `.claude/README.md`); the qa-engineer reads and runs them (section 2.3).
3. **"Clean checkout" (4A-09, 4A-10).** The `git status --porcelain` before-and-after rule of 2.11, not a second copy of the tree (a second copy would need a second 20 GB target directory).
4. **Health check place.** `compose.yaml` only, not a `HEALTHCHECK` in the image (one place to read for 4A-21).
5. **4A-05 registry case.** May need a network registry; D-05 reports before W2 if it cannot be built offline, and the EM takes the deviation to the PM.
6. **JS jobs in the pipeline.** The two approved specs point at each other: WB-004 "Out of scope" says WB-005 adds the Node jobs; WB-005 says WB-004 adds the JS job when it wires the pipeline. Decided: no JS job in WB-004. The `linux` and `macos` jobs already run `scripts/check.sh`, so WB-005's JS steps run there once WB-005 adds Node and browsers to `scripts/ci-linux-setup.sh` and to the `macos` setup step (section 7). The EM confirms.
7. **Image tag.** `wb-server:${WB_IMAGE_TAG:-dev}`; "tag = release version" of `docs/p0/01` §8 waits for release tagging (out of scope).
8. **4B-02 runs under `stack`, not `image`.** The spec lists it under "Image", but its Given is "the running `wb-server` container", which needs the database and the secrets. The criterion text is unchanged.
9. **Bootstrap superuser secret.** Generated (third file) unless R-01 shows the image needs none; 4A-27 says "per secret that `compose.yaml` declares", so the count follows the file.

## 7. Ordering with WB-005

Both tickets share one working tree, no branches, and nothing is committed until the PM accepts. So file ownership is by time.

Rule (the EM applies it; the WB-005 architect follows it):
1. WB-004 holds `scripts/check.sh` and `scripts/pg-test-cluster.sh` from W1 until the 4B-20 run of Q-02 is green. WB-004's only edits to them are D-08 (shellcheck, no behaviour change) and, if 4B-20 finds a Linux portability bug, one follow-up of D-08 on the same files.
2. WB-005's task that edits `scripts/check.sh` (JS steps, summary keys, Node check) starts after that point, on top of WB-004's version. WB-005 tasks on other files (`apps/web/`, `packages/ui/`, root `package.json`, `.nvmrc`, static serving in `crates/wb-server`) may start any time after WB-005's own plan, subject to rules 2a and 4.
2a. Proof freeze. The WB-004 proofs build the working tree (W2) or a copy of it that includes untracked files (scratch copies, the image context, 4B-20). So while a WB-004 proof runs (D-00's probes, W2, W3), the working tree holds no WB-005 change under `crates/`, `Cargo.toml`, `Cargo.lock` or `scripts/` unless that change has already passed `scripts/check.sh`. Before each proof run the EM reads `git status --porcelain` and records which WB-005 files are present. A half-built WB-005 change would otherwise fail, or falsely pass, the MSRV, release, image and 4B-20 proofs.
3. WB-005 owns adding Node and browsers to `scripts/ci-linux-setup.sh` and to the `macos` step of `.github/workflows/ci.yml`, after WB-004 part B is accepted. It then reruns `scripts/stack-check.sh linux` (4B-20) on the tree with its JS steps.
4. Disk: one cargo build at a time across both tickets; WB-005's native builds need about 20 GB, which the Mac may not have after part B (1.1). Recommended order: WB-004 part A, WB-004 part B, the reclaim decision of section 9 item 4, then WB-005's cargo waves. WB-005 work that runs no cargo (writing code, `npm ci`, Playwright downloads of about 1 to 2 GB) may overlap with WB-004.
5. Fallback if part B is blocked (Colima, disk, R-1): the EM may hand `scripts/check.sh` to WB-005 at the end of WB-004 part A. Then 4B-20 runs later on the tree with WB-005's JS steps, and `scripts/ci-linux-setup.sh` gains Node before 4B-20 can pass (WB-005's change under rule 3). The EM decides and records it.
6. Later files: `Dockerfile` (copying `apps/web/dist` into the image under WB-005's `WB_WEB_DIR`) and `compose.yaml` stay WB-004's until part B is accepted; WB-005's changes to them come after, as a WB-005 task.

## 8. Gates not runnable locally

- Part C (4C-01 to 4C-09): needs a remote repository and GitHub runners (PM-6 (b), deferred). Until then, 4A-11 to 4A-17, 4A-32 and 4B-20 are the local stand-ins.
- Linux x86_64 and a plain Linux Docker host (4C-01, 4C-07; R-1 on a non-Colima engine).
- macOS runner behaviour (`postgresql@17` availability, `rustup`): only `<PIN:runner-macos>` facts until 4C-03.
- `actionlint` proves syntax and expressions, not that a runner label, `container:` or `go install` works.
- Proto lint through `buf` in CI: not added (T4-9 default), decided again from 4A-18.

R-01 answers are recorded here when they arrive (empty on purpose).

## 9. Open items for the EM and PM

1. PM-7 exception round: D-00's licence list goes to the PM; each entry needs "WB-004 PM-7 exception: <crate> <licence>" or "WB-004 PM-7 reject: <crate>". Part A cannot close before.
2. R-1 fallback, if D-09 shows the secret unreadable: EM and architect choose among the options of ADR-0021; if 4A-27's mode changes, the PM approves the criterion change.
3. Images that are not `wb-*`: the EM's rule allows Docker actions on `wb-*` only, but the probe and the builds must pull the pinned `debian`, `postgres` and `rust` images (about 2 GB in the VM). The EM confirms the pulls before D-09, and decides after part B whether they stay (faster reruns) or are removed by exact reference. Build cache: with buildx, removing `wb-server:check-*` leaves 3 to 5 GB of build-stage cache; the plan budgets it as permanent unless the EM grants one `docker builder prune` (it acts on the whole engine, so only after the PM confirms the engine holds no build cache of their own). No other prune command either way.
4. Disk after part B: expected about 17 GB free on the Mac with the VM at its high-water mark. Options for the PM, in order of reversibility: (a) try `colima ssh -- sudo fstrim -a` and measure (R-01 Q `<PIN:colima>`); (b) the PM frees space elsewhere; (c) `colima delete` and recreate (destroys everything in the VM, including the PM's own containers: the PM's call only). Needed before WB-005's cargo waves.
5. JS job decision of section 6 item 6: the EM confirms and tells the WB-005 architect.
6. After part A and part B acceptance, the architect updates `docs/p0/01` §8 and §9.1 where compose differs from the table (no `8443`, no `wb-artifacts`, no master key secret at M1, URLs built by the entrypoint from secret files, image tag `dev`), and the EM updates `.claude/README.md` rows (`Dockerfile`, `compose.yaml`, `.env.example`, `deploy/`, `.github/workflows/`, licence check, `buf`). Neither file is edited by this plan.
