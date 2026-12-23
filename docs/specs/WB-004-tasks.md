# WB-004: task split

Spec: `docs/specs/WB-004.md`, approved by the PM on 2026-12-16 with every recommended default (PM-6 (b), PM-7 (a), PM-8 (a), PM-9 (a), PM-10 (a), T4-1 to T4-13; record in the spec, "Approval record"). Written by solution-architect, 2026-12-16. Where this file differs from the spec, this file wins; each difference is listed in section 6. Decisions with lasting consequences: ADR-0021 (image and secret flow) and ADR-0022 (CI shape and dependency policy).

The architect had no shell when this file was written. Every size, version, digest and tool behaviour below is either a slot for the tech-researcher (`<PIN:...>`, section 2.1) or a statement marked "unverified" that the first task measures.

Subagents cannot start other subagents, so the EM runs the waves in order. Within a wave every task touches files no other task touches. A task that finds it needs a file owned by another task, or anything outside the files listed for it, stops and reports to the EM. It does not edit the file.

Standing rules for every task: Conventional Commits, no AI attribution, LF endings; nothing is committed, pushed or stashed except by the EM after the PM accepts (`CLAUDE.md`). No task creates a remote, adds a remote or pushes. No task binds, publishes or connects to host port 5432 (the developer's own Postgres); the compose-internal `postgres:5432` is not a host port. No task edits `crates/`, `proto/`, `Cargo.toml` or `Cargo.lock` (T4-2 (a) and T4-12 (a) need no backend change; T4-4 (a) adds no harness mode). The Docker and Colima rules of section 2.17 bind every task that runs `docker`, `docker-compose` or `colima`.

Parts A and B are accepted separately and in that order. Part C is a deferred acceptance step (PM-6 (b)): it starts only after the PM creates a remote repository and says so.

## 1. Waves

**Status 2026-12-16: W2 is done except the EM decisions; W3 starts now.**
- Done:
  - W0 (R-01, D-00, D-09) and W1 are authored, reviewed and fixed.
  - Q-01: 4A-01 to 4A-32 pass. 4A-33 and the fix-wave check changes wait for a rerun of `static` (54 lines, section 3 Q-01).
  - The EM's lean `scripts/check.sh` run is green.
- Waiting for the EM and PM: acceptance of part A.
- Q-02 (W3) may start when all of these hold:
  - The lean variables are exported.
  - `scripts/stack-check.sh preflight` passes its gates at their script defaults. The Mac moves between 13 and 19 GiB free, so the gate of 14 before `linux` may fail on a low day. A failing gate stops the run and goes to the EM. No task lowers or waives a gate.
  - Colima is running, or was started under PM-8 (a).
  - The new `postgres` digest of 2.1 is in `compose.yaml` (it is, at the fix wave). Its pull is of a non-`wb-*` image, under the EM confirmation of section 9 item 3.
  - The working tree holds no unchecked WB-005 change under `crates/`, `Cargo.*` or `scripts/` (section 7 rule 2a).
- Q-02 runs, in this order: `image` (4B-01, 4B-03, 4B-04), `stack` (4B-02, 4B-05 to 4B-19, 4B-21 to 4B-26), the manual items of section 3 Q-02 on their own stack, then `linux` alone and last (4B-20).

| Wave | Part | Tasks | Runs cargo? | Starts when |
|---|---|---|---|---|
| W0 | A | R-01 tech-researcher (pins, section 2.1); D-00 devops-engineer (disk baseline, `cargo clean`, tool installs of PM-9 (a), then the three early probes of section 2.2); then, after R-01, D-09 devops-engineer (engine preflight and the secret-mode probe, R-1) | D-00 only, serially; D-09 builds nothing | now; D-09 when R-01 has given the image pins |
| W1 | A | D-01 dependency policy and data notice; D-02 image, entrypoint, Postgres init; D-03 compose, secrets, env files; D-04 workflow, Linux setup, second check script; D-05 part A check script; D-06 part B check script; D-07 operator note; D-08 shellcheck fixes of existing scripts | no (authoring only; `docker-compose config` and `shellcheck` may run, they build nothing) | R-01 done (pins needed), D-00 tool installs done, and D-09 passed (the secret mode itself is decided: option (b), PM-approved 2026-12-16). D-01, D-04, D-05, D-06, D-07 and D-08 may start before D-09 ends; D-02 and D-03 wait for it. D-00's cargo probes may still be running |
| W2 | A | Q-01 qa-engineer runs part A in the order of section 1.2, one cargo command at a time; fix tasks to the owners of W1 (same files); EM runs `scripts/check.sh` once (regression check of D-08); reviews; PM accepts part A. A-1 (the 4A-18 record) is done (2026-12-16); no licence exception round is needed (D-00) | yes, one command at a time | W1 merged |
| W3 | B | Q-02 qa-engineer runs `stack-check.sh preflight`, then `stack-check.sh image`, then `stack`, then, alone and last, `linux` (4B-20); fix tasks to the W1 owners; reviews; PM accepts part B | inside the Colima VM only; host `target/` is empty | part A accepted, host `cargo clean` done, preflight disk gate passed |
| W4 | C | Q-03 qa-engineer and the EM run the jobs on the remote (4C-01 to 4C-09) | on runners | the PM creates a remote and approves it (deferred) |

Part A is done when 4A-01 to 4A-32 pass (4A-01 after every licence exception is answered), the reviews are done, and A-1 has written the 4A-18 record. Part B is done when 4B-01 to 4B-24 pass and the reviews are done. Under T4-4 (a) 4B-25 does not exist. Updated 2026-12-16 (fix wave): part A is 4A-01 to 4A-33; part B is 4B-01 to 4B-25, with 4B-25 reused for the setuid check (section 6 item 10), plus the manual items of Q-02. Updated 2026-12-17: 4B-26 (superuser refused over TCP) was added after the part B acceptance; it passed in the Colima rerun of 2026-12-17 (section 6 item 12).

### 1.1 Disk plan (measured by D-00 on 2026-12-16; build sizes still unverified estimates)

**Measured after W2 (2026-12-16, EM). These numbers replace the estimates below:**
- Lean `scripts/check.sh` (default `target/` plus `target/wb-acceptance`): peak 3.86 GB. The estimate was 9 to 11 GB lean and about 20 to 30 GB with debuginfo.
- Lean MSRV probe (`cargo +1.88.0 build --workspace --all-targets --locked`): passed in 48 s, final 0.84 GB.
- Release build of the three binaries: 587 MiB.
- Mac free space moves between 13 and 19 GiB, for reasons outside this work. Every host step fits, so part B no longer needs space freed on the Mac.
- The remaining disk risk is the Colima VM: `/var/lib/docker` had 34 GB free and 3.3 GB used. The VM file on the Mac grows with the image build and the 4B-20 container (lean, expected under 10 GB together, unverified).
- The gate values stay as written in the scripts. Changing a gate is an EM decision, and waiving one is not approved.

The rest of this section is the plan as first written and is kept for the record.

Measured (D-00, 2026-12-16): disk 228 GiB, **14 GiB free** (not the 22 to 40 GB this plan first assumed); the repository has no `target/` (`cargo clean` freed nothing); `~/.colima` 11 GB; reclaimable by the PM, outside this repository: `~/.npm` 5.0 GB, `~/Library/Caches` 6.1 GB, the pnpm store 3.5 GB. At 14 GiB free no full debug cargo build (about 20 GB with debuginfo) fits, and part B does not fit either.

Lean builds (approved by the PM on 2026-12-16, environment only; spec "Approval record"): every gate build runs with `CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_PROFILE_TEST_DEBUG=0` in the environment. Debuginfo is most of a debug target directory; the "lean" column below is the architect's unverified estimate (roughly half), to be replaced by the first measured run. The variables change no compiled behaviour that a test checks (panic messages keep file and line; only backtraces lose symbols), and no criterion text. They are also set in the workflow's top-level `env:` (2.12), so the local runs and the hosted jobs, and 4B-20 and the `linux` job, keep the same commands. Every runner of a gate build (EM, Q-01, Q-02) exports both variables first.

Rules:
- One cargo build at a time on the whole machine, including WB-005's builds. Never two cargo commands in parallel in different target directories.
- One target directory with content at a time. Between the default `target/`, `target/msrv`, `target/release` and the Linux container, the runner deletes the previous one (`cargo clean`, or `rm -rf target/msrv`) before the next build. Rust 1.88 and 1.99 artefacts would otherwise coexist.
- A scratch tree that builds gets its own target directory and is deleted at the end of its check. The part A checks build in scratch only for 4A-08, which fails at the `rust-version` check before compiling.
- Before part B: `cargo clean` on the host. Part B builds only inside the Colima VM.
- A wave never starts if `df -h ~` shows less free space than its gate below. The runner reports `df -h ~`, `du -sh target` and `du -sh ~/.colima` at the start and end of each wave.
- The check scripts enforce the gate themselves: before every cargo build or engine build, `check-extra.sh`, `pipeline-check.sh` and `stack-check.sh` print `df -h ~` and exit 1 with `<script>: only <n> GiB free on <path>, this step needs <m> GiB; free space first (docs/specs/WB-004-tasks.md 1.1)` when free space is under the step's gate. Gate values are named variables at the top of each script (`gate_msrv_gb`, `gate_release_gb`, `gate_image_gb`, `gate_linux_gb`). Each script picks the lean gate when `CARGO_PROFILE_DEV_DEBUG=0` is set in its environment and the default-debuginfo gate otherwise (peak of the default column plus 3 GB), so declining lean builds cannot let an oversized build start; an environment variable of the same name in upper case overrides them. Where `colima` or `~/.colima` does not exist (a hosted runner), the scripts skip only those two report lines, never the gate itself. They fail, never skip. `scripts/check.sh` is not changed (section 7); the EM checks its gate by hand before running it.
- Gates are free space before the step, so a gate = expected peak + 3 GB margin.

| Step | Expected peak, default debuginfo (unverified) | Expected peak, lean (unverified) | Gate before it (lean) |
|---|---|---|---|
| D-00 `cargo clean` | done; freed nothing (no `target/`); 14 GiB free measured | - | - |
| D-00 tool installs | done (Rust 1.88.0 minimal, five Homebrew bottles, advisory database); size inside the 14 GiB measurement | - | - |
| D-00 MSRV probe, then W2 `check-extra.sh msrv` (`target/msrv`, `--all-targets`) | 8 to 12 GB | 4 to 6 GB | 9 GB; deleted right after. **Not run yet**: the old 15 GB gate failed at 14 GiB |
| W2 `check-extra.sh release` (`target/release`; release profile has no debuginfo by default, so lean changes nothing) | 3 to 5 GB | 3 to 5 GB | 8 GB; `cargo clean` after |
| W2 EM `scripts/check.sh` (default `target/` plus `target/wb-acceptance`) | about 20 GB | 9 to 11 GB | 14 GB: does not fit at 14 GiB free with margin; needs about 5 GB freed first (section 9 item 4); `cargo clean` after |
| W0 D-09 probe (pulls `debian`, `postgres`; C15 apt install in a throwaway container) | about 1 GB in the VM | same | 4 GB on the Mac |
| W3 image build in the VM (`rust` base image about 1.5 GB plus release build cache) | 5 to 7 GB | 5 to 7 GB | 10 GB on the Mac and inside the VM |
| W3 4B-20 Linux container (`target/` and `target/wb-acceptance` in the container layer; the lean variables passed with `-e`) | about 20 GB | 9 to 11 GB | 14 GB on the Mac and inside the VM, after the `wb-server:check-*` images are removed |

Totals. Part A, lean, one step at a time: peak about 11 GB (the EM's `check.sh`), so the Mac needs about 14 GB free at that moment, which it has only if nothing else grows. Part B, lean: the VM file on the Mac grows by about 1 + 7 + 11 = 19 GB (it does not shrink, below), against 14 GiB free today. **Part B cannot run unless the PM frees about 10 GB first** (the three caches named above total 14.6 GB) or `fstrim` proves it returns space. Section 9 item 4 asks the PM.

The Colima VM disk is a sparse file under `~/.colima` (40 GiB limit in the profile; 11 GB on the Mac today, measured), which already holds an unknown amount of the PM's own data. It grows with use and, by assumption, does not shrink when images or containers are deleted (R-01 `<PIN:colima>` asks whether `fstrim` inside the VM returns space). So `stack-check.sh preflight` gates on both the Mac (`df -h ~`) and the inside of the VM (`colima ssh -- df -h /var/lib/docker` and `docker system df`). Build cache: with buildx, `docker rmi` of `wb-server:check-*` leaves the cache layers of the build stage in place, and section 2.17 forbids `docker builder prune` without the EM. This plan therefore budgets the build cache (3 to 5 GB) as permanent unless the EM grants that one command (section 9 item 3). Expected high-water mark after part B, lean: about 19 GB above what the VM holds today. Consequence for WB-005 (section 7): every gigabyte part B adds to the VM file is gone for WB-005's native builds, which also need about 10 GB lean. The EM must settle the space before part B and again before WB-005's cargo waves (section 9 item 4).

### 1.2 Order of the part A runs in W2 (Q-01)

1. `scripts/check-extra.sh deny` (4A-01, 4A-03, 4A-04; no build). D-00's first run with the PM-7 (a) list found no crate that needs an exception (section 3, D-00 status), so `deny.toml` starts and stays with an empty exception list and 4A-01 needs no PM round for Cargo crates.
2. `scripts/pipeline-check.sh static` (every 4A criterion that builds nothing; section 2.14).
3. `scripts/pipeline-check.sh msrv` (4A-07, 4A-08), then `rm -rf target/msrv`.
4. `scripts/pipeline-check.sh release` (4A-09, 4A-10), then `cargo clean`.
5. The EM runs `scripts/pg-test-cluster.sh start`, `scripts/check.sh` (D-08 changed the existing scripts), then `cargo clean`.

## 2. Contracts

Every task depends on these. A change goes through the EM to the architect.

### 2.1 Pins (R-01, W0)

No digest, SHA, version, codename or runner label is written from memory. R-01 (tech-researcher) answered on 2026-12-16 from the sources named below, read on that day, without running anything. Confidence: "verified" (read in the primary source, docs or code at the pinned tag), "partly" (read once, or from a nearby version; the confirm command decides), "Chưa xác minh" (not established; the named probe decides). D-00, D-09 and the W1 tasks copy the values into the files; a confirm command that disagrees stops the task and goes to the EM. The slot names stay in the contracts below as references to this table.

| Slot | Value | Source | Confidence (confirm command, list below) |
|---|---|---|---|
| `<PIN:debian>` | `trixie` (Debian 13) | debian.org/releases | verified |
| `<PIN:runtime-image>` | `debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0` (index; amd64 and arm64 entries present) | Docker Hub API, tag `trixie-slim`, last updated 2026-11-24 | partly (C1) |
| `<PIN:rust-image>` | `rust:1.99.0-slim-trixie@sha256:2752b332db73fdbb7dc576f06c82ed1f312005784ef913d7e04a28f5f55dc581` (index). Frozen tag: last pushed 2026-10-09, no longer in the official-images manifest, so it gets no rebuilds (base-image patches stop; manual bump, 2.16). Contents (read from the 1.100.1 Dockerfile of the same template, not the 1.99.0 one): `gcc`, `libc6-dev`, `ca-certificates`; profile `minimal`, so **no `rustfmt` and no `clippy`**; `RUSTUP_HOME=/usr/local/rustup`, `CARGO_HOME=/usr/local/cargo`, both `chmod -R a+w`; **no `git`** | Docker Hub API; `rust-lang/docker-rust` Dockerfile at `767376b` | partly (C2, C3) |
| `<PIN:postgres-image>` | `postgres:17.12-trixie@sha256:2c8b5bd9fc09bfde001dd6a6f7cd19294a20be098d555b64c945a1de8a233a49` (index). Changed 2026-12-16 in the fix wave: the tag was rebuilt upstream that day. The old pin `sha256:97fb53376be3e4fb1a8a61421daa69dcc3bf2fa39bda3259f5245f9a455af1a9` is the digest D-09 pulled and checked (C4). No report shows a check of the new digest. Q-02 checks it before `stack`: pull it by tag and digest under section 9 item 3, then compare the local `RepoDigests` | Docker Hub API (last updated 2026-11-26, then rebuilt 2026-12-16); official-images library file | partly (C4 passed on the old digest; the new one is checked at Q-02) |
| `<PIN:postgres-image>` facts | `postgres` user uid 999, gid 999; `PGDATA=/var/lib/postgresql/data`; `STOPSIGNAL SIGINT`. `POSTGRES_PASSWORD` or `POSTGRES_PASSWORD_FILE` required on an empty volume (both set is an error); `POSTGRES_PASSWORD_FILE` is read **as root**, before the `gosu` drop. `initdb` runs without `--auth`, so `local` and `127.0.0.1` lines are `trust`, plus an appended `host all all all scram-sha-256`. The temporary init server is socket-only. Init scripts run once on an empty `PGDATA`, **as uid 999** after the `gosu` re-exec; an executable `*.sh` runs as a child. `POSTGRES_*` variables are unset after init | `docker-library/postgres` Dockerfile and `docker-entrypoint.sh` at `5f4fd26` | verified, except the resulting `pg_hba.conf` (partly, C5) |
| `<PIN:compose>` | `docker-compose` 5.8.1 is the current release (2026-11-27). **`uid`, `gid`, `mode` of a service secret are ignored for a `file` source**: Compose bind-mounts the host file read-only and never reads those fields; they work only for an `environment` source. `up --build` builds the image (`ensureImagesExists`) before creating containers, and `pull_policy: never` with no local image is not an error at the pull stage, so `wb-migrate` gets the image `wb-server` builds. `config --format json` and `--quiet` exist. Whether `config` needs an engine: not documented | Compose container-spec docs; `pkg/compose/create.go`, `pull.go`, `build.go` at v5.8.1; config reference | verified for secrets and `--format`; partly for `up` (C7); Chưa xác minh for `config` without an engine (C6) |
| `<PIN:buildx>` | Formula `docker-buildx` 0.39.1 (arm64 bottles). The CLI looks for plugins in `~/.docker/cli-plugins` first, then `cliPluginsExtraDirs`, not `PATH`; the symlink of 2.2 is valid. The formula's caveat asks to edit `~/.docker/config.json`: **not done** (2.2). Without the plugin the CLI falls back to the deprecated legacy builder unless `DOCKER_BUILDKIT=1` | Homebrew formula API and source; docker/cli `manager_unix.go`; Docker deprecated-features page | partly (C8, C9) |
| `<PIN:colima>` | Colima 0.10.3 is the latest release. Defaults (read on `main`, not the v0.10.3 tag): `$HOME` mounted writable, `mountType` virtiofs for `vz`. How a host file's owner and mode appear in a container: **not documented**; third-party reports say virtiofs reports the owner as the asking uid (or 0:0), so a host mode-600 file may look readable on Colima while it is not on Linux. `fstrim`: the FAQ gives `colima ssh -- sudo fstrim -a` and says space is released at start; whether the sparse file on the Mac shrinks is not stated | Colima defaults file, releases, FAQ, issue #1258 | partly (C10); owner and mode Chưa xác minh (D-09 measures); shrink partly (section 9 item 4 (a) measures) |
| `<PIN:cargo-deny>` | 0.22.3 (2026-12-03), MSRV 1.95.0. **Install from the Homebrew bottle** (`brew install cargo-deny`, 0.22.3, arm64 bottles), not `cargo install`. `--locked` and `--config` are top-level options **before** the subcommand: `cargo deny --locked --config <file> check licenses` | EmbarkStudios release and `Cargo.toml` at 0.22.3; Homebrew formula API; cargo-deny "common options" docs | verified; the bottle tag for this macOS partly (C11); flag order partly (C12) |
| `<PIN:cargo-deny>` keys | `[licenses]` `allow = [...]`, `exceptions = [{ crate = "x", allow = ["..."] }]`, `confidence-threshold` (default 0.8), `private = { ignore = true }` (skips `publish = false` members), `unused-allowed-license` (default `warn`); old keys `unlicensed`, `deny`, `copyleft`, `default` now error; GNU ids match strictly. `[advisories]` `yanked = "deny"`, `ignore = [{ id = "RUSTSEC-...", reason = "..." }]`, `unmaintained` and `unsound` default `workspace`; `vulnerability`, `notice`, `severity-threshold` removed (vulnerabilities always error). `[bans]` `multiple-versions = "warn"`, `wildcards`, `allow-wildcard-paths = true`, `deny = [{ crate = "openssl" }, ...]`. `[sources]` `unknown-registry = "deny"`, `unknown-git = "deny"` (defaults `warn`), `allow-registry` defaults to crates.io, `allow-git = []` | cargo-deny config docs | verified (docs; they contradict themselves on `unsound`, the first run decides) |
| `<PIN:actionlint>` | 1.7.12 (2026-03-30); Homebrew `actionlint` 1.7.12. Knows `ubuntu-24.04`, `macos-15`, `macos-26`; **does not know `ubuntu-26.04`** | release API; Homebrew; `rule_runner_label.go` at v1.7.12 | verified; module path partly (C13) |
| `<PIN:shellcheck>` | 0.12.0 (2026-12-03); Homebrew `shellcheck` 0.12.0. The `ubuntu-24.04` runner ships 0.9.0 from apt (version divergence; 2.12 decides) | release API; Homebrew; runner image readme | verified |
| `<PIN:buf>` | 1.76.0 (2026-12-03); Homebrew `buf` 1.76.0. `--against` accepts `binpb` (a `FileDescriptorSet` is a Buf image); inline JSON for `--config` not shown in the docs | buf release API, inputs and CLI docs | version verified; `.binpb` partly and inline `--config` Chưa xác minh (D-00 probe 3 decides) |
| `<PIN:checkout>` | `actions/checkout` **v7.0.1** (2026-07-20), SHA `3d3c42e5aac5ba805825da76410c181273ba90b1` (two endpoints agree). Without `git` 2.18+ on `PATH` it falls back to the REST API; whether that covers a job container is not stated; the result has no `.git` directory | GitHub API (release, tag ref, commit); checkout README | SHA verified (C14); container fallback partly (part C proves) |
| `<PIN:runner-linux>` | **`ubuntu-24.04`** (x86_64). Sources disagree on what `ubuntu-latest` is; `ubuntu-26.04` would fail 4A-11. Image has `rustup` 1.29.3, Rust 1.100.1, shellcheck 0.9.0, Docker Compose 2.38.2; Go only as cached tool versions, `go` on `PATH` Chưa xác minh | runner-images README and Ubuntu 24.04 readme; GitHub runner docs | partly |
| `<PIN:runner-macos>` | **`macos-26`** (arm64, the current `macos-latest`); `macos-15` is the fallback label. `rustup` 1.29.3, Rust 1.100.1, `jq` 1.8.2, Git; **no PostgreSQL, no shellcheck, no Go** listed, so the job installs `postgresql@17` with Homebrew | macOS 26 and 15 arm64 readmes | partly (`brew install postgresql@17` on the image Chưa xác minh until part C) |
| containers | Job `container:` and service containers need a Linux runner. Steps of a job with `container:` run in `sh` unless a shell is set | GitHub docs (service containers, container jobs) | verified |
| `<PIN:pg-deb>` | `postgresql-17` 17.12-0+deb13u1 (depends on `postgresql-client-17`, `postgresql-common`, `locales`, `ssl-cert`). `/usr/lib/postgresql/17/bin/` holds `postgres`, `initdb`, `pg_ctl` (server package) and `psql`, `pg_isready` (client package). Whether the postinst creates a `17/main` cluster in a container: not checked | packages.debian.org (package and file lists) | names and paths verified; postinst Chưa xác minh (C15) |
| `jq` | `/usr/bin/jq` ships with macOS 15 and later (jq 1.7.1-apple), per a third-party report | GitHub issue `CarlosNZ/alfred-workflows#1` | partly (C16) |
| Homebrew variables | `HOMEBREW_NO_AUTO_UPDATE`, `HOMEBREW_NO_INSTALL_UPGRADE` (named formula only; dependencies not stated), `HOMEBREW_NO_INSTALLED_DEPENDENTS_CHECK`, `HOMEBREW_NO_INSTALL_CLEANUP`: all exist under these names | Homebrew manpage | verified |
| `<PIN:actionlint-tar>` | `https://github.com/rhysd/actionlint/releases/download/v1.7.12/actionlint_1.7.12_linux_amd64.tar.gz`, SHA-256 `8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8`, 2353908 bytes | upstream checksums file `actionlint_1.7.12_checksums.txt` of the v1.7.12 release | verified by two fetches; archive layout unverified (C17) |
| `<PIN:shellcheck-tar>` | `https://github.com/koalaman/shellcheck/releases/download/v0.12.0/shellcheck-v0.12.0.linux.x86_64.tar.xz`, SHA-256 `28827970d4166f58329182a0593f506ea54b40e34f18414ff43392baff9dc754`, 1446328 bytes | GitHub release asset `digest` field only; upstream publishes no checksum file (trust limit, ADR-0022) | verified by two fetches; archive layout unverified (C17) |
| runner disk | GitHub publishes 14 GB SSD for `ubuntu-24.04` and `macos-26`; real free space unknown (2.12 logs it) | GitHub runner docs (R-01 follow-up) | partly; part C measures |
| `<PIN:checkout>` recheck | SHA `3d3c42e5aac5ba805825da76410c181273ba90b1` reconfirmed for v7.0.1 | R-01 follow-up | verified |
| cargo-deny on runners | `cargo install --locked cargo-deny@0.22.3` needs only a C compiler (`ring`, `zstd-sys`); present on both runner images | R-01 follow-up | partly; part C proves |

D-00 results (2026-12-16) settle three rows above: `buf` inline `--config` JSON works and `.binpb` is accepted as `--against` (4A-18 record); `/usr/bin/jq` is jq-1.7.1-apple; `cargo-deny` 0.22.3 installed from the Homebrew bottle on this Mac.

Confirm commands (read-only; R-01's list; run by the task named, results to the EM):
- C1, C2, C4 (D-09, after the buildx symlink): `docker buildx imagetools inspect debian:trixie-slim`, `... rust:1.99.0-slim-trixie`, `... postgres:17.12-trixie`; each `Digest:` line must equal the value above.
- C3 (D-09, after the pull): `docker run --rm --entrypoint sh rust:1.99.0-slim-trixie@sha256:<d> -c 'gcc --version | head -1; ls /usr/include/stdio.h; rustfmt --version; cargo clippy --version; echo "$CARGO_HOME $RUSTUP_HOME"; stat -c "%a" /usr/local/cargo /usr/local/rustup'`. Expect `rustfmt` and `clippy` to fail and both homes world-writable.
- C5 (D-09, in its throwaway `wb-check-probe` Postgres): `docker exec <container> grep -v '^#' /var/lib/postgresql/data/pg_hba.conf`.
- C6 (D-03): `DOCKER_HOST=unix:///nonexistent docker-compose config --quiet` on a scratch copy; exit 0 means `config` needs no engine (4A-23, 4A-24 to 4A-26, 4A-29 stay R0).
- C7 (D-09): a scratch project `-p wb-check-probe` with one service that builds an image and a second service using that image with `pull_policy: never`; `up --build` must start both.
- C8, C9 (D-00): `docker buildx version` and `docker info --format '{{.ClientInfo.Plugins}}'` before and after the symlink. Do not run `DOCKER_BUILDKIT=0 docker build`.
- C10 (D-09): `colima status`, `colima list -j`, `cat ~/.colima/default/colima.yaml` (real `mounts`, `mountType`, `disk`).
- C11 (D-00, before installing): `brew info --json=v2 cargo-deny | jq '.formulae[0].bottle.stable.files | keys'`, then `brew install --dry-run actionlint shellcheck buf docker-buildx cargo-deny`; report exactly what would be installed or upgraded. Anything outside the five formulae and their new dependencies (an upgrade of `docker`, `colima`, `docker-compose` or `postgresql@17`) stops D-00 for the EM.
- C12 (D-00): `cargo deny --help | grep -E 'locked|config'` and `cargo deny check --help | grep -E 'locked|config'`.
- C13 (D-04): `curl -sI https://proxy.golang.org/github.com/rhysd/actionlint/@v/v1.7.12.info` (only if the `go install` route is kept; 2.12 uses the release tarball instead).
- C14 (EM, any time): `git ls-remote https://github.com/actions/checkout refs/tags/v7.0.1` must print `3d3c42e5aac5ba805825da76410c181273ba90b1`.
- C15 (D-09, in a throwaway container, not on the host): `docker run --rm --name wb-check-probe-pg debian:trixie-slim@sha256:<d> sh -c 'apt-get update && apt-get install --no-install-recommends -y postgresql-17 && ls /usr/lib/postgresql/17/bin/psql && ls /var/lib/postgresql/17'`.
- C16 (D-00): `ls -l /usr/bin/jq && /usr/bin/jq --version`. Done: jq-1.7.1-apple.
- C17 (D-04, before pinning in `ci.yml`): for each tarball, `curl -fsSL <url> | shasum -a 256` must equal the pin, and `curl -fsSL <url> | tar -t<z|J>f -` lists the binary's path inside the archive (the unpack step of 2.12 uses that path).

### 2.2 Tool installs and early probes (D-00, PM-9 (a))

PM-9 (a) allows exactly these, at user level, no `sudo`, nothing else: `cargo-deny`, `actionlint`, `shellcheck`, `buf`, `docker-buildx`, and the Rust 1.88.0 toolchain. The repository pin 1.99.0 does not change. Commands (run from `$HOME`, not from the repository, so `rust-toolchain.toml` does not apply):

```sh
df -h ~ ; du -sh <repo>/target ~/.colima ~/.cargo ~/.rustup 2>/dev/null     # report
cd <repo> && cargo clean && cd ~                                            # frees the WB-003 target dir
export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_UPGRADE=1 HOMEBREW_NO_INSTALLED_DEPENDENTS_CHECK=1 HOMEBREW_NO_INSTALL_CLEANUP=1
brew install --dry-run actionlint shellcheck buf docker-buildx cargo-deny   # C11: report, stop on any unexpected upgrade
brew install actionlint shellcheck buf docker-buildx cargo-deny             # into /opt/homebrew (user-owned); cargo-deny 0.22.3 bottle
mkdir -p ~/.docker/cli-plugins
ln -sfn "$(brew --prefix docker-buildx)/bin/docker-buildx" ~/.docker/cli-plugins/docker-buildx   # symlink only
rustup toolchain install 1.88.0 --profile minimal                           # ~/.rustup/toolchains/1.88.0-*
```

The four `HOMEBREW_*` variables stop Homebrew from upgrading `docker`, `colima`, `docker-compose` or `postgresql@17` as a side effect and from cleaning the PM's other kegs (names verified, 2.1; `HOMEBREW_NO_INSTALL_UPGRADE` is documented for the named formula only, so C11's dry run is the check for dependencies). If the local tap lacks a formula, D-00 stops and reports; it does not run `brew update` without the EM. `~/.docker/config.json` is not edited, even though the `docker-buildx` caveat asks for it: the symlink into `~/.docker/cli-plugins/` is enough (2.1). `cargo-deny` comes from the Homebrew bottle, so no 1.5 GB compile and no `cargo install`. D-00 reports each tool's `--version` and where it landed.

Early probes (D-00, after the installs, one at a time; results to the EM, nothing committed):
1. MSRV: from the repository, `cargo +1.88.0 build --workspace --all-targets --locked --target-dir target/msrv`; report the exit code and, on failure, the crate and the `rust-version` it names (spec risk row). Then `rm -rf target/msrv`.
2. Licences: write a draft config with the PM-7 (a) allow list into the session scratchpad (not the repository) and run `cargo deny --locked --config <draft> check licenses` (options before the subcommand; C12); report every crate outside the list with its licence expression. The EM sends that list to the PM at once (PM-7 exception round, 4A-01).
3. `buf`: from `proto/`, `buf lint` and `buf breaking --against ../crates/wb-proto/tests/baseline/workbench.node.v1.binpb`, both with the inline config `{"version":"v2","lint":{"use":["STANDARD"]},"breaking":{"use":["FILE"]}}` (done by D-00: inline JSON accepted); report exit codes, `buf --version` and finding counts per rule. No file is added to the repository. A-1 writes them into the spec (4A-18).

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
Changed 2026-12-16 after R-01 (file secrets are bind-mounted with the host owner and mode). Decided: option (b) of ADR-0021; the PM approved the new text of 4A-27 the same day (spec, "Approval record").
- `umask 077`; creates `secrets/` with mode 700 if absent. On every run, refuses (exit 1, message names the path) a `secrets` that is a symlink, not a directory, not owned by the caller, or whose mode is wider than 700 (any group or other bit set); it never loosens or tightens an existing directory itself.
- Refuses (exit 1, names the path) when git tracks anything at or under `secrets/`: `git -C <root> ls-files --error-unmatch -- secrets` succeeds, or `git ls-files -- secrets/` prints any line. When the root is not a git work tree (a scratch copy made by `pipeline-check.sh`), this check passes and says so in one line; 4A-31 proves the ignore rule in the real repository.
- `secrets/` is listed in both `.gitignore` and `.dockerignore` (2.9); 4A-29 (no secret value in `config` output), 4A-31 (`git check-ignore`) and 4B-04 (no secret in any image layer) prove it.
- Exactly three files, named as the compose secrets: `secrets/wb_pg_superuser_password` (bootstrap superuser; required by the `postgres` image, 2.1), `secrets/wb_owner_password`, `secrets/wb_app_password`.
- Each value: 48 lower-case hex characters from `od -An -N24 -tx1 /dev/urandom | tr -d ' \n'` (the method of `scripts/pg-test-cluster.sh`), no trailing newline, written with `printf '%s'` under `umask 077`, then an explicit `chmod 644` (uid 10001 and uid 999 must read it inside their containers; the 700 directory keeps other host users out). All three files are 644, including `wb_pg_superuser_password`: the `postgres` entrypoint reads that one as root, but on a rootless engine "root" in the container is the caller's uid mapped, and one rule for all three files is simpler to check.
- A file that exists is left byte-identical (4A-28); it is not rewritten or re-read. A file that exists and is empty, not regular, or not mode 644 is an error (exit 1, names the file; the message says how to fix the mode).
- Never prints a value. Prints one line per file: `gen-secrets: created <path>` or `gen-secrets: kept <path>`.
- No master key or audit key secret (T4-11).
- `.gitignore` gains `secrets/` (4A-31).

### 2.5 Image (`Dockerfile`; T4-1, T4-3; 4A-19, 4A-20; 4B-01 to 4B-04)

Plain syntax, no `# syntax=` line, no `RUN --mount`, no `COPY --chmod` or `--chown` (T4-1: the build must not depend on BuildKit).

```dockerfile
FROM rust:1.99.0-slim-trixie@sha256:2752b332db73fdbb7dc576f06c82ed1f312005784ef913d7e04a28f5f55dc581 AS build
ENV RUSTUP_TOOLCHAIN=1.99.0
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p wb-server \
 && install -m 0755 target/release/wb-server /wb-server

FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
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

- `RUSTUP_TOOLCHAIN` makes rustup ignore `rust-toolchain.toml`, so the build does not try to download `rustfmt` and `clippy` (the image has neither, 2.1). The image has `gcc` and `libc6-dev` for `ring`, and no `git`; the build needs neither `git` nor network beyond crates.io.
- The `rust:1.99.0-slim-trixie` tag is frozen (no rebuilds since 2026-10-09). Accepted at M1: it is the build stage only, nothing of it ships in the runtime stage; the runtime `debian:trixie-slim` digest is the one that carries OS patches and is bumped by hand (2.16).
- The runtime stage holds `wb-server` and the entrypoint only: no `cargo`, no `rustc` (4B-03), no `curl` (T4-12 (a)), no OpenSSL (T4-8). `bash`, `head` and `grep` come with Debian slim and serve the health check.
- No `HEALTHCHECK` in the image: the health check lives in `compose.yaml` (2.8), the one place 4A-21 reads.
- **Fix-wave addition (2026-12-16, security review M-1):** the runtime stage removes the setuid and setgid bits from every regular file (`find / -xdev -type f -perm /6000 -exec chmod a-s {} +`, in the same `RUN` as the entrypoint `chmod`). 4B-25 checks the result.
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

Mounted read-only at `/docker-entrypoint-initdb.d/`, executable in git; the `postgres` image runs it once, on an empty data volume, as uid 999 (`postgres`, after the `gosu` drop) over the local socket, where `pg_hba.conf` says `trust` (2.1).

- Reads `/run/secrets/wb_owner_password` and `/run/secrets/wb_app_password` as uid 999 (so the files must be readable by that uid: mode 644 of 2.4; same hex check as 2.6; exit 1 naming the secret). Uses only `POSTGRES_USER` of the image environment, which is still set during init.
- Sends SQL on stdin to `psql -v ON_ERROR_STOP=1 --username "$POSTGRES_USER" --dbname postgres -X -q`, never a password on the command line. First two statements, as `scripts/pg-test-cluster.sh` does: `set log_statement = 'none';` and `set log_min_error_statement = panic;` so a failing `CREATE ROLE ... PASSWORD` is not written to the Postgres log (4B-18).
- Statements: `create role wb_app login password '<hex>';` (no other attribute: migration 0001 refuses `SUPERUSER`, `CREATEROLE`, `CREATEDB`, `BYPASSRLS`), `create role wb_owner login password '<hex>';` (no `CREATEDB`; it does not need one), `create database wb owner wb_owner;`. `wb_app` exists before `wb-migrate` runs (`docs/p0/01` §8).
- Prints `10-wb-roles: roles wb_owner and wb_app and database wb created`, nothing else.
- **Fix-wave addition (2026-12-16; order changed 2026-12-17, security review L-1):** the script rewrites `$PGDATA/pg_hba.conf` first, before it creates the roles. So a failure later in the script never leaves a volume with the image's loose default file. Role creation still works, because the temporary init server is socket-only and the first line keeps `local` trusted. The file has exactly three lines:
  - `local all all trust` (the image's init and the in-container `psql` over the socket);
  - `host wb wb_app,wb_owner all scram-sha-256`;
  - `host all all all reject`.

  This replaces the image default. That default trusts `127.0.0.1` and accepts any role over TCP with a password. The superuser keeps socket access inside the container, but cannot log in over the network. The image writes its own `pg_hba.conf` before it runs the init scripts. It stops the temporary server after them and starts the real server, which reads the rewritten file. So the new file is in force from the first real start. Q-02 checks the effective file (manual items, section 3 Q-02), and 4B-26 checks the TCP refusal of the superuser. The R-01 confirm command C5 is unchanged: it still expects this three-line file.

### 2.8 Stack (`compose.yaml`; T4-1, T4-2, T4-11, T4-12; 4A-19, 4A-21, 4A-23 to 4A-26)

Names are the contract; the YAML layout is the engineer's.

- Top level `name: wb` (so the operator's containers are `wb-*`; the checks override it with `-p`, 2.17).
- Services:
  - `postgres`: `image: postgres:17.12-trixie@sha256:2c8b5bd9fc09bfde001dd6a6f7cd19294a20be098d555b64c945a1de8a233a49` (new pin of 2.1, fix wave); `environment: POSTGRES_PASSWORD_FILE: /run/secrets/wb_pg_superuser_password`; secrets `wb_pg_superuser_password`, `wb_owner_password`, `wb_app_password` (short syntax: Compose ignores `uid`, `gid` and `mode` for file secrets, 2.1, so they are not written; readability comes from the file mode of 2.4); volumes `wb-pg-data:/var/lib/postgresql/data` and `./deploy/postgres-init:/docker-entrypoint-initdb.d:ro`; no `ports`; health check `["CMD", "pg_isready", "-h", "127.0.0.1", "-p", "5432", "-U", "postgres", "-d", "wb"]` (TCP, so it is not healthy during the image's socket-only init phase), interval 5 s, timeout 3 s, retries 20; `restart: unless-stopped`. **Fix-wave change (2026-12-16):** the check uses `-U wb_app -d wb`, not `-U postgres`. With the rewritten `pg_hba.conf` of 2.7, a TCP connection as `postgres` is rejected, so every probe would log a FATAL. `pg_isready` sends no password, so the probe proves only that the server accepts TCP connections. It does not log in, and the probe holds no secret. Q-02 checks that the Postgres log shows no repeated FATAL from the probe.
  - `wb-migrate`: `image: wb-server:${WB_IMAGE_TAG:-dev}`; `pull_policy: never`; `command: ["migrate"]`; secret `wb_owner_password` only (short syntax); `depends_on: postgres: condition: service_healthy`; `restart: "no"`; no `environment` entry holding a URL.
  - `wb-server`: `build: { context: . }`; `image: wb-server:${WB_IMAGE_TAG:-dev}`; `command: ["serve"]`; `environment`: `WB_PUBLIC_URL: ${WB_PUBLIC_URL:?set WB_PUBLIC_URL in .env}`, `WB_HTTP_ADDR: 0.0.0.0:8080`, `WB_LOG_FORMAT: json`; secret `wb_app_password` only (short syntax); `ports: ["127.0.0.1:${WB_HOST_PORT:-8080}:8080"]`; `depends_on: postgres: condition: service_healthy` and `wb-migrate: condition: service_completed_successfully`; health check (4A-21, T4-12 (a)): `["CMD", "bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/8080 && printf 'GET /readyz HTTP/1.1\\r\\nHost: 127.0.0.1:8080\\r\\nConnection: close\\r\\n\\r\\n' >&3 && head -n 1 <&3 | grep -q ' 200 '"]`, interval 5 s, timeout 3 s, retries 5, start period 10 s; `restart: unless-stopped`.
- The probe's `Host: 127.0.0.1:8080` is accepted because the Host rule always accepts `127.0.0.1:<listen port>` next to the public authority (`EdgeRules::new` in `crates/wb-server/src/api/middleware.rs`). So hosted mode (4B-09) needs no special probe.
- Top-level `secrets`: `wb_pg_superuser_password: { file: ./secrets/wb_pg_superuser_password }`, the same form for `wb_owner_password` and `wb_app_password`. No `environment` secret source (option (e) of ADR-0021, not chosen).
- What each container can read: `postgres` all three (one service, uid 999 and root); `wb-migrate` only the owner password; `wb-server` only the app password (4A-25, 4B-23). Mode 644 widens reading inside a container to any uid of that container, not to other containers: each secret is bind-mounted only into the services that list it.
- **Fix-wave addition (2026-12-16, security review M-1; 4A-33):** `wb-server` and `wb-migrate` each have `security_opt: ["no-new-privileges:true"]`, `cap_drop: ["ALL"]` and `read_only: true`. No service has `cap_add` or `privileged`. `postgres` keeps its defaults: the image needs root and its capabilities to `chown` the data directory and drop to uid 999 with `gosu`. If a service fails with `EROFS`, the fix is `tmpfs: ["/tmp"]` on that service, never `read_only: false` (Q-02 manual item).
- Compose binary on the Mac: the Colima VM engine has no `docker compose` plugin; only the standalone `docker-compose` 5.8.1 works (D-09). `COMPOSE` is therefore `docker-compose` on the Mac and `docker compose` on the hosted runner (2.17).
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

`.dockerignore` patterns (4A-22): `.git`, `target`, `secrets`, `.env`, `.env.*`, `!.env.example`, `**/node_modules`, `**/.DS_Store`, `spikes`, `private`. `.env.example` stays in the context. **Fix-wave change (2026-12-16):** `secrets`, `.env` and `.env.*` are written with `**/` (`**/secrets`, `**/.env`, `**/.env.*`), and the exception is `!**/.env.example` plus `!.env.example`. So a nested copy is excluded too. `.git` and `target` stay root patterns. 4A-22 and 4B-04 use nested canaries (a file at the root and one in a subdirectory).

`.gitignore`: add `secrets/`. Existing lines stay (`.env`, `.env.*`, `!.env.example` already there).

### 2.10 Dependency policy (`deny.toml`; PM-7 (a), T4-8; 4A-01 to 4A-05)

The policy is the contract; the key names are those of cargo-deny 0.22.3 (2.1): `[licenses]` `allow`, `exceptions`, `private = { ignore = true }`, `confidence-threshold` left at its default 0.8; `[advisories]` `yanked = "deny"`, `unsound = "all"`, `unmaintained = "workspace"` (default), `ignore = [{ id, reason }]`; `[bans]` `multiple-versions = "warn"`, `allow-wildcard-paths = true`, `deny = [{ crate = "openssl" }, { crate = "openssl-sys" }, { crate = "native-tls" }]`; `[sources]` `unknown-registry = "deny"`, `unknown-git = "deny"`, `allow-git = []`. None of the removed keys (`unlicensed`, `deny` in `[licenses]`, `copyleft`, `default`, `vulnerability`, `notice`, `severity-threshold`) appears; they now error.

"Blocking" of T4-8 is read as: every vulnerability (always an error in 0.22) and every unsound advisory in the whole tree fail; unmaintained advisories fail for workspace crates only. An unmaintained transitive crate is a maintenance signal, not a fault, and failing on it would turn the weekly run red with no action available inside this repository. The security-reviewer reads this choice.

- Licences: allow exactly `MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `Unicode-3.0`, `CC0-1.0`. Everything else is refused, including GPL, AGPL, LGPL, SSPL, MPL-2.0 and a missing licence. Per-crate exceptions only, each entry with crate name, licence and a comment holding the reason and the PM's reply string `WB-004 PM-7 exception: <crate> <licence>` and its date. The list starts empty; entries come only from the PM's answers to the D-00 list.
- Workspace members with `publish = false` (all of `crates/*`; they declare no `license`) are ignored as private crates by the cargo-deny setting for that, not listed as exceptions. Consequence for 4A-02: the scratch crate must not be `publish = false`, or the check would pass vacuously.
- Advisories: blocking; yanked crates denied; `ignore` starts empty; every later entry carries the advisory id and a reason in its comment (T4-8).
- Bans: `openssl`, `openssl-sys` and `native-tls` denied; duplicate versions warn; wildcards at the default `warn`, with `allow-wildcard-paths = true` because workspace path dependencies have no version.
- Sources: unknown registries and unknown git sources denied; the only allowed registry is crates.io; no allowed git source.
- `cargo deny` runs with `--locked` (4A-01, 4A-03, 4A-04), so it never rewrites `Cargo.lock`. Options go before the subcommand: `cargo deny --locked check licenses`.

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
- Fail, never skip: a missing tool exits 1 with `check-extra: <tool> not found; install: <command>` (for `msrv`: `rustup toolchain install 1.88.0 --profile minimal`; for `deny`: `brew install cargo-deny` on macOS, `cargo install --locked cargo-deny@0.22.3` on Linux).
- Pinned lint versions: the script holds `actionlint_version=1.7.12` and `shellcheck_version=0.12.0` at its top and, in `workflow-lint`, compares them with `actionlint -version` and `shellcheck --version`; a mismatch exits 1 naming both versions. So the Mac (Homebrew) and the hosted job (release tarballs, 2.12) cannot lint with different versions unnoticed; a Homebrew upgrade on the Mac shows as a failure, and the bump is one line here plus the two tarball pins.
- `deny` runs `cargo deny --locked check licenses`, then `... check advisories`, then `... check bans sources` (options before the subcommand; `--config` is not needed, `deny.toml` is at the root).
- `release` compares the full `git status --porcelain` output taken before and after the build; any difference exits 1 and prints the diff (4A-10). "Clean checkout" in 4A-09 and 4A-10 means this precondition, not a fresh clone: the working tree may hold uncommitted WB-004 files, and the build must not change it.
- `scripts/check.sh` is not touched by this script and does not call it (T4-13 (a)). The script sets nothing in the environment for later steps and deletes nothing; cleaning target directories is the runner's job (section 1.1).
- `msrv` and `deny` read the committed `Cargo.lock`; `--locked` makes a needed change an error.
- **Fix-wave changes (2026-12-16):**
  - `deny` pins cargo-deny 0.22.3: the script compares `cargo deny --version` the same way as the lint versions.
  - `msrv` builds into `${CARGO_TARGET_DIR:-target}/msrv`, so the hosted `/mnt` target directory and the local default both work.
  - `workflow-lint` runs actionlint on `.github/workflows/*.yml` and `*.yaml`.

### 2.12 Workflow (`.github/workflows/ci.yml`; T4-5, T4-6, T4-7, ADR-0022; 4A-11 to 4A-16, 4A-32)

One file. Layout rule so the part A check can read it with `awk` (2.14): jobs are keys at two-space indent under `jobs:`; each step's `run:` is either one line or a `|` block.

- `name: ci`. Triggers: `pull_request`, `push` to `main`, `schedule` weekly (`cron: '0 5 * * 1'`). No `pull_request_target`, no `workflow_run`, no `secrets.` anywhere (4A-16).
- `permissions: contents: read` at the top level; no job has a `permissions` key (4A-15).
- `concurrency: { group: ci-${{ github.ref }}, cancel-in-progress: true }`.
- Top-level `env:` `CARGO_PROFILE_DEV_DEBUG: "0"` and `CARGO_PROFILE_TEST_DEBUG: "0"` (lean builds, approved 2026-12-16), so local and hosted runs use the same settings.
- Runner disk (R-01 follow-up): GitHub publishes 14 GB of SSD for `ubuntu-24.04` and `macos-26`, so a 10 to 20 GB build may not fit. Every job's first step after checkout is `df -h / /mnt 2>/dev/null || df -h /` (logs the real numbers). On Linux jobs that build (`msrv`, `release`, `deny`), set `CARGO_TARGET_DIR=/mnt/wb-target` only if that step shows `/mnt` larger and writable; the `linux` job container and `compose` use the runner's Docker storage. Unproven until part C (4C-01, 4C-04, 4C-06, 4C-07); a job that runs out of space is a part C finding, not a reason to drop a gate.
- Every `uses:` is `actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1` with `with: { persist-credentials: false }`. No other action (4A-14, T4-7).
- Every job has `timeout-minutes` (60 for `linux`, `macos`, `compose`; 30 for the others).
- Runner labels: `ubuntu-24.04` (x86_64) for every Linux job, `macos-26` (arm64) for `macos`. Not `ubuntu-26.04` (unknown to actionlint 1.7.12, so 4A-11 would fail) and not `-latest`. If `macos-26` is unavailable when part C starts, `macos-15` is the fallback (both known to actionlint).
- The `linux` job sets `defaults: { run: { shell: bash } }`: steps of a job with `container:` run in `sh` otherwise.
- Toolchain step `TC` (no action; the runner images carry `rustup` 1.29.3, which deprecated implicit component installs): `rustup toolchain install 1.99.0 --profile minimal --component rustfmt,clippy`. Run in `macos`, `release` and `deny` (`cargo deny` runs `cargo metadata` under `rust-toolchain.toml`) before their script; `linux` gets the components from `scripts/ci-linux-setup.sh` (2.13). `msrv` builds with `+1.88.0` and needs no 1.99.0 components.
- Jobs:

| Job | `runs-on` | Steps after checkout (`run:` lines) |
|---|---|---|
| `linux` | `ubuntu-24.04`, with `container: { image: "rust:1.99.0-slim-trixie@sha256:2752b332db73fdbb7dc576f06c82ed1f312005784ef913d7e04a28f5f55dc581" }` (the Dockerfile build-stage digest) | `scripts/ci-linux-setup.sh`; then the Linux check command of 2.13 |
| `macos` | `macos-26` | `TC`; `brew install postgresql@17` (the image has no PostgreSQL); then `export WB_PG_BIN="$(brew --prefix postgresql@17)/bin"`, `scripts/pg-test-cluster.sh start`, `eval "$(scripts/pg-test-cluster.sh env)"`, `scripts/check.sh` in one `run:` block |
| `msrv` | `ubuntu-24.04` | `rustup toolchain install 1.88.0 --profile minimal`; `scripts/check-extra.sh msrv` |
| `deny` | `ubuntu-24.04` | `TC`; `cargo install --locked cargo-deny@0.22.3`; `scripts/check-extra.sh deny` |
| `release` | `ubuntu-24.04` | `TC`; `scripts/check-extra.sh release` |
| `compose` | `ubuntu-24.04` | `scripts/stack-check.sh preflight`; `scripts/stack-check.sh image`; `scripts/stack-check.sh stack` (covers 4C-07's 4B-05, 4B-07, 4B-14, 4B-15; the runner has Docker Compose 2.38.2, so `COMPOSE` is `docker compose` there) |
| `workflow-lint` | `ubuntu-24.04` | download `<PIN:actionlint-tar>` and `<PIN:shellcheck-tar>` with `curl -fsSL`, check each against its pinned SHA-256 with `sha256sum -c`, unpack into `$RUNNER_TEMP/bin`, `echo "$RUNNER_TEMP/bin" >> "$GITHUB_PATH"`; `scripts/check-extra.sh workflow-lint` |

- `workflow-lint` does not use the runner's apt `shellcheck` 0.9.0 nor `go install` (`go` on `PATH` is unverified): it fetches the same versions the Mac has, by SHA-256, and `check-extra.sh` refuses any other version (2.11). The tarball pins are in 2.1 (R-01 follow-up); D-04 runs C17 before writing them.
- The `linux` and `macos` jobs run exactly `scripts/check.sh` (4A-13); `msrv`, `deny`, `release` and `workflow-lint` each call `scripts/check-extra.sh` (4A-32). Rust comes from `rustup` and `rust-toolchain.toml`, not from an action.
- The `linux` job's container has no `git`, so `actions/checkout` falls back to a REST download and the tree has no `.git` (part C proves it works there). Nothing in `scripts/` calls `git` except `check-extra.sh release`, which runs in its own job on the runner, not in the container.
- Postgres in CI is the cluster script on both systems (T4-6); no `services:` key.
- No JS job: WB-005 adds Node and browsers to the `linux` and `macos` setup (section 7).

### 2.13 Linux setup (`scripts/ci-linux-setup.sh`; T4-6; 4B-20, 4C-01)

Runs as root inside a container of the pinned rust image, from the repository root. No argument (exit 2 otherwise).

1. Refuses to run unless uid is 0 and `/etc/debian_version` exists (exit 1, message names the reason).
2. Writes `/etc/postgresql-common/createcluster.d/wb.conf` with `create_main_cluster = false` (creating the directory if needed), so the package install creates no `17/main` cluster (C15 shows whether the postinst would); then `apt-get update` and `apt-get install -y --no-install-recommends postgresql-17 postgresql-client-17`; then checks that `/usr/lib/postgresql/17/bin/postgres`, `initdb`, `pg_ctl` and `psql` exist.
3. Creates user `wb` (uid 1000 unless taken, home `/home/wb`) if absent, and `chown -R wb:wb` the repository directory.
4. As `wb`: `runuser -u wb -- env HOME=/home/wb rustup component add --toolchain 1.99.0 rustfmt clippy` (the image is `--profile minimal` and has neither; `rust-toolchain.toml` needs both). Run as `wb`, not root, so the new files under the world-writable `RUSTUP_HOME` stay writable for `wb`.
5. Prints `ci-linux-setup: done`.

The Linux check command, the same string in the `linux` job and in `stack-check.sh linux`:
```
runuser -u wb -- env HOME=/home/wb WB_PG_BIN=/usr/lib/postgresql/17/bin bash -c 'scripts/pg-test-cluster.sh start && eval "$(scripts/pg-test-cluster.sh env)" && scripts/check.sh'
```
Postgres refuses to run as root, so `scripts/check.sh` runs as `wb` (4B-20 "a non-root user"). `CARGO_HOME` (`/usr/local/cargo`) and `RUSTUP_HOME` (`/usr/local/rustup`) of the rust image are `chmod -R a+w` (2.1, C3 confirms); if C3 shows otherwise, the setup script makes them writable for `wb` and says so in its output. The image has no `git`: `scripts/check.sh` must not need it (the WB-003 tests ran without a `.git` check; Q-02 reports any test that fails for lack of `git` as a finding, and the fix is `git` in step 2, not a test change).

### 2.14 Part A checks (`scripts/pipeline-check.sh`)

```
scripts/pipeline-check.sh static    4A-01..06 (deny via check-extra), 4A-11..17, 4A-19..33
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
  - 4A-27, 4A-28: in scratch, run the generator, check the directory (owner the caller, mode 700) and three files, file mode 644, 48 hex each (at least 32), pairwise different; record `shasum -a 256`, run again, compare. Negative cases (per case): a `secrets/` with mode 755, and a scratch git repository in which `secrets/` holds a tracked file; each makes the generator exit non-zero and name the path.
  - 4A-30: no CR byte in the files of section 2.3, `docs/specs/WB-004.md`, this file, `docs/adr/0021-*.md`, `docs/adr/0022-*.md`, `docs/p0/00-gaps.md`, `docs/p0/10-implementation-plan-acceptance-tests.md`.
  - 4A-31: `git check-ignore -q` for each of the three secret paths, in the real repository (the files need not exist).
- 4A-18 is not in the script (a discovery record, A-1).
- **Fix-wave changes (2026-12-16).** `static` now prints 54 result lines, counting the per-case lines (EM report).
  - 4A-33 is new. It reads the rendered `config --format json` per service (`security_opt`, `cap_drop`, `read_only`), and checks that no service has `cap_add` or `privileged`.
  - 4A-05 sets `CARGO_HOME` inside the case directory, so the probe never touches `~/.cargo`.
  - The deny negative cases require the cargo-deny diagnostic code in the output, not only a non-zero exit.
  - 4A-13 and 4A-32 tie each script call to its job, including the subcommand. For example, `msrv` must call `check-extra.sh msrv`.
  - 4A-22 uses nested canaries.
  - 4A-30 takes its file list from `git ls-files -co --exclude-standard` over the WB-004 paths (`deny.toml`, `Dockerfile`, `.dockerignore`, `.gitignore`, `compose.yaml`, `.env.example`, `deploy`, `.github`, `scripts`, and the WB-004 docs), not from a fixed list of files.
- **Known limits of the part A checks.** They were accepted in review and are recorded here:
  - 4A-13 still passes when `scripts/check.sh` appears only inside a quoted string, such as `echo "... || scripts/check.sh"`, because it reads `run:` lines, not shell syntax. The code-reviewer reads `ci.yml`.
  - The 4A-30 list now includes WB-005 files under `scripts/` and elsewhere in the tree. A CR byte in a WB-005 file fails 4A-30. That is correct for the repository, but the failure belongs to WB-005.

### 2.15 Part B checks (`scripts/stack-check.sh`)

```
scripts/stack-check.sh preflight   engine and disk (no criterion; prints and gates)
scripts/stack-check.sh image       4B-01, 4B-03, 4B-04, 7B-07..09   (7 result lines since WB-007 part B)
scripts/stack-check.sh stack       4B-02, 4B-05..19, 4B-21..26   (4B-02 needs the running stack; 31 result lines since WB-007 part B added 7B-10..16; 4B-11 and 4B-16 print two each; 24 before that)
scripts/stack-check.sh linux       4B-20
```

- Output and exit codes as 2.14 (`PASS 4B-nn`, `FAIL 4B-nn: <reason>`, summary, 0, 1, 2). Fail, never skip.
- Every subcommand except `preflight` works in a scratch copy (2.14), so the build context and the secrets are the scratch's, never the working tree's. For `stack-check.sh` the scratch root is `$HOME/.wb-check/<pid>` (directory `$HOME/.wb-check` mode 700, created if absent, the `<pid>` subdirectory removed by the `EXIT` trap), not `$TMPDIR`: Compose's file secrets and `./deploy/postgres-init` are bind mounts that the daemon resolves inside the Colima VM, which mounts `$HOME` (2.1, C10) and not macOS `/var/folders`. `image` and `linux` stream their content and are not affected, but use the same root for one rule. On a hosted runner `$HOME` is local to the daemon, so the same path works.
- Names (2.17): project `wb-check-<pid>`, image `wb-server:check-<pid>` (through `WB_IMAGE_TAG`), Linux container `wb-check-linux-<pid>`. An `EXIT` trap runs `COMPOSE -p wb-check-<pid> down -v --remove-orphans`, removes the container `wb-check-linux-<pid>` and the image `wb-server:check-<pid>` (by those exact names), and deletes the scratch directory.
- Host port: the first free port in 18080 to 18999 (a port is free if `bash -c 'exec 3<>/dev/tcp/127.0.0.1/<p>'` fails). `.env` in scratch: `WB_HOST_PORT=<port>`, `WB_PUBLIC_URL=http://127.0.0.1:<port>`. 4B-09 uses `WB_PUBLIC_URL=https://wb.example.test` in a second `up` of the same project.
- `preflight`: prints `docker context show`, `colima status` (if `colima` exists), `docker version --format '{{.Server.Version}}'`, `docker system df`, `df -h ~`, `du -sh ~/.colima` and, when the context is `colima`, `colima ssh -- df -h /var/lib/docker`; exits 1 if the engine is unreachable (message names the context), if free space on the home volume is below `WB_DISK_GATE_GB` (default 10), or if free space inside the VM is below `WB_VM_DISK_GATE_GB` (default 10; 14 before `linux`, section 1.1). `image` and `linux` call the same gate themselves before building. On a non-Colima engine (the hosted `compose` job) the VM gate reads `df` of the Docker root instead. It never starts or stops Colima.
- `image`: `docker build -t wb-server:check-<pid> <scratch>` (4B-01 then `docker run --rm wb-server:check-<pid> --version`); 4B-03 runs `command -v cargo` and `rustc` through `bash -c` with `--entrypoint bash`; 4B-04 writes canary values into scratch `secrets/` and `.env` before the build, then searches every layer of `docker save` (unpacked into scratch) for the canaries and for the paths `secrets/`, `.env`, `.git/`.
- `stack`: `COMPOSE -p wb-check-<pid> up -d --build`, then polls `docker inspect` health of `postgres` and `wb-server` up to 120 s (4B-05; no reliance on `up --wait`). 4B-02 reads the `Uid:` line of `/proc/1/status` inside the running `wb-server`. Requests from the host use `curl` with `--resolve`-free plain URLs on `127.0.0.1:<port>`. `psql` runs inside the `postgres` container through `exec -T postgres psql -U postgres -d wb` (bootstrap superuser over the socket; 4B-11, 4B-12, 4B-21) and `-U wb_app` (4B-13, expects SQLSTATE 42501 with `-v VERBOSITY=verbose` or `\set VERBOSITY verbose`). 4B-14 runs the documented command of 2.16 with a generated 24-character password on stdin. 4B-15 checks the `Set-Cookie` attributes. 4B-16 stops `postgres` and checks `/healthz` 200 and `/readyz` 503 with `database` in the body. 4B-17 and 4B-22 run `down` (no `-v`) and `up -d`. 4B-18 searches `COMPOSE logs --no-color` of every service and `docker inspect` of every container of the project for every seed (three secrets, the admin password, the session cookie value). 4B-23 tests `/run/secrets/wb_owner_password` inside `wb-server`. 4B-24 lists `docker exec <wb-server> env` and the `docker inspect` `Config.Env`. 4B-19 runs `down -v` and then lists containers, networks and volumes with the label `com.docker.compose.project=wb-check-<pid>`; none may remain. The `EXIT` trap still runs after 4B-19.
- `linux`: streams the scratch copy (`tar -C <scratch> -cf - .`) into `docker run -i --name wb-check-linux-<pid> -e CARGO_PROFILE_DEV_DEBUG -e CARGO_PROFILE_TEST_DEBUG -e CARGO_BUILD_JOBS rust:1.99.0-slim-trixie@sha256:2752b332db73fdbb7dc576f06c82ed1f312005784ef913d7e04a28f5f55dc581 bash -c 'mkdir -p /work && tar -x -C /work && cd /work && scripts/ci-linux-setup.sh && <Linux check command of 2.13>'`, captures the output, and passes 4B-20 when the exit code is 0, the summary shows `3A 33/33`, `3B 27/27`, `3C 8/8` (no fewer) and every CI group line has a passing test. No bind mount: the host `target/` never reaches the container. `CARGO_BUILD_JOBS` may be set to limit memory in the 6 GiB VM (R-7).
- **Fix-wave changes (2026-12-16):**
  - 4B-25 runs in `stack`. A container `wb-check-<pid>-setuid` of the built image runs as `0:0` with `--entrypoint bash` and `find / -xdev -type f -perm /6000`, and expects no output. The control is that the same `find` reaches `/usr/local/bin/wb-server`.
  - 4B-26 runs in `stack` (added 2026-12-17, security review M-2). The control comes first: `wb_app` connects over TCP to `wb` with its password, and `select 1` must return 1. Then `postgres` connects over TCP to `postgres` with the superuser password. It must fail with `no pg_hba.conf entry` or `pg_hba.conf rejects connection`. Any other failure, or a success, is `FAIL`.
  - 4B-04 uses nested canaries, at the root and in a subdirectory.
  - 4B-05 and 4B-17 share one 120 s deadline per `up`. They no longer get 120 s each.
  - `COMPOSE` on the Mac is `docker-compose`: the VM engine has no `docker compose` plugin (D-09).

### 2.16 Operator note and data notice

`deploy/README.md` (D-07), plain prose for an operator:
- Prerequisites: a container engine and compose (`docker compose` or `docker-compose`).
- Start: `scripts/gen-secrets.sh`, `cp .env.example .env`, edit `WB_PUBLIC_URL` and `WB_HOST_PORT` together, `<COMPOSE> up -d --build`. Hosted: `WB_PUBLIC_URL=https://...` behind an edge proxy the operator runs (not in compose).
- The documented admin command (4B-14): `<COMPOSE> exec -T wb-server wb-entrypoint admin create --email <email> --display-name <name> < <password file>` (password as one line; on a terminal, without `-T` and without the redirect, it prompts twice).
- Secrets live in `./secrets` (directory mode 700 owned by the operator, files mode 644 so the non-root container users can read them; git-ignored; never regenerate on an initialised volume). The note says plainly: the directory mode is what protects the files on the host, so never copy the files out of `secrets/` and never loosen the mode of `secrets/` (the generator refuses to run if it is not 700). How to rotate is out of scope at M1 and is said so.
- Security consequence of the file layout, in plain words (R-1b; ADR-0021): on the server the secret files are protected only by the mode of `secrets/` (700), not per file, so a copy made outside it is readable by other users of the machine; inside a container every process can read the secrets mounted there, and each container mounts only the secret it needs.
- Rootless engines (rootless Docker, Podman) are not tested and not claimed.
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
- Status: done 2026-12-16; folded into 2.1, 2.2, 2.4, 2.5, 2.7, 2.8, 2.10 to 2.13, D-09 and ADR-0021, ADR-0022. Follow-up open: the two tarball pins of 2.12.
- Covers: inputs for D-00 to D-08.

**D-00 Disk baseline, tool installs, early probes**
- Owner: devops-engineer. Tier: standard. securityReview: false.
- Files: none in the repository. Writes only under `/opt/homebrew`, `~/.cargo`, `~/.rustup`, `~/.docker/cli-plugins/`, the advisory database cache, the session scratchpad and the repository's git-ignored `target/`.
- Do: 2.2 in order: report sizes, `cargo clean`, install the six tools (PM-9 (a): nothing else, no `sudo`), report versions and locations, then the three probes one at a time, deleting `target/msrv` after the first. Report the licence list in the form "crate version: licence expression (pulled by <crate>)".
- Covers: preconditions of 4A-01 to 4A-05, 4A-07, 4A-08, 4A-11, 4A-12, 4A-17, 4A-18; first data for the PM-7 exception round and the MSRV risk row.
- Status (2026-12-16, devops report via the EM): installed actionlint 1.7.12, shellcheck 0.12.0, buf 1.76.0, cargo-deny 0.22.3 (Homebrew bottle), docker-buildx 0.39.1 (the symlink `~/.docker/cli-plugins/docker-buildx` replaced a dangling link left by an earlier Docker Desktop), Rust 1.88.0 minimal; `/usr/bin/jq` is jq-1.7.1-apple (C16 done). Licences: zero exceptions needed; every licence outside the list is one OR-alternative of an allowed one (for example `r-efi` offers an LGPL alternative that is not used); `wb-*` ignored as private; "no ring/openssl in graph" (EM's words; so no licence clarification for `ring` is needed and the `openssl` ban has nothing to catch today). Bans: 8 duplicate-version warnings (`base64`, `getrandom`, `hashbrown`, `itertools`, `prettyplease`, `syn`, `wasi`, `windows-sys`); sources and advisories: 0 findings. `buf`: see the 4A-18 record in the spec. MSRV probe: **not run**, the disk gate failed (14 GiB free); `cargo metadata` shows the highest declared `rust-version` among 219 packages is 1.88 (`sha2` 0.11.3, the `tonic` family, `time` 0.3.55, the `wb-*` crates), which suggests but does not prove that 4A-07 passes. The EM reruns it now (2026-12-16) with the lean variables and the 9 GB gate, as an early-warning probe only; it is not the 4A-07 proof, which is `pipeline-check.sh msrv` in W2 (section 1.2). Not yet reported: C8, C9, C11, C12 of 2.1 (the EM relays them to D-09 or runs them).

**D-01 Dependency policy and data notice**
- Owner: devops-engineer. Tier: standard. securityReview: true (supply chain, licence policy).
- Files: `deny.toml`, `deploy/data-licences.md`.
- Do: 2.10 and the data notice of 2.16. Exceptions only from the PM's answers, each with the reply string and date; none invented.
- Covers: 4A-01 to 4A-06.

**D-02 Image, entrypoint, Postgres init**
- Owner: devops-engineer. Tier: critical. securityReview: true (secrets, non-root image, process start).
- Files: `Dockerfile`, `.dockerignore`, `deploy/wb-entrypoint.sh`, `deploy/postgres-init/10-wb-roles.sh`.
- Do: 2.5, 2.6, 2.7, the `.dockerignore` of 2.9. Pins from R-01. Shellcheck clean.
- Covers: 4A-19 (Dockerfile half), 4A-20, 4A-22; 4B-01 to 4B-04, 4B-11, 4B-13, 4B-14, 4B-18 (no password in Postgres logs), 4B-23, 4B-24, 4B-25 (setuid strip, fix wave).

**D-03 Compose, secrets, env files**
- Owner: devops-engineer. Tier: critical. securityReview: true (secret flow, published ports).
- Files: `compose.yaml`, `.env.example`, `.gitignore`, `scripts/gen-secrets.sh`.
- Do: 2.4, 2.8, 2.9. Prove `docker-compose config --quiet` on a scratch copy with generated secrets (no engine needed; report if it does need one).
- Covers: 4A-19 (compose half), 4A-21, 4A-23 to 4A-29, 4A-31, 4A-33 (hardening, fix wave); 4B-05 to 4B-10, 4B-12, 4B-15 to 4B-17, 4B-19, 4B-21, 4B-22.

**D-04 Workflow, Linux setup, second check script**
- Owner: devops-engineer. Tier: standard. securityReview: true (CI, supply chain).
- Files: `.github/workflows/ci.yml`, `scripts/ci-linux-setup.sh`, `scripts/check-extra.sh`.
- Do: 2.11, 2.12, 2.13. `actionlint` and `shellcheck` clean. The Linux check command of 2.13 is written once in `ci.yml`; D-06 copies the same string (the EM compares them at merge).
- Covers: 4A-07, 4A-09 to 4A-11, 4A-13 to 4A-17 (workflow side), 4A-32; 4C-01 to 4C-09 (definitions).

**D-05 Part A check script**
- Owner: devops-engineer. Tier: standard. securityReview: true (CI guard).
- Files: `scripts/pipeline-check.sh`.
- Do: 2.14. Each check proves its negative case where the criterion has one (4A-02, 4A-05, 4A-08, 4A-12). Report before W2 whether the 4A-05 registry case is feasible offline.
- Covers: 4A-01 to 4A-17, 4A-19 to 4A-33 (the script); 4A-18 is A-1.

**D-06 Part B check script**
- Owner: devops-engineer. Tier: critical. securityReview: true (engine actions on the PM's machine, secret seeds).
- Files: `scripts/stack-check.sh`.
- Do: 2.15 and 2.17. Written and shellchecked in W1; first run in W3. Only names `wb-*`; cleanup by exact name or project label.
- Covers: 4B-01 to 4B-26 (the script).

**D-07 Operator note**
- Owner: devops-engineer. Tier: mechanical. securityReview: false.
- Files: `deploy/README.md`.
- Do: 2.16, including the R-1b security paragraph word for word in meaning (secret files protected by the 700 directory only; every process of a container reads the secrets mounted there). The admin command is copied byte-for-byte into `stack-check.sh` by D-06 (the EM compares).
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
- Covers: 4A-01 to 4A-17, 4A-19 to 4A-33 (proof runs).
- Status: done 2026-12-16 for 4A-01 to 4A-32, all PASS (EM report), including 4A-03 (advisories) under the real `deny.toml`. The EM report does not show a Q-01 rerun of `static` after the fix wave, so 4A-33 and the changed checks (4A-05, 4A-13, 4A-22, 4A-30, 4A-32, the deny cases) are not yet proven by Q-01. Q-01 reruns `pipeline-check.sh static` and expects 54/54 before the part A acceptance request.

**A-1 4A-18 evaluation record**
- Owner: solution-architect. Tier: standard. securityReview: false.
- Files: `docs/specs/WB-004.md` (section "Evaluation records" only).
- Do: write D-00's `buf` numbers and the keep, add or replace recommendation (T4-9 default: keep the descriptor tests).
- Covers: 4A-18.
- Status: done 2026-12-16 in the spec's "Evaluation records" (decision: keep the descriptor tests as CI-05 at M1; the `buf` adoption form with a known-findings rule is recorded for when `buf` is added).

**D-09 Engine preflight and secret-mode probe (W0)**
- Owner: devops-engineer. Tier: critical. securityReview: true (engine actions, secret readability).
- Files: none in the repository (probe files live under `$HOME/.wb-check/probe-<pid>` for the Colima-share and compose runs, because the VM mounts `$HOME` and not the session scratchpad under `/private/tmp`, and under the VM's own `/tmp/wb-check-probe` for the Linux-semantics run; all deleted after).
- Do: 2.17. Report `docker context show`, `colima status` (start under PM-8 (a) if stopped), `docker system df`, `colima ssh -- df -h /var/lib/docker`, `df -h ~`, `du -sh ~/.colima`. First, before any pull or run: C8, C9 (buildx plugin found through the symlink), C11 (`brew info` bottle keys; the dry run now only reports, the tools are installed), C12 (`cargo deny` flag placement), all skipped by D-00; then C1, C2, C4 (`docker buildx imagetools inspect` of the three images; each `Digest:` must equal its pin in 2.1, otherwise stop and report, pull nothing); then C3, C5, C7, C10, C15. Then the R-1 probe of the approved layout (option (b), PM 2026-12-16), with no image build: a parent directory `secrets/` with mode 700, holding one throwaway hex file with mode 644 (the approved case) and one with mode 600 (the negative case), each bind-mounted alone as a file into the container and read as uid 10001 (pinned `debian` image) and as uid 999 (pinned `postgres` image). Expected in every location: the 644 file is readable for both uids, the 600 file is unreadable for both. Compose ignores `uid`, `gid` and `mode` for file secrets (verified), so this plain bind mount is what Compose does.
  - Linux-semantics run (the one that counts): inside the VM, on the VM's own disk and not on the virtiofs share of `$HOME` (check with `colima ssh -- findmnt -T <dir>`; the file system must not be `virtiofs`), create `/tmp/wb-check-probe/secrets/` owned by the VM login user with mode 700, and in it a throwaway hex file with mode 600 and a copy with mode 644. For each file, run from the Mac `docker run --rm --name wb-check-probe --user 10001:10001 -v /tmp/wb-check-probe/secrets/<file>:/run/secrets/probe:ro debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 sh -c 'test -r /run/secrets/probe && echo readable || echo unreadable'` (the daemon resolves the path inside the VM), and the same with `--user 999:999` and the pinned `postgres` image. Expected: 600 unreadable, 644 readable, for both uids. Report each result, never a value. This is the same kind of mount Compose makes for a file secret (`create.go`), on a Linux kernel and file system, so it stands in for a plain Linux host. Then `colima ssh -- rm -rf /tmp/wb-check-probe` (a path in the VM outside `wb-*` naming, created and removed by this task only; the EM is told).
  - Real-location run: the same layout under `$HOME/.wb-check/probe-<pid>/secrets/` (mode 700 parent, the place where the stack of part B runs, on the virtiofs share), same commands. The 644 case must read for both uids, or part B cannot work on this Mac. The 600 case is recorded: virtiofs may report the asking uid as owner and print `readable`, so a readable 600 here is not a failure and proves nothing for Linux.
  - Compose run: a one-file scratch project `-p wb-check-probe` under `$HOME/.wb-check/probe-<pid>` (the Colima share), one service per image with the short-syntax secret of 2.8 and mode-644 files in a 700 directory, plus C7 (build then `pull_policy: never`); `up --abort-on-container-exit`, then `down -v`.
  Then remove `wb-check-probe` containers and the project by name. Keep the pulled `debian` and `postgres` images (W3 reuses them). Stop Colima only if this task started it and the EM does not want it kept for W1.
- Result rule: pass when the Linux-semantics run gives 644 readable and 600 unreadable for both uids, and the real-location and compose runs give 644 readable for both uids. Any other result stops D-02 and D-03 and goes to the EM and architect.
- What D-09 proves: the host-file-mode rule on a Linux kernel and file system (inside the Colima VM), and the Compose wiring on Colima. What only 4C-07 proves: the whole stack on a plain Linux host (x86_64, Ubuntu 24.04 runner, Docker Compose 2.38.2, files created by a normal user and mounted by a root daemon), and so the primary self-hosted target (AD-007). 4C-07 is deferred, so part B acceptance is Colima evidence plus this VM-disk probe, not a Linux host proof.
- Covers: precondition of 4A-27, 4B-05 and the secret contract of 2.4 and 2.8 (R-1).
- Status: passed 2026-12-16 (EM report).
  - The digests matched their pins. The `postgres` tag was rebuilt later that day; 2.1 records the new pin, and Q-02 checks it.
  - On the VM's ext4 disk, the 644 file was readable and the 600 file unreadable, for uid 10001 and uid 999.
  - The VM engine has no `docker compose` plugin; only the standalone `docker-compose` works.
  - `docker-compose config` needs no engine (C6).
  - Short-syntax secrets work.
  - `up --build` with `pull_policy: never` works (C7).

**Q-02 Part B run**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: none.
- Do: read each 4B criterion against `stack-check.sh` first; check that Colima runs (start it under PM-8 (a) if not); then `preflight`, `image`, `stack`; then remove every `wb-server:check-*` image, report `du -sh ~/.colima`, `df -h ~` and the in-VM `df`, run `preflight` again with `WB_DISK_GATE_GB=14 WB_VM_DISK_GATE_GB=14`; then `linux` alone and last (4B-20). Report every line and summary, and the disk numbers before and after each subcommand. Then `colima stop` if this ticket started it.
- Before `stack`: pull the new `postgres` digest of 2.1 by tag and digest, and confirm that its `RepoDigests` entry equals the pin.
- Part B manual items (fix wave, 2026-12-16). `stack` ends with `down -v` (4B-19), and its `EXIT` trap removes the project, so no stack is left to inspect. Q-02 therefore brings up its own stack for items 1 to 3:
  - Scratch: a fresh `git ls-files` copy under `$HOME/.wb-check/manual-<pid>`, with `scripts/gen-secrets.sh` and a `.env` on a free port of 18080 to 18999 (as 2.15).
  - Project: `wb-check-manual-<pid>`, image `wb-server:check-manual-<pid>` through `WB_IMAGE_TAG`. Bring it up with `docker-compose -p wb-check-manual-<pid> up -d --build`.
  - Teardown: `down -v --remove-orphans` of that exact project, remove that exact image, delete the scratch directory (2.17). No prune.
  - Report each item as PASS or FAIL with the command output, never a secret value.
  1. The effective `pg_hba.conf` is exactly the three lines of 2.7. Read it with `exec -T postgres psql -U postgres -d wb -c 'table pg_hba_file_rules'` (over the socket), and with `exec -T postgres sh -c 'cat "$PGDATA/pg_hba.conf"'` (single quotes, so `$PGDATA` expands inside the container, not on the Mac).
  2. A TCP connection as `postgres` from `127.0.0.1` inside the container is rejected: `exec -T postgres psql -h 127.0.0.1 -U postgres -d wb -c 'select 1'` fails with a `pg_hba.conf` rejection.
  3. After at least one minute of uptime, `logs --no-color postgres` shows no FATAL line that repeats once per health check interval (2.8).
  4. `read_only`, `cap_drop: ALL` and `no-new-privileges` break neither `wb-server` nor `wb-migrate`. `stack` already proves this through 4B-05 (both healthy, `wb-migrate` completed). The manual part is only that no log line names `EROFS` or "Read-only file system". On an `EROFS` failure, D-03 adds `tmpfs: ["/tmp"]` to that service and Q-02 reruns `stack`.
  5. The setuid strip does not break the image. 4B-01 (`--version`), 4B-05 (health) and 4B-25 already prove this; no extra step.
- Covers: 4B-01 to 4B-25 (proof runs) and the manual items above. 4B-26 was added 2026-12-17; its `stack` result also proves manual item 2.
- Status: part B accepted by the PM on 2026-12-17. Rerun the same day after the `pg_hba.conf` order fix, with the post-B-01/M-1 `wb-server`:
  - `preflight` PASS, `image` 4/4, `stack` 24/24 (4B-26 PASS), `linux` 4B-20 PASS (932 s).
  - Manual items 1 and 2 passed again. Items 3 and 4 were not re-run.
  - `~/.colima` grew from 10 GB to 18 GB.
  - Record in `docs/specs/WB-004.md` under 4B-20.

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
| 4A-21, 4A-23 to 4A-29, 4A-31, 4A-33 | D-03 | `pipeline-check.sh static`; Q-01 |
| 4A-30 | every W1 task | `pipeline-check.sh static`; Q-01 |
| 4B-01, 4B-03, 4B-04 | D-02 | `stack-check.sh image`; Q-02 |
| 4B-25 | D-02 | `stack-check.sh stack`; Q-02 |
| 4B-26 | D-02 (init script), D-06 (check) | `stack-check.sh stack`; Q-02 rerun 2026-12-17, PASS |
| 4B-02 | D-02 | `stack-check.sh stack`; Q-02 |
| 4B-05 to 4B-19, 4B-21 to 4B-24 | D-02, D-03, D-07 | `stack-check.sh stack`; Q-02 |
| 4B-20 | D-04 (setup, command), D-08 | `stack-check.sh linux`; Q-02 |
| 4C-01 to 4C-09 | D-04 | Q-03 on the remote (deferred) |

Counts (updated 2026-12-16, fix wave): 33 + 25 + 9 = 67 firm criteria. 4A-33 is new, and 4B-25 is reused for the setuid check (section 6 item 10). Updated 2026-12-17: 33 + 26 + 9 = 68, with 4B-26 added (section 6 item 12). Proof status on 2026-12-17:
- Part A: all 33 pass.
- Part B: 4B-01 to 4B-26 pass in the Q-02 rerun, with the `wb-server` that includes WB-005 B-01 and M-1.
- Manual items 3 and 4 were not re-run.
- Part C is deferred.

Every firm criterion has a builder and a check. 4A-18 is proven by its record, not by a script. Deferred acceptance: 4C-01 to 4C-09 (part C), and with them M1's line "the hosted pipeline is green on Linux and macOS".

## 5. Risks and who verifies them

| Id | Risk | Where | Verifies |
|---|---|---|---|
| R-1 | **Confirmed by R-01 (2026-12-16):** Compose bind-mounts file secrets with the host owner and mode and ignores `uid`/`gid`/`mode`, so a host-owned mode-600 file is unreadable by uid 10001 and uid 999 on a plain Linux host. 4A-27 as written (mode 600) conflicts with 4A-20 and 4B-02 (non-root) | D-03, D-02 | ADR-0021 update: option (b), files 644 in a 700 directory, recommended; the EM decides, the PM approves the 4A-27 change (section 9 item 2). D-09 proves the mode rule on the VM's own Linux file system; only 4C-07 (deferred) proves a plain Linux host |
| R-1b | With option (b), any uid inside a container that mounts a secret can read it, and on the host the files are protected by the 700 directory only (a copy elsewhere keeps 644) | D-03, D-07 | security-reviewer reads 2.4, 2.8, 2.16; the generator refuses a `secrets/` that is not 700 and owned by the caller |
| R-1c | Rootless engines map container root and uids differently; the plan proves only rootful Docker (Colima, GitHub runner) | D-02, D-03 | stated in the operator note; not claimed |
| R-2 | Secrets reach logs, `docker inspect`, `config` output or image layers | D-02, D-03, D-06 | security-reviewer reads the entrypoint, init script and compose; 4A-29, 4B-04, 4B-18 |
| R-3 | The URL in the environment of PID 1 is readable through `/proc/1/environ` inside the container by uid 10001 (T4-2 (a) trade-off) | D-02 | **Accepted for M1 by the security-reviewer (2026-12-16), on conditions.** The URL moves to `WB_DATABASE_URL_FILE` (T4-2 (b)) as soon as one of these happens: `wb-server` spawns a child process; a second process runs in the container; or the master key or audit key arrives. ADR-0021 records it. The architect checks the conditions when a spec touches process spawning in `wb-server` or adds a key secret. **Note 2026-12-22:** the third condition is met (master key, WB-008 part A). The move is decided by the PM and is built in WB-008 A-08 and A-09 (criterion 8A-37); it replaces the `serve` and `admin` half of 2.6 and the secrets of `wb-server` in 2.8. The risk closes when 8A-37 passes |
| R-4 | `stack-check.sh` or a task removes the PM's own containers, volumes or images, or starts or reconfigures Colima beyond PM-8 (a) | D-06, D-09, Q-02 | code-reviewer reads every `docker`, `docker-compose`, `colima` line against 2.17; security-reviewer too |
| R-5 | Disk exhaustion. On the Mac, free space moves between 13 and 19 GiB; the lean measurements fit (1.1). The Colima VM file does not shrink, so the binding risk is now the VM, which had 34 GB free and 3.3 GB used | all cargo and engine steps | the check scripts abort under their gates (1.1); Q-02 reports the in-VM `df` before and after each subcommand; freeing space stays a PM decision (section 9 item 4) |
| R-15 | Hardening breaks the stack at run time. `read_only` can give `EROFS` on a write to `/tmp`; `cap_drop: ALL` and the setuid strip could stop a program that needs them; the `pg_hba` rewrite could block `wb-migrate` or `wb-server` | D-02, D-03 | Q-02 manual items 1 to 5; the fix for `EROFS` is a `tmpfs`, never dropping `read_only` |
| R-16 | Residual check limits (2.14): 4A-13 accepts `scripts/check.sh` inside an `echo`; 4A-30 also covers WB-005 files | D-05 | code-reviewer reads `ci.yml`; a 4A-30 failure on a WB-005 file goes to WB-005 |
| R-17 | The hosted `/mnt` target directory fallback of 2.12 is not written in `ci.yml`, so a hosted build may run out of the 14 GB disk | D-04 | known part C finding; Q-03 reads the first `df` step; the fix comes with part C, not before |
| R-6 | A dependency needs Rust above 1.88 (4A-07 fails, naming it) | D-00 probe | EM takes it to the PM (spec risk row); not decided here |
| R-7 | 4B-20 in a 6 GiB VM: memory for parallel `rustc` and Argon2 tests (19 MiB per hash, permits = CPU count), and the 2-second lifetime tests on an emulated or slow machine | Q-02 | `CARGO_BUILD_JOBS` limit; a failure is reported with its test name, not retried silently |
| R-8 | `scripts/check.sh` on Linux: `mawk`, GNU `stat`, socket path length, `/tmp` rules of `pg-test-cluster.sh` | 4B-20 | Q-02 reports; fixes go to a D-08 follow-up on the same two files (section 7 rule) |
| R-9 | Workflow: least privilege, pinned SHA, no secrets, fork pull requests | D-04 | security-reviewer; 4A-14 to 4A-16 |
| R-10 | A licence outside PM-7 (a) appears later (a dependency change picks the non-allowed side of an OR, or adds a crate) | D-01 | D-00's run (2026-12-16) needed zero exceptions; a later finding fails `deny` and goes to the PM one by one; the security-reviewer reads any exception |
| R-11 | `docker build` without buildx fails on Docker CLI 29 | D-02, D-09 | `docker-buildx` installed in D-00; plain syntax keeps both builders possible |
| R-12 | Digest and SHA pins stop security patches until bumped | D-02, D-03, D-04 | operator note (manual bump); accepted trade-off of T4-1 |
| R-13 | The `linux` job's container image and the Dockerfile build stage drift apart | D-04, D-02 | one digest in both (2.12); code-reviewer compares |
| R-14 | A check passes for the wrong reason (a vacuous negative case: a `publish = false` scratch crate in 4A-02, a grep on the wrong file) | D-05, D-06 | Q-01 and Q-02 read each check first; code-reviewer |

Security-reviewer reads before part A acceptance: D-01 (`deny.toml`, exceptions), D-02, D-03, D-04, D-08. Before part B: D-06 and the D-09 probe result, and signs `docs/p0/10` §12 items 8 and 13 for M1 (spec Definition of Done). Code-reviewer reads every diff.

Review status (2026-12-16, EM report):
- Part A security review: no critical or high finding. M-1 (container hardening) and L-1 to L-7 are fixed in the fix wave.
- Part A code review: no critical or high finding. The 2 medium and 4 low findings are fixed.
- §12 sign-off so far is from static reading only. Item 13 is justified for the image path. Item 8 still needs 4B-11 to 4B-13, 4B-23, 4B-24 (Q-02) and 4C-07 (deferred). So the sign-off of item 8 cannot be complete at M1 part B; the security-reviewer states that limit when signing.

## 6. Ambiguities and decisions taken here

1. **"except 4B-21" in the spec's format note.** 4B-21 is a `psql` query, not a Rust test. Read as a stale id for 4B-25 (the only criterion that would be a Rust test, under T4-4 (b)). Under T4-4 (a) every check of parts A and B is a script. The approved spec is not edited.
2. **Check scripts owner.** devops-engineer (spec, `.claude/README.md`); the qa-engineer reads and runs them (section 2.3).
3. **"Clean checkout" (4A-09, 4A-10).** The `git status --porcelain` before-and-after rule of 2.11, not a second copy of the tree (a second copy would need a second 20 GB target directory).
4. **Health check place.** `compose.yaml` only, not a `HEALTHCHECK` in the image (one place to read for 4A-21).
5. **4A-05 registry case.** May need a network registry; D-05 reports before W2 if it cannot be built offline, and the EM takes the deviation to the PM.
6. **JS jobs in the pipeline.** The two approved specs point at each other: WB-004 "Out of scope" says WB-005 adds the Node jobs; WB-005 says WB-004 adds the JS job when it wires the pipeline. Decided: no JS job in WB-004. The `linux` and `macos` jobs already run `scripts/check.sh`, so WB-005's JS steps run there once WB-005 adds Node and browsers to `scripts/ci-linux-setup.sh` and to the `macos` setup step (section 7). Confirmed by the EM on 2026-12-16 (WB-005 task D-02).
7. **Image tag.** `wb-server:${WB_IMAGE_TAG:-dev}`; "tag = release version" of `docs/p0/01` §8 waits for release tagging (out of scope).
8. **4B-02 runs under `stack`, not `image`.** The spec lists it under "Image", but its Given is "the running `wb-server` container", which needs the database and the secrets. The criterion text is unchanged.
9. **Bootstrap superuser secret.** Generated (third file) unless R-01 shows the image needs none; 4A-27 says "per secret that `compose.yaml` declares", so the count follows the file.
10. **4A-33 and the reuse of 4B-25 (fix wave, 2026-12-16).** The security review (M-1) asked for container hardening. Two criteria were added to the approved spec: 4A-33 (static hardening keys) and 4B-25 (no setuid or setgid file in the image). The old 4B-25 never existed under T4-4 (a), so its id is reused rather than creating 4B-26. Both criteria are stricter and relax nothing, but they change an approved spec. The EM names them in the PM's acceptance of part A and part B.
11. **Postgres health-check user.** 2.8 first said `-U postgres`. The fix wave uses `-U wb_app -d wb`, because the `pg_hba` rewrite of 2.7 rejects `postgres` over TCP. `pg_isready` does not authenticate, so the probe still only proves that the server accepts connections.
12. **4B-26 and the init order (2026-12-17, security review M-2 and L-1).** The PM accepted part B on 2026-12-17 and approved bundling these fixes into the next Colima run. 4B-26 turns manual item 2 of Q-02 into a scripted check with a control. It is stricter than the approved spec, like 4A-33. The `pg_hba.conf` rewrite now runs before role creation; the three lines and C5 are unchanged. 4B-26 passed in that run on 2026-12-17 (`stack` 24/24).

## 7. Ordering with WB-005

Both tickets share one working tree, no branches, and nothing is committed until the PM accepts. So file ownership is by time.

Rule (the EM applies it; the WB-005 architect follows it):
1. WB-004 holds `scripts/check.sh` and `scripts/pg-test-cluster.sh` from W1 until the 4B-20 run of Q-02 is green. WB-004's only edits to them are D-08 (shellcheck, no behaviour change) and, if 4B-20 finds a Linux portability bug, one follow-up of D-08 on the same files.
2. WB-005's task that edits `scripts/check.sh` (JS steps, summary keys, Node check) starts after that point, on top of WB-004's version. WB-005 tasks on other files (`apps/web/`, `packages/ui/`, root `package.json`, `.nvmrc`, static serving in `crates/wb-server`) may start any time after WB-005's own plan, subject to rules 2a and 4.
2a. Proof freeze. The WB-004 proofs build the working tree (W2) or a copy of it that includes untracked files (scratch copies, the image context, 4B-20). So while a WB-004 proof runs (D-00's probes, W2, W3), the working tree holds no WB-005 change under `crates/`, `Cargo.toml`, `Cargo.lock` or `scripts/` unless that change has already passed `scripts/check.sh`. Before each proof run the EM reads `git status --porcelain` and records which WB-005 files are present. A half-built WB-005 change would otherwise fail, or falsely pass, the MSRV, release, image and 4B-20 proofs.
3. WB-005 owns adding Node and browsers to `scripts/ci-linux-setup.sh` and to the `macos` step of `.github/workflows/ci.yml`, after WB-004 part B is accepted. Agreed by the EM on 2026-12-16: this is WB-005 task D-02 (`docs/specs/WB-005-tasks.md`). It then reruns `scripts/stack-check.sh linux` (4B-20) on the tree with its JS steps. Done 2026-12-17 (EM report): 4B-20 PASS on the whole `scripts/check.sh` with the web part, Linux arm64 under Colima, 855 s, e2e 195/195 (chromium 190, firefox 5), `5A (web) 54/54`. Three named NOT RUN lines: 5A-63 and the `chrome` project (aarch64); the `webkit` project (Linux, PM decision 2026-12-16). The 2026-12-16 run failed only on 5 Linux-WebKit tests. The image (4/4) and stack (23/23) checks predate WB-005 B-01 and M-1: re-run them when the Mac has 10 GiB free. Full record and limits in `docs/specs/WB-004.md` under 4B-20.
4. Disk: one cargo build at a time across both tickets; WB-005's native builds need about 20 GB, which the Mac may not have after part B (1.1). Recommended order: WB-004 part A, WB-004 part B, the reclaim decision of section 9 item 4, then WB-005's cargo waves. WB-005 work that runs no cargo (writing code, `npm ci`, Playwright downloads of about 1 to 2 GB) may overlap with WB-004.
5. Fallback if part B is blocked (Colima, disk, R-1): the EM may hand `scripts/check.sh` to WB-005 at the end of WB-004 part A. Then 4B-20 runs later on the tree with WB-005's JS steps, and `scripts/ci-linux-setup.sh` gains Node before 4B-20 can pass (WB-005's change under rule 3). The EM decides and records it.
6. Later files: `Dockerfile` (copying `apps/web/dist` into the image under WB-005's `WB_WEB_DIR`) and `compose.yaml` stay WB-004's until part B is accepted; WB-005's changes to them come after, as a WB-005 task.

## 8. Gates not runnable locally

- Part C (4C-01 to 4C-09): needs a remote repository and GitHub runners (PM-6 (b), deferred). Until then, 4A-11 to 4A-17, 4A-32 and 4B-20 are the local stand-ins.
- Linux x86_64 and a plain Linux Docker host (4C-01, 4C-07; R-1 on a non-Colima engine).
- macOS runner behaviour (`brew install postgresql@17` on `macos-26`, the explicit toolchain step): only readme facts (2.1) until 4C-03.
- The checkout REST fallback inside the `linux` job container (no `git` in the image) and `go`-free tool installs of `workflow-lint`: only part C proves them.
- `actionlint` proves syntax and expressions, not that a runner label, `container:` or `go install` works.
- Proto lint through `buf` in CI: not added (T4-9 default), decided again from 4A-18.
- The hosted `/mnt` target directory fallback of 2.12 is not in `ci.yml` (R-17). It is a known part C finding.

R-01 answers and its follow-up (2026-12-16) are recorded in 2.1 with their confidence and confirm commands. Open: every "partly" row until its confirm command has run; hosted runner disk (14 GB published) until part C.

## 9. Open items for the EM and PM

1. PM-7 exception round: not needed for Cargo crates (D-00, 2026-12-16: zero exceptions). Closed unless a later run finds one.
2. Secret file mode: closed 2026-12-16. Option (b) of ADR-0021 decided; the PM approved the new 4A-27 text ("ok theo đề xuất của em và advisor đi", spec "Approval record"). D-02 and D-03 may write 2.4, 2.7, 2.8 once D-09 has passed.
3. Images that are not `wb-*`: the EM's rule allows Docker actions on `wb-*` only, but the probe and the builds must pull the pinned `debian`, `postgres` and `rust` images (about 2 GB in the VM). The EM confirms the pulls before D-09, and decides after part B whether they stay (faster reruns) or are removed by exact reference. Build cache: with buildx, removing `wb-server:check-*` leaves 3 to 5 GB of build-stage cache; the plan budgets it as permanent unless the EM grants one `docker builder prune` (it acts on the whole engine, so only after the PM confirms the engine holds no build cache of their own). No other prune command either way.
4. Disk, update 2026-12-16 after W2. With lean builds, the measured peaks fit the Mac's 13 to 19 GiB (1.1). Item (ii) below is therefore no longer needed for WB-004 part A or part B; it is still NOT approved. The open risk is the Colima VM (34 GB free, 3.3 GB used), which the gates of `stack-check.sh preflight` watch. The order (a), (b), (c) below for WB-005 is unchanged.
   First record (measured 2026-12-16: 14 GiB free). (i) Lean gate builds: approved by the PM on 2026-12-16 (environment only, also in the workflow `env:`); the lean gates are the default. (ii) Still open, NOT approved: free about 10 GB before the EM's `check.sh` run and before part B. The PM's own caches `~/.npm` (5.0 GB), `~/Library/Caches` (6.1 GB) and the pnpm store (3.5 GB) are candidates, and only the PM may clear them; no task deletes a cache, waives a gate, runs `docker builder prune` or `colima delete`. Without (ii), part A's MSRV and release proofs fit, the EM's `check.sh` regression run is marginal, and part B does not fit. After part B, for WB-005, options in order of reversibility: (a) try `colima ssh -- sudo fstrim -a` and measure (the Colima FAQ gives this command; whether the file on the Mac shrinks is not stated, 2.1); (b) the PM frees space elsewhere; (c) `colima delete` and recreate (destroys everything in the VM, including the PM's own containers: the PM's call only). Needed before WB-005's cargo waves.
5. JS job decision of section 6 item 6: closed 2026-12-16. The EM agreed; WB-005 task D-02 owns the runner setup (section 7 rule 3).
6. After part A and part B acceptance, the architect updates `docs/p0/01` §8 and §9.1 where compose differs from the table (no `8443`, no `wb-artifacts`, no master key secret at M1, URLs built by the entrypoint from secret files, image tag `dev`), and the EM updates `.claude/README.md` rows (`Dockerfile`, `compose.yaml`, `.env.example`, `deploy/`, `.github/workflows/`, licence check, `buf`). Neither file is edited by this plan.
