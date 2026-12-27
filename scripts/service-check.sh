#!/usr/bin/env bash
# Service tests of WB-009 part A (docs/specs/WB-009-tasks.md 2.3): the systemd and launchd units of
# deploy/service/, installed by the written steps of deploy/service/README.md, then the tests of
# crates/wb-acceptance/tests/s_service.rs.
#
#   scripts/service-check.sh linux|macos
#
# THIS SCRIPT CHANGES THE MACHINE: it uses sudo, writes /usr/local/bin, creates a system user (Linux),
# installs units and starts services. It removes nothing at the end, because a hosted runner is
# thrown away. It must never run on a person's machine, so the first statement refuses unless both
# are set: WB_SERVICE_TESTS=1 (set only by the two jobs service-linux and service-macos of ci.yml)
# and RUNNER_ENVIRONMENT=github-hosted (set by the hosted runner itself) and the user name `runner` (`id -un`). The test repeats the guard.
# No secret is needed or read. The cluster is the throwaway one of scripts/pg-test-cluster.sh.
#
# The install lines below are the lines of deploy/service/README.md, word for word (a check of
# scripts/pipeline-check.sh keeps them equal). `WB_DAEMON_BIN` and `WB_WORKER_BIN` are the builds of
# wb-daemon and wb-worker. On Linux the script also installs the AppArmor file of the sandbox (WB-010
# part C) and stops if the profile is not loaded afterwards. On Linux it also requires that the tests s_wb012_e08_ .. s_wb012_e10_
# (12E-08 .. 12E-10) ran once each and passed.
set -euo pipefail

# The third condition cannot be faked with a variable: it asks the system for the user name, and the user of the
# hosted runner is `runner`. (Nobody sets RUNNER_ENVIRONMENT by hand either, but a variable is easy to set.)
if [ "${WB_SERVICE_TESTS:-}" != 1 ] || [ "${RUNNER_ENVIRONMENT:-}" != github-hosted ] || [ "$(id -un)" != runner ]; then
  echo "service-check: refusing to run: it installs services and needs sudo; it runs only in the hosted CI jobs" >&2
  echo "service-check: (WB_SERVICE_TESTS=1, RUNNER_ENVIRONMENT=github-hosted and the user runner are all required)" >&2
  exit 1
fi

[ "$#" -eq 1 ] || { echo "usage: scripts/service-check.sh linux|macos" >&2; exit 2; }
os=$1
case "$os" in
  linux) want_uname=Linux ;;
  macos) want_uname=Darwin ;;
  *) echo "usage: scripts/service-check.sh linux|macos" >&2; exit 2 ;;
esac

die() { echo "service-check: $*" >&2; exit 1; }
step() { echo "==> $*"; }

[ "$(uname -s)" = "$want_uname" ] || die "'$os' needs $want_uname, this is $(uname -s)"
[ "$(id -u)" -ne 0 ] || die "run as the normal runner user, not root (Postgres refuses root, and the user unit needs a user)"
command -v sudo >/dev/null 2>&1 || die "sudo not found"
sudo -n true 2>/dev/null || die "sudo needs a password; a hosted runner has none"

cd "$(dirname "${BASH_SOURCE[0]}")/.."
repo=$PWD

# 1. Postgres for the test cluster. Linux: the one preinstalled on the runner (the newest under
# /usr/lib/postgresql, version 15 or newer). macOS: the Homebrew keg that the job installs.
step "postgres"
if [ "$os" = linux ]; then
  pg_bin=$(find /usr/lib/postgresql -mindepth 2 -maxdepth 2 -name bin 2>/dev/null | sort -V | tail -n 1 || true)
  [ -n "$pg_bin" ] || die "no PostgreSQL under /usr/lib/postgresql on this runner; the job needs a preinstalled one (15 or newer)"
else
  pg_bin="$(brew --prefix postgresql@17 2>/dev/null || true)/bin"
fi
[ -x "$pg_bin/postgres" ] || die "$pg_bin/postgres not found"
pg_major=$("$pg_bin/postgres" --version | sed -E 's/^[^0-9]*([0-9]+).*/\1/')
case "$pg_major" in '' | *[!0-9]*) die "cannot read the PostgreSQL version" ;; esac
[ "$pg_major" -ge 15 ] || die "PostgreSQL $pg_major found, 15 or newer is needed"
WB_PG_BIN=$pg_bin
export WB_PG_BIN

