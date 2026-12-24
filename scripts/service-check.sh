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
# and RUNNER_ENVIRONMENT=github-hosted (set by the hosted runner itself). The test repeats the guard.
# No secret is needed or read. The cluster is the throwaway one of scripts/pg-test-cluster.sh.
#
# The install lines below are the lines of deploy/service/README.md, word for word (a check of
# scripts/pipeline-check.sh keeps them equal). `WB_DAEMON_BIN` is the build of wb-daemon.
set -euo pipefail

if [ "${WB_SERVICE_TESTS:-}" != 1 ] || [ "${RUNNER_ENVIRONMENT:-}" != github-hosted ]; then
  echo "service-check: refusing to run: it installs services and needs sudo; it runs only in the hosted CI jobs" >&2
  echo "service-check: (WB_SERVICE_TESTS=1 and RUNNER_ENVIRONMENT=github-hosted are both required)" >&2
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

# 2. Build both binaries once, as the acceptance harness does (failpoints build: with no WB_TEST_
# variable it behaves as the normal build, and a service sets none).
step "cargo build wb-server wb-daemon"
target="$repo/target/wb-acceptance"
cargo build -q -p wb-server -p wb-daemon --features failpoints --target-dir "$target"
WB_SERVER_BIN="$target/debug/wb-server"
WB_DAEMON_BIN="$target/debug/wb-daemon"
export WB_SERVER_BIN WB_DAEMON_BIN
[ -x "$WB_SERVER_BIN" ] && [ -x "$WB_DAEMON_BIN" ] || die "the build did not make wb-server and wb-daemon under $target/debug"

# secure_dir <dir>: the directory must be owned by root and not writable by group or others, or wb-daemon could swap
# the binary or the unit of the system unit (9A-10, Linux only). A hosted image may ship a looser mode: then it is
# corrected, with a line that says so. The runner is thrown away, so this changes nothing of value. Not used on macOS:
# the LaunchAgent runs as the logged-in user, and /usr/local/bin there may belong to Homebrew's user.
secure_dir() {
  local d=$1 owner mode
  if [ "$(uname -s)" = Linux ]; then
    owner=$(stat -c '%u' "$d")
    mode=$(stat -c '%a' "$d")
  else
    owner=$(stat -f '%u' "$d")
    mode=$(stat -f '%Lp' "$d")
  fi
  if [ "$owner" != 0 ] || [ $(( 8#$mode & 8#022 )) -ne 0 ]; then
    echo "service-check: CORRECTED $d: owner uid $owner and mode $mode were too open; set to root and go-w"
    sudo chown root "$d"
    sudo chmod go-w "$d"
  else
    echo "service-check: $d is owned by root and not writable by group or others (mode $mode)"
  fi
}

# 3. The units, by the steps of deploy/service/README.md.
if [ "$os" = linux ]; then
  step "install the units (Linux)"
  sudo install -m 0755 -o root -g root "$WB_DAEMON_BIN" /usr/local/bin/wb-daemon
  sudo useradd --system --user-group --home-dir /var/lib/wb-daemon --no-create-home --shell /usr/sbin/nologin wb-daemon
  sudo install -d -m 0700 -o wb-daemon -g wb-daemon /var/lib/wb-daemon
  sudo install -m 0644 -o root -g root deploy/service/wb-daemon.system.service /etc/systemd/system/wb-daemon.service
  sudo systemctl daemon-reload
  secure_dir /usr/local/bin
  secure_dir /etc/systemd/system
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
cargo test -p wb-acceptance --test s_service -- --ignored --test-threads=1
echo "service-check: $os passed"