# 2. Build the binaries once, as the acceptance harness does (failpoints build of the server and the daemon:
# with no WB_TEST_ variable it behaves as the normal build, and a service sets none). wb-worker is the
# normal build: the daemon starts it from its own directory. wb-fake-agent is the agent that the tests run.
step "cargo build wb-server wb-daemon wb-worker"
target="$repo/target/wb-acceptance"
cargo build -q -p wb-server -p wb-daemon --features failpoints --target-dir "$target"
cargo build -q -p wb-worker --target-dir "$target"
cargo build -q -p wb-fake-agent --target-dir "$target"
WB_SERVER_BIN="$target/debug/wb-server"
WB_DAEMON_BIN="$target/debug/wb-daemon"
WB_WORKER_BIN="$target/debug/wb-worker"
export WB_SERVER_BIN WB_DAEMON_BIN WB_WORKER_BIN
[ -x "$WB_SERVER_BIN" ] && [ -x "$WB_DAEMON_BIN" ] && [ -x "$WB_WORKER_BIN" ] \
  || die "the build did not make wb-server, wb-daemon and wb-worker under $target/debug"

# secure_path <path> (Linux only): the resolved file and every folder above it up to / must be owned by root and not
# writable by group or others, or wb-daemon could swap the binary, the unit or the profile of the system unit (9A-10).
# A hosted image may ship a looser mode: then it is corrected, with a line that says so. The runner is thrown away, so this
# changes nothing of value. Not used on macOS: the LaunchAgent runs as the logged-in user, and /usr/local/bin there may
# belong to Homebrew's user.
secure_path() {
  local p owner mode
  p=$(readlink -f "$1")
  while :; do
    owner=$(stat -c '%u' "$p")
    mode=$(stat -c '%a' "$p")
    if [ "$owner" != 0 ] || [ $((8#$mode & 8#022)) -ne 0 ]; then
      echo "service-check: CORRECTED $p: owner uid $owner and mode $mode were too open; set to root and go-w"
      sudo chown root "$p"
      sudo chmod go-w "$p"
    else
      echo "service-check: $p is owned by root and not writable by group or others (mode $mode)"
    fi
    if [ "$p" = / ]; then break; fi
    p=$(dirname "$p")
  done
}

# 3. The units, by the steps of deploy/service/README.md.
if [ "$os" = linux ]; then
  step "install the units (Linux)"
  sudo install -m 0755 -o root -g root "$WB_DAEMON_BIN" /usr/local/bin/wb-daemon
  sudo install -m 0755 -o root -g root "$WB_WORKER_BIN" /usr/local/bin/wb-worker
  sudo useradd --system --user-group --home-dir /var/lib/wb-daemon --no-create-home --shell /usr/sbin/nologin wb-daemon
  sudo install -d -m 0700 -o wb-daemon -g wb-daemon /var/lib/wb-daemon
  sudo install -m 0644 -o root -g root deploy/service/wb-daemon.system.service /etc/systemd/system/wb-daemon.service
  sudo systemctl daemon-reload
  secure_path /usr/local/bin/wb-daemon
  secure_path /usr/local/bin/wb-worker
  secure_path /etc/systemd/system/wb-daemon.service
  sudo install -m 0644 -o root -g root deploy/service/wb-daemon.apparmor /etc/apparmor.d/wb-daemon
  sudo apparmor_parser -r /etc/apparmor.d/wb-daemon
  secure_path /etc/apparmor.d/wb-daemon
  sudo grep -q '^wb-daemon ' /sys/kernel/security/apparmor/profiles \
    || die "the AppArmor profile wb-daemon is not loaded after apparmor_parser -r; the sandbox cannot start (report it, do not weaken the test)"
  install -d -m 0755 ~/.config/systemd/user
  install -m 0644 deploy/service/wb-daemon.user.service ~/.config/systemd/user/wb-daemon.service

  # A user manager is needed for the user unit. Believed on a hosted runner, proved by the first run:
  # it exists after `loginctl enable-linger` and answers on XDG_RUNTIME_DIR. If not, stop and report.
  step "user manager"
  me=$(id -un)
  sudo loginctl enable-linger "$me"
  XDG_RUNTIME_DIR="/run/user/$(id -u)"
  export XDG_RUNTIME_DIR
  waited=0
  until [ -S "$XDG_RUNTIME_DIR/systemd/private" ] || [ "$waited" -ge 30 ]; do
    sleep 1
    waited=$((waited + 1))
  done
  systemctl --user show-environment >/dev/null 2>&1 \
    || die "no systemd user manager answers on XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR after enable-linger; 9A-01 cannot run here (report it, do not weaken the test)"
  systemctl --user daemon-reload
else
  step "install the agent (macOS)"
  sudo install -d -m 0755 /usr/local/bin
  sudo install -m 0755 -o root -g wheel "$WB_DAEMON_BIN" /usr/local/bin/wb-daemon
  sudo install -m 0755 -o root -g wheel "$WB_WORKER_BIN" /usr/local/bin/wb-worker
  install -d -m 0700 ~/Library/Logs/wb-daemon
  install -d -m 0755 ~/Library/LaunchAgents
  sed "s|@HOME@|$HOME|g" deploy/service/wb-daemon.plist > ~/Library/LaunchAgents/wb-daemon.plist
  chmod 0600 ~/Library/LaunchAgents/wb-daemon.plist

  # Believed on a hosted Mac, proved by the first run: the gui/<uid> domain exists. Read only.
  step "launchd domain"
  launchctl print "gui/$(id -u)" >/dev/null 2>&1 \
    || die "the launchd domain gui/$(id -u) does not exist on this runner; 9A-03 cannot run here (report it, do not weaken the test)"
fi

# 4. The throwaway cluster of the tests (127.0.0.1 only, never port 5432) and the tests.
step "throwaway Postgres cluster"
scripts/pg-test-cluster.sh start
eval "$(scripts/pg-test-cluster.sh env)"

step "cargo test s_service"
# The three tests of WB-012 12E-08 .. 12E-10 (docs/specs/WB-012-tasks-2.md T15) run on their own below, one cargo call each,
# so they are left out of this run. Every other ignored test of s_service.rs runs here.
wb012_keys=(s_wb012_e08_ s_wb012_e09_ s_wb012_e10_)
skips=()
for key in "${wb012_keys[@]}"; do skips+=(--skip "$key"); done
cargo test -p wb-acceptance --test s_service -- --ignored --test-threads=1 "${skips[@]}" || die "cargo test s_service failed"

# Each key must run once and pass: a test that was renamed, removed or never compiled is a failure, never a smaller run.
# The proof is the line "test result: ok. 1 passed; 0 failed" of the call of that one test by its exact name, not a line of the
# output of the test itself (these tests print while they run, so the place of its own "ok" is not fixed). The tests exist on
# Linux only (cfg_attr in s_service.rs).
if [ "$os" = linux ]; then
  e_missing=0
  for key in "${wb012_keys[@]}"; do
    step "key $key"
    mapfile -t found < <(awk -v p="$key" '/^(async )?fn / { n = $0; sub(/^(async )?fn /, "", n); sub(/\(.*/, "", n); if (index(n, p) == 1) print n }' crates/wb-acceptance/tests/s_service.rs)
    if [ "${#found[@]}" -ne 1 ]; then
      echo "service-check: KEY $key MISSING (NOT RUN: ${#found[@]} tests of s_service.rs start with $key, expected 1)"
      e_missing=$((e_missing + 1))
      continue
    fi
    log=$(mktemp)
    rc=0
    cargo test -p wb-acceptance --test s_service -- --include-ignored --exact "${found[0]}" --test-threads=1 >"$log" 2>&1 || rc=$?
    cat "$log"
    if [ "$rc" -eq 0 ] && grep -qE '^test result: ok\. 1 passed; 0 failed;' "$log"; then
      echo "service-check: KEY $key PASS (${found[0]})"
    else
      echo "service-check: KEY $key FAIL (${found[0]}: rc=$rc, no line 'test result: ok. 1 passed; 0 failed')"
      e_missing=$((e_missing + 1))
    fi
    rm -f "$log"
  done
  [ "$e_missing" -eq 0 ] || die "$e_missing of the 3 keys s_wb012_e08_ .. s_wb012_e10_ did not run and pass"
else
  for key in "${wb012_keys[@]}"; do
    echo "service-check: KEY $key NOT RUN (these tests exist on Linux only; the job service-linux runs them)"
  done
fi
echo "service-check: $os passed"
