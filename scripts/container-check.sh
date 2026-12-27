#!/usr/bin/env bash
# Tests of WB-010 part D (docs/specs/WB-010-tasks-d.md, sections 3 and 4, task D-08): the `container` profile on rootless
# podman and on rootful Docker of the hosted runner. For each runtime it
#   - starts the runtime's service (podman: a systemd user unit with Delegate=yes; Docker: the system service) with a proxy
#     variable that holds a marker word, as the tests want (crates/wb-acceptance/tests/support/images.rs),
#   - builds the images of images.rs with deploy/worker-image/build.sh and a layer on top for each variant,
#   - checks the images (config, no test-only text in the product image, a control that finds the texts in the test image),
#   - lists every folder and file that the worker's user can write in a container with the options of 1.3 (only /tmp and
#     /work may appear) and every top-level folder that 1.4 does not name (empty or closed), each with a control,
#   - runs the probe test container_probe_passes with the test build of the daemon FIRST. If the profile is not reported
#     there, the 16 tests of that runtime are not run: each is printed as NOT RUN and counts as missing, so the job stays red
#     and no test waits for a profile that is not there,
#   - runs the 16 ignored tests of crates/wb-acceptance/tests/d_container.rs one at a time and counts them itself: the 8 keys
#     10D-01 .. 10D-08, the test t10d06b_ (a worker that does not ignore its stdin ends its container at the restart), the
#     limits test, the two keys of the ignored-files task, t10i01_ and t10i03c_, and the two keys of WB-012 part A, t12a02k_
#     (12A-02 and 12A-08: a refused execution makes no container) and t12a10c_ (12A-10 `container`), and the two container
#     halves of WB-012 part E, t12e07k_ (12E-07: a DNS query reaches no resolver) and t12e10k_ (12E-10: a memory bomb stays
#     below the limit of the container).
# The two runtimes run at the same time, each in its own subshell with its own engine, images, containers and output
# (every line is prefixed with the runtime); the service setup comes first and is done one runtime after the other, because
# it changes the machine. The tests of one runtime run one after another.
# The last step builds wb-daemon with no feature and runs the probe test (crates/wb-daemon/tests/container_probe_passes.rs)
# on both runtimes with the fake test image, which holds the normal worker: the shipped build, proven too.
#
#   scripts/container-check.sh        no argument; a missing or skipped test is a failure, never a pass
#
# The images are built in the job and live in the engine's store only: never an artifact, never a cache. The script prints
# no environment variable of the runner and no token; it needs no secret and no network apart from the pull of the pinned
# Debian image and, for the probe test image, the package archive of the image (python3).
#
# THIS SCRIPT CHANGES THE MACHINE: it uses sudo (delegation for the user manager, lingering, a drop-in for the Docker
# service), restarts the session manager of the user and Docker, and starts services, images and containers. The first
# statement refuses unless this is the hosted CI job (WB_SERVICE_TESTS=1, RUNNER_ENVIRONMENT=github-hosted and the user is
# `runner`) or a Linux machine where the user is not root and has set WB_SANDBOX_CHECK_MACHINE=this-machine-may-be-changed
# (docs/specs/WB-012-tasks-2.md 3.4). On such a machine it refuses further, before the build and the first change, if
# `sudo -n true` fails, if the unit wb-daemon is not stopped and disabled, or if a process named wb-daemon runs; then it
# prints what it changes and leaves behind (deploy/README.md, "Running the sandbox scripts on a machine that is not hosted").
# It removes nothing at the end, so on a person's machine Docker keeps a proxy setting that points nowhere until the printed
# commands are run. It restarts the user manager, which can end a desktop session: run it from SSH or a text console.
# The tests repeat the guard.
set -euo pipefail

# The guard (exact text: docs/specs/WB-012-tasks-2.md 3.4; scripts/pipeline-check.sh compares the whole line). Inline, because a
# sourced file would run before the refusal.
if { [ "${WB_SERVICE_TESTS:-}" != 1 ] || [ "${RUNNER_ENVIRONMENT:-}" != github-hosted ] || [ "$(id -un)" != runner ]; } && { [ "${WB_SANDBOX_CHECK_MACHINE:-}" != this-machine-may-be-changed ] || [ "$(uname -s)" != Linux ] || ! [ "$(id -u)" -gt 0 ]; }; then
  echo "container-check: refusing to run: it starts services, builds images and needs sudo" >&2
  echo "container-check: either the hosted CI job (WB_SERVICE_TESTS=1, RUNNER_ENVIRONMENT=github-hosted, user runner)" >&2
  echo "container-check: or a Linux machine with WB_SANDBOX_CHECK_MACHINE=this-machine-may-be-changed (not root)" >&2
  exit 1
fi

# From here a failing command is counted and reported, not a reason to stop: one runtime must not hide the other.
set +e

die() { echo "container-check: $*" >&2; exit 1; }
step() { echo "==> $*"; }
say() { printf '%s\n' "$*"; }
fails=0
fail() { echo "container-check: FAIL $*"; fails=$((fails + 1)); }

[ "$#" -eq 0 ] || { echo "usage: scripts/container-check.sh" >&2; exit 2; }
[ "$(uname -s)" = Linux ] || die "this needs Linux, this is $(uname -s)"
[ "$(id -u)" -ne 0 ] || die "run as the normal runner user, not root"
sudo -n true 2>/dev/null || die "sudo needs a password; a hosted runner has none"

# The option admitted this run, or the hosted job did. Before any build or change, refuse in this order: the unit
# wb-daemon (it would start a failpoints daemon, now or at the next boot), then any process named wb-daemon. The text tells the
# operator to stop and disable the unit; this script never does it. Same function in sandbox-check.sh and container-check.sh.
wb_daemon_refusals() {
  local scope out load active file how d runtime rc
  runtime=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
  how="stop and disable the unit yourself (systemctl stop wb-daemon; systemctl disable wb-daemon, also with --user); this script does not"
  for scope in --system --user; do
    if [ "$scope" = --user ] && ! [ -S "$runtime/systemd/private" ]; then
      # No user manager runs, so nothing of it can be active. Its unit files are looked for on disk instead.
      d=${XDG_CONFIG_HOME:-${HOME:-/nonexistent}/.config}/systemd/user
      if compgen -G "$d/wb-daemon.service" >/dev/null || compgen -G "$d/*.wants/wb-daemon.service" >/dev/null; then
        die "a user unit wb-daemon exists under $d and the user manager is not running, so it cannot be asked: $how"
      fi
      continue
    fi
    out=$(XDG_RUNTIME_DIR=$runtime systemctl "$scope" show -p LoadState,ActiveState,UnitFileState wb-daemon 2>&1) \
      || die "the query of the unit wb-daemon in the $scope manager failed ($out): $how"
    load=$(printf '%s\n' "$out" | sed -n 's/^LoadState=//p')
    active=$(printf '%s\n' "$out" | sed -n 's/^ActiveState=//p')
    file=$(printf '%s\n' "$out" | sed -n 's/^UnitFileState=//p')
    { [ -n "$load" ] && [ -n "$active" ]; } || die "the answer for the unit wb-daemon in the $scope manager cannot be read ($out): $how"
    case "$active" in inactive | failed) ;; *) die "the unit wb-daemon ($scope manager) is $active, not inactive or failed: $how" ;; esac
    if [ "$load" != not-found ]; then
      case "$file" in disabled | masked) ;; *) die "the unit wb-daemon ($scope manager) is '$file', not disabled or masked: $how" ;; esac
    fi
  done
  out=$(LC_ALL=C systemctl --global is-enabled wb-daemon 2>&1) || true
  case "$out" in
    disabled | masked | *"No such file"* | *not-found*) ;;
    *) die "systemctl --global is-enabled wb-daemon says '$out', not disabled or masked: $how" ;;
  esac
  # Only exit code 1 of pgrep (no process) passes: a missing pgrep or any other failure refuses.
  command -v pgrep >/dev/null 2>&1 || die "pgrep not found, so a running wb-daemon cannot be looked for"
  rc=0
  pgrep -x wb-daemon >/dev/null 2>&1 || rc=$?
  case "$rc" in
    0) die "a process named wb-daemon is running; stop it first" ;;
    1) ;;
    *) die "pgrep failed (exit code $rc), so a running wb-daemon cannot be looked for" ;;
  esac
}

if [ "${WB_SANDBOX_CHECK_MACHINE:-}" = this-machine-may-be-changed ]; then
  command -v systemctl >/dev/null 2>&1 || die "systemctl not found, so the unit wb-daemon cannot be asked"
  wb_daemon_refusals
fi

# What this run changes and leaves behind. Printed before the build and the first change. The same facts are in
# deploy/README.md, "Running the sandbox scripts on a machine that is not hosted".
cat <<'TEXT'
container-check: THIS RUN CHANGES THIS MACHINE. It will:
container-check:   - turn on lingering for the user (loginctl enable-linger), write /etc/systemd/system/user@.service.d/delegate.conf, then
container-check:     RESTART THE SESSION MANAGER OF THE USER (user@<uid>.service), which ends the user's running services;
container-check:     that can end a desktop session and the terminal that runs this script: RUN IT FROM SSH OR A TEXT CONSOLE;
container-check:   - write /etc/systemd/system/docker.service.d/wb-marker.conf and RESTART DOCKER, which can stop running containers;
container-check:   - leave images in the stores of podman and Docker;
container-check:   - while the tests run: add lines of the form "<address> h<32 hex digits>.test" to /etc/hosts; the DNS test t12e07k_
container-check:     also adds the address 198.51.100.53/32 on lo and sets net.ipv4.ip_unprivileged_port_start to 53.
container-check: DOCKER IS LEFT WITH A PROXY SETTING THAT POINTS NOWHERE, so image pulls fail until you run
container-check:   sudo rm /etc/systemd/system/docker.service.d/wb-marker.conf && sudo systemctl daemon-reload && sudo systemctl restart docker
container-check: To undo the rest: sudo rm /etc/systemd/system/user@.service.d/delegate.conf, sudo systemctl daemon-reload and,
container-check: if lingering was off before, sudo loginctl disable-linger <user>.
container-check: ONLY THE TEST PROCESS PUTS THE /etc/hosts LINES, THE ADDRESS ON lo AND THE SETTING BACK. If it is killed (kill -9), a power cut,
container-check: or it hits a limit, they stay; a test whose undo fails prints "NOT RESTORED" with the command. A restart puts back the
container-check: address and the setting but does not clean /etc/hosts, so run
container-check:   sudo sed -i '/ h[0-9a-f]\{32\}\.test$/d' /etc/hosts
container-check: To put the address and the setting back without a restart (the old value of the setting is usually 1024):
container-check:   sudo ip addr del 198.51.100.53/32 dev lo
container-check:   sudo sysctl -w net.ipv4.ip_unprivileged_port_start=<the old value>
TEXT

for tool in jq curl python3 tar awk od git; do
  command -v "$tool" >/dev/null 2>&1 || die "NOT RUN: $tool not found"
done
# The ignored-files tests use git; reftable needs 2.45. Printed, and a missing or older git is a failure, never a pass.
git_line=$(git --version 2>&1 | head -n 1)
echo "container-check: git: $git_line"
git_nums=$(printf '%s' "$git_line" | sed -nE 's/^git version ([0-9]+)\.([0-9]+).*/\1 \2/p')
[ -n "$git_nums" ] || die "NOT RUN: cannot read the version of git ($git_line)"
read -r git_major git_minor <<<"$git_nums"
{ [ "$git_major" -gt 2 ] || { [ "$git_major" -eq 2 ] && [ "$git_minor" -ge 45 ]; }; } || die "NOT RUN: git 2.45 or newer is needed (reftable), this is $git_line"

cd "$(dirname "${BASH_SOURCE[0]}")/.."
repo=$PWD
uid=$(id -u)
gid=$(id -g)
tests_dir=$repo/crates/wb-acceptance/tests
tests_file=$tests_dir/d_container.rs
# The failpoints builds (daemon, worker, fake agent) live in the acceptance directory, where the tests look for them;
# the normal builds have a folder of their own, so that the two never overwrite each other.
target="$repo/target/wb-acceptance"
normal_target="$repo/target/container-normal"
worker_fault="$target/debug/wb-worker"
worker_normal="$normal_target/debug/wb-worker"
fake_agent="$target/debug/wb-fake-agent"
daemon_fault="$target/debug/wb-daemon"
examples="$repo/target/debug/examples"
PATH_CLEAN=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin

# shellcheck source=scripts/switch-texts.sh
. scripts/switch-texts.sh

work=$(mktemp -d /tmp/wb-ck.XXXXXX)
chmod 0755 "$work"
trap 'rm -rf "$work"' EXIT

# ---------------------------------------------------------------- the tests that this script must run

# The names are read from the test file; the count is checked, so that a missing, renamed or extra test is a failure
# of the run and not a smaller run. Eight keys t10d01 .. t10d08, t10d06b_ (the same criterion as t10d06, with a worker that
# does not ignore its stdin), the one without a criterion, and the two keys of the ignored-files task (t10i01_, t10i03c_),
# the two of WB-012 part A (t12a02k_, t12a10c_) and the two of part E (t12e07k_, t12e10k_): 16 in all, so 32 with the two
# runtimes.
limits_test=t10d_the_limits_of_memory_and_of_the_size_of_a_file_hold
test_names=()
if [ -f "$tests_file" ]; then
  mapfile -t test_names < <(awk '/^#\[ignore = "job sandbox-container/ { f = 1; next } f && /^(async )?fn / { sub(/^(async )?fn /, ""); sub(/\(.*/, ""); print; f = 0 }' "$tests_file")
fi
check_test_list() {
  local n all i
  [ -f "$tests_file" ] || { echo "container-check: NOT RUN: $tests_file does not exist (task D-07), so no key of 10D-01 .. 10D-08 can run. This is a failure, not a pass"; return 1; }
  [ "${#test_names[@]}" -eq 16 ] || { echo "container-check: expected 16 ignored tests of the job in d_container.rs, found ${#test_names[@]}"; return 1; }
  all=$(grep -cE '^(async )?fn (t10[di]|t12a02k_|t12a10c_|t12e07k_|t12e10k_)' "$tests_file")
  [ "$all" -eq 16 ] || { echo "container-check: d_container.rs has $all tests named t10d..., t10i..., t12a02k_, t12a10c_, t12e07k_ or t12e10k_, expected 16: a test outside the list would never run here"; return 1; }
  for i in 01 03c; do
    n=$(printf '%s\n' "${test_names[@]}" | grep -c "^t10i${i}_")
    [ "$n" -eq 1 ] || { echo "container-check: key t10i${i}_ has $n tests, expected exactly 1"; return 1; }
  done
  for i in t12a02k t12a10c t10d06b t12e07k t12e10k; do
    n=$(printf '%s\n' "${test_names[@]}" | grep -c "^${i}_")
    [ "$n" -eq 1 ] || { echo "container-check: key ${i}_ has $n tests, expected exactly 1"; return 1; }
  done
  for i in 1 2 3 4 5 6 7 8; do
    n=$(printf '%s\n' "${test_names[@]}" | grep -c "^t10d0${i}_")
    [ "$n" -eq 1 ] || { echo "container-check: key 10D-0$i has $n tests, expected exactly 1"; return 1; }
  done
  n=$(printf '%s\n' "${test_names[@]}" | grep -cx "$limits_test")
  [ "$n" -eq 1 ] || { echo "container-check: the test $limits_test is missing"; return 1; }
  return 0
}
step "the list of tests"
if check_test_list; then
  printf 'container-check: test: %s\n' "${test_names[@]}"
else
  # Nothing is built before this is clear: the run would count nothing.
  die "no complete list of tests; see the line above"
fi

# ---------------------------------------------------------------- 1. build

step "cargo build: wb-daemon, wb-worker (failpoints), wb-worker (normal), wb-fake-agent, the examples"
cargo build -q -p wb-daemon --features failpoints --target-dir "$target" || die "build of wb-daemon (failpoints) failed"
cargo build -q -p wb-worker --features failpoints --target-dir "$target" || die "build of wb-worker (failpoints) failed"
cargo build -q -p wb-worker --target-dir "$normal_target" || die "build of wb-worker (normal) failed"
cargo build -q -p wb-fake-agent --target-dir "$target" || die "build of wb-fake-agent failed"
# The examples go into the default target folder: refuse (10C-16) and fake_worker (the deaf worker).
cargo build -q -p wb-acceptance --examples || die "build of the examples of wb-acceptance failed"
# The test programs are compiled once here, before the two runtimes work at the same time: two cargo runs would wait for
# each other's lock on the same files.
cargo test -q -p wb-acceptance --test d_container --no-run || die "the test d_container does not compile"
probe_test=container_probe_passes
if [ -f "$repo/crates/wb-daemon/tests/$probe_test.rs" ]; then
  cargo test -q -p wb-daemon --test "$probe_test" --no-run || die "the test $probe_test does not compile"
fi
for f in "$daemon_fault" "$worker_fault" "$worker_normal" "$fake_agent" "$examples/refuse" "$examples/fake_worker"; do
  [ -x "$f" ] || die "the build did not make $f"
done

# The two builds of the worker are what they should be: the normal one holds none of the test-only texts and the
# failpoints build holds every control. A normal build with a switch, or a "fault" build without one, would make every key
# below mean nothing.
while IFS= read -r text; do
  if grep -a -q -F -e "$text" "$worker_normal"; then die "the normal build of wb-worker holds the test-only text '$text'"; fi
done < <(switch_texts wb-worker)
while IFS= read -r text; do
  grep -a -q -F -e "$text" "$worker_fault" || die "the failpoints build of wb-worker lacks the text '$text'"
done < <(switch_controls wb-worker)

# ---------------------------------------------------------------- 2. the machine

step "machine"
uname -srvm
sed -n 's/^PRETTY_NAME=//p' /etc/os-release 2>/dev/null
echo "user: $(id -un) uid $uid"
echo "lsm: $(cat /sys/kernel/security/lsm 2>/dev/null || echo 'cannot read')"
echo "cgroup file system: $(stat -fc %T /sys/fs/cgroup 2>/dev/null || echo unknown) (cgroup2fs is cgroup v2)"
for k in kernel.apparmor_restrict_unprivileged_userns user.max_user_namespaces kernel.yama.ptrace_scope; do
  echo "$k = $(sysctl -n "$k" 2>/dev/null || echo 'absent')"
done
echo "podman: $(podman --version 2>&1 | head -n 1)"
echo "docker: $(docker --version 2>&1 | head -n 1)"
echo "disk:"
df -h / /mnt "$repo" 2>/dev/null || df -h /

# ---------------------------------------------------------------- 3. one runtime

RT=
SOCK=
MARKER=wbproxymarker$RANDOM$RANDOM

# engine <args>: the command line of the runtime RT, in the environment that it needs and nothing else.
engine() {
  case "$RT" in
    podman) env -i PATH="$PATH_CLEAN" HOME="$HOME" XDG_RUNTIME_DIR="/run/user/$uid" DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$uid/bus" podman "$@" ;;
    docker) docker "$@" ;;
  esac
}

# api <METHOD> <path> [json file]: sets API_CODE and API_BODY. The Engine API of the socket, as the tests and the daemon use it.
API_CODE=
API_BODY=
api() {
  local method=$1 path=$2 data=${3:-} out
  local args=(-sS --max-time "${API_TIMEOUT:-60}" --unix-socket "$SOCK" -X "$method" -w '\n%{http_code}')
  if [ -n "$data" ]; then args+=(-H 'Content-Type: application/json' --data-binary "@$data"); fi
  out=$(curl "${args[@]}" "http://d$path" 2>&1)
  API_CODE=${out##*$'\n'}
  API_BODY=${out%$'\n'*}
}
msg_of() { printf '%s' "$API_BODY" | jq -r '.message // .cause // .' 2>/dev/null | head -c 300; }

# engine_id <hex>: the form that the runtime takes in a call (podman: without the prefix)
engine_id() { if [ "$RT" = podman ]; then say "${1#sha256:}"; else say "sha256:${1#sha256:}"; fi; }
# local_ref <name:tag>: how a Containerfile names a local image
local_ref() { if [ "$RT" = podman ]; then say "localhost/$1"; else say "$1"; fi; }

setup_podman() {
  command -v podman >/dev/null 2>&1 || { fail "podman: not installed on this image"; return 1; }
  local mgr="/sys/fs/cgroup/user.slice/user-$uid.slice/user@$uid.service" waited=0
  sudo loginctl enable-linger "$(id -un)" >/dev/null 2>&1
  while [ ! -S "/run/user/$uid/bus" ] && [ "$waited" -lt 30 ]; do sleep 1; waited=$((waited + 1)); done
  echo "podman: user manager controllers before delegation: $(cat "$mgr/cgroup.controllers" 2>/dev/null || echo 'cannot read')"
  sudo mkdir -p /etc/systemd/system/user@.service.d
  printf '[Service]\nDelegate=cpu cpuset io memory pids\n' | sudo tee /etc/systemd/system/user@.service.d/delegate.conf >/dev/null
  sudo systemctl daemon-reload >/dev/null 2>&1
  sudo systemctl restart "user@$uid.service" >/dev/null 2>&1
  waited=0
  while [ ! -S "/run/user/$uid/bus" ] && [ "$waited" -lt 30 ]; do sleep 1; waited=$((waited + 1)); done
  echo "podman: user manager controllers after delegation: $(cat "$mgr/cgroup.controllers" 2>/dev/null || echo 'cannot read')"
  SOCK=/run/user/$uid/podman/podman.sock
  mkdir -p "/run/user/$uid/podman"
  # The service has a proxy variable with the marker: the tests look for it in everything the runtime tells.
  if ! XDG_RUNTIME_DIR="/run/user/$uid" DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$uid/bus" \
    systemd-run --user --quiet --unit=wb-container-podman --property=Delegate=yes \
    env -i PATH="$PATH_CLEAN" HOME="$HOME" XDG_RUNTIME_DIR="/run/user/$uid" DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$uid/bus" \
    "HTTP_PROXY=http://$MARKER.invalid:3128" podman system service --time=0 "unix://$SOCK" >/dev/null 2>&1; then
    fail "podman: the service did not start as a systemd user unit"
    return 1
  fi
  waited=0
  while [ ! -S "$SOCK" ] && [ "$waited" -lt 30 ]; do sleep 1; waited=$((waited + 1)); done
  [ -S "$SOCK" ] || { fail "podman: no socket at $SOCK"; return 1; }
  echo "podman: $(podman --version 2>&1 | head -n 1); socket $SOCK; service has a proxy variable with the marker"
}

setup_docker() {
  command -v docker >/dev/null 2>&1 || { fail "docker: not installed on this image"; return 1; }
  # The service gets the same kind of proxy variable. This restarts the Docker service of the runner (thrown away afterwards).
  sudo mkdir -p /etc/systemd/system/docker.service.d
  printf '[Service]\nEnvironment="HTTP_PROXY=http://%s.invalid:3128"\n' "$MARKER" | sudo tee /etc/systemd/system/docker.service.d/wb-marker.conf >/dev/null
  sudo systemctl daemon-reload >/dev/null 2>&1
  sudo systemctl restart docker >/dev/null 2>&1
  local waited=0
  while ! docker info >/dev/null 2>&1 && [ "$waited" -lt 60 ]; do sleep 1; waited=$((waited + 1)); done
  docker info >/dev/null 2>&1 || { fail "docker: the daemon does not answer to the runner user after the restart (no access to the socket, or it did not start)"; return 1; }
  SOCK=/var/run/docker.sock
  [ -S "$SOCK" ] || { fail "docker: no socket at $SOCK"; return 1; }
  echo "docker: $(docker --version 2>&1 | head -n 1); server $(docker version --format '{{.Server.Version}}' 2>/dev/null); socket $SOCK; service has a proxy variable with the marker"
}

# ---- images

BASE_REF=$(grep -m1 -oE 'debian:trixie-slim@sha256:[0-9a-f]{64}' Dockerfile)
IMG_PRODUCT=
IMG_PROBE=
IMG_GOOD=
IMG_NOFILTER=
IMG_DUMPABLE=
IMG_DEAF=
IMG_SPARE=
IMG_FAKE=

# run_build <label> <build.sh arguments after the engine...>: sets BUILT (the id without prefix); the output of the
# engine is kept in the work folder and its end is shown on a failure
BUILT=
run_build() {
  local label=$1 out rc
  shift
  out=$work/build-$label-$RT
  env -i PATH="$work/shim-$RT:$PATH_CLEAN" HOME="$HOME" "$repo/deploy/worker-image/build.sh" "$RT" "$@" >"$out.out" 2>"$out.err"
  rc=$?
  BUILT=$(sed -n 's/^image = "sha256:\([0-9a-f]\{64\}\)"$/\1/p' "$out.out")
  if [ "$rc" -ne 0 ] || [ -z "$BUILT" ]; then
    fail "$RT: build.sh $label exit $rc; the end of what it and the engine said:"
    tail -n 15 "$out.err" | cut -c1-300
    BUILT=
    return 1
  fi
  echo "container-check: $RT: image $label = sha256:$BUILT"
}

# layer <name> <base ref> <context folder>: the Containerfile of the folder, built on top of the base; sets BUILT
layer() {
  local name=$1 ctx=$3 flags=()
  [ "$RT" != podman ] || flags=(--pull=never --identity-label=false)
  # the Containerfile of the layer starts with the base
  { printf 'FROM %s\n' "$2"; cat "$ctx/Containerfile.tail"; } >"$ctx/Containerfile"
  if ! engine build "${flags[@]}" --iidfile "$ctx/iid" -f "$ctx/Containerfile" "$ctx" >"$ctx/build.log" 2>&1; then
    fail "$RT: the layer $name did not build; the end of the log:"
    tail -n 15 "$ctx/build.log" | cut -c1-300
    BUILT=
    return 1
  fi
  BUILT=$(sed 's/^sha256://' "$ctx/iid")
  engine tag "$BUILT" "$name:${BUILT:0:12}" >/dev/null 2>&1
  echo "container-check: $RT: image $name = sha256:$BUILT"
}

# A variant replaces the file wb-worker and never the entrypoint (images.rs). The script of a switch, and the deaf one:
write_switch_script() { # <file> <flag>
  # shellcheck disable=SC2016  # the text of a script for the image
  printf '#!/bin/sh\ncase "$1" in run|--self-check) exec /usr/local/bin/wb-worker.real "$@" %s ;; esac\nexec /usr/local/bin/wb-worker.real "$@"\n' "$2" >"$1"
  chmod 0755 "$1"
}
write_deaf_script() {
  # shellcheck disable=SC2016  # the text of a script for the image
  printf '#!/bin/sh\ncase "$1" in run) exec /usr/local/bin/wb-fake-worker "$@" ;; esac\nexec /usr/local/bin/wb-worker.real "$@"\n' >"$1"
  chmod 0755 "$1"
}

build_images() {
  local ctx fake_ref refuse_ref
  mkdir -p "$work/shim-$RT"
  case "$RT" in
    podman) printf '#!/bin/sh\nexec env -i PATH=%s HOME=%s XDG_RUNTIME_DIR=/run/user/%s DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/%s/bus %s "$@"\n' "$PATH_CLEAN" "$HOME" "$uid" "$uid" "$(command -v podman)" >"$work/shim-$RT/podman"; chmod 0755 "$work/shim-$RT/podman" ;;
  esac
  # The pinned Debian image is pulled by its full name first: the recipes name it as `debian:trixie-slim@sha256:...`.
  if ! engine pull -q "docker.io/library/$BASE_REF" >"$work/pull-$RT.log" 2>&1; then
    fail "$RT: pull of the pinned Debian image failed: $(tail -n 2 "$work/pull-$RT.log" | tr '\n' ' ')"
    return 1
  fi
  run_build product "$worker_normal" || return 1
  IMG_PRODUCT=$BUILT
  run_build fake "$worker_normal" fake "$fake_agent" || return 1
  IMG_FAKE=$BUILT
  run_build probe "$worker_normal" probe || return 1
  IMG_PROBE=$BUILT
  fake_ref=$(local_ref "wb-worker-test-fake:${IMG_FAKE:0:12}")

  # WB_CONTAINER_IMAGE: test-fake plus examples/refuse
  ctx=$work/ctx-refuse-$RT
  mkdir -p "$ctx"
  install -m 0755 "$examples/refuse" "$ctx/refuse"
  printf 'COPY refuse /opt/wb/test/refuse\n' >"$ctx/Containerfile.tail"
  layer wb-worker-test-refuse "$fake_ref" "$ctx" || return 1
  IMG_GOOD=$BUILT
  refuse_ref=$(local_ref "wb-worker-test-refuse:${IMG_GOOD:0:12}")

  # the two switch variants: the failpoints worker at wb-worker.real, and a script as wb-worker
  for v in no-filter dumpable; do
    ctx=$work/ctx-$v-$RT
    mkdir -p "$ctx"
    install -m 0755 "$worker_fault" "$ctx/wb-worker.real"
    case "$v" in
      no-filter) write_switch_script "$ctx/wb-worker" --failpoint-no-filter ;;
      dumpable) write_switch_script "$ctx/wb-worker" --failpoint-keep-dumpable ;;
    esac
    printf 'COPY wb-worker.real /usr/local/bin/wb-worker.real\nCOPY wb-worker /usr/local/bin/wb-worker\n' >"$ctx/Containerfile.tail"
    layer "wb-worker-test-$v" "$refuse_ref" "$ctx" || return 1
    case "$v" in no-filter) IMG_NOFILTER=$BUILT ;; dumpable) IMG_DUMPABLE=$BUILT ;; esac
  done

  # the deaf worker: the normal worker at wb-worker.real, fake_worker at wb-fake-worker, a script as wb-worker
  ctx=$work/ctx-deaf-$RT
  mkdir -p "$ctx"
  install -m 0755 "$worker_normal" "$ctx/wb-worker.real"
  install -m 0755 "$examples/fake_worker" "$ctx/wb-fake-worker"
  write_deaf_script "$ctx/wb-worker"
  printf 'COPY wb-worker.real /usr/local/bin/wb-worker.real\nCOPY wb-fake-worker /usr/local/bin/wb-fake-worker\nCOPY wb-worker /usr/local/bin/wb-worker\n' >"$ctx/Containerfile.tail"
  layer wb-worker-test-deaf "$refuse_ref" "$ctx" || return 1
  IMG_DEAF=$BUILT

  # the spare image: one more file with content of its own, so that its id is its own
  ctx=$work/ctx-spare-$RT
  mkdir -p "$ctx"
  head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n' >"$ctx/spare"
  chmod 0644 "$ctx/spare"
  printf 'COPY spare /opt/wb/test/spare\n' >"$ctx/Containerfile.tail"
  layer wb-worker-test-spare "$refuse_ref" "$ctx" || return 1
  IMG_SPARE=$BUILT
}

# check_config <label> <hex id>: what the recipe fixes (1.7) and a layer must keep
check_config() {
  local label=$1 id=$2 doc bad
  doc=$(engine image inspect "$id" 2>/dev/null | jq -c '.[0].Config')
  [ -n "$doc" ] || { fail "$RT: $label: no inspect document for sha256:$id"; return 1; }
  bad=$(printf '%s' "$doc" | jq -r '[
      (if .Entrypoint == ["/usr/local/bin/wb-worker"] then empty else "Entrypoint " + (.Entrypoint | tostring) end),
      (if .User == "65534:65534" then empty else "User " + (.User | tostring) end),
      (if (.Cmd // []) == [] then empty else "Cmd " + (.Cmd | tostring) end),
      (if (.Volumes // {}) == {} then empty else "Volumes " + (.Volumes | tostring) end),
      (if .Healthcheck == null then empty else "Healthcheck" end),
      (if (.Labels // {}) == {} then empty else "Labels " + (.Labels | tostring) end)
    ] | join("; ")')
  if [ -n "$bad" ]; then fail "$RT: $label: the image config is not what the recipe fixes: $bad"; else echo "container-check: $RT: $label: entrypoint, user 65534:65534, no Cmd, Volumes, Healthcheck or Labels"; fi
}

# ---- ad-hoc containers with the options of 1.3 (the daemon is not involved)

# adhoc <label> <hex image> <script> [extra mounts, a JSON array] [extra tmpfs, a JSON object of texts]: runs the script in
# /bin/sh as the worker's user, in a container with the options of 1.3 (binds as typed Mounts, tmpfs as texts in
# HostConfig.Tmpfs with notmpcopyup on podman, closed places, home file, limits, no network); the files that it writes go
# to $work/adhoc-<label>-<rt>/out. Sets ADHOC_RC (the exit code) and ADHOC_DIR.
ADHOC_RC=
ADHOC_DIR=
adhoc() {
  local label=$1 img=$2 script=$3 extra=${4:-[]} extra_tmpfs=${5:-{\}} name userns='' id word=''
  name=wb-ck-$label-$RT
  ADHOC_DIR=$work/adhoc-$label-$RT
  ADHOC_RC=
  mkdir -p "$ADHOC_DIR/out" "$ADHOC_DIR/home/.claude" "$ADHOC_DIR/repo-agent-config"
  : >"$ADHOC_DIR/home/.claude/settings.json"
  # Podman copies what lies below a tmpfs into it (tmpcopyup); Docker never does and refuses the word (1.3).
  if [ "$RT" = podman ]; then userns=keep-id; word=,notmpcopyup; fi
  jq -n --arg image "$(engine_id "$img")" --arg user "$uid:$gid" --arg dir "$ADHOC_DIR" --arg name "$name" \
    --arg userns "$userns" --arg word "$word" --arg script "$script" --argjson extra "$extra" --argjson extra_tmpfs "$extra_tmpfs" '
    { Image: $image, Entrypoint: ["/bin/sh", "-c"], Cmd: [$script], User: $user, WorkingDir: "/work",
      Env: ["PATH=/usr/local/bin:/usr/bin:/bin", "WB_OUTPUT_DIR=/work/out"],
      Labels: {"wb.node_id": "check", "wb.boot_id": "check", "wb.worker_id": $name, "wb.execution_id": "check"},
      OpenStdin: true, StdinOnce: true, Tty: false,
      HostConfig: {
        ReadonlyRootfs: true, CapDrop: ["ALL"], SecurityOpt: ["no-new-privileges"], Privileged: false,
        NetworkMode: "none", IpcMode: "none", Memory: 268435456, MemorySwap: 268435456, PidsLimit: 416,
        LogConfig: {Type: "none"}, Init: false, AutoRemove: false, RestartPolicy: {Name: "no"},
        Tmpfs: ({
          "/tmp": ("rw,size=64m,mode=1777" + $word),
          "/work/repo-agent-config": ("ro,size=4k,mode=000" + $word),
          "/var/tmp": ("ro,size=4k,mode=0755" + $word),
          "/dev/mqueue": ("ro,size=4k,mode=0755" + $word) } + $extra_tmpfs),
        Mounts: ([
          {Type: "bind", Source: $dir, Target: "/work", ReadOnly: false},
          {Type: "bind", Source: ($dir + "/home"), Target: "/work/home", ReadOnly: false},
          {Type: "bind", Source: ($dir + "/home/.claude"), Target: "/work/home/.claude", ReadOnly: false},
          {Type: "bind", Source: ($dir + "/home/.claude/settings.json"), Target: "/work/home/.claude/settings.json", ReadOnly: true}
        ] + $extra) } }
    | if $userns != "" then .HostConfig.UsernsMode = $userns else . end' >"$ADHOC_DIR/create.json"
  api POST "/containers/create?name=$name" "$ADHOC_DIR/create.json"
  if [ "$API_CODE" != 201 ]; then fail "$RT: $label: create: HTTP $API_CODE $(msg_of)"; return 1; fi
  id=$(printf '%s' "$API_BODY" | jq -r .Id)
  api POST "/containers/$id/start"
  if [ "$API_CODE" != 204 ]; then
    fail "$RT: $label: start: HTTP $API_CODE $(msg_of)"
    api DELETE "/containers/$id?force=true"
    return 1
  fi
  API_TIMEOUT=120 api POST "/containers/$id/wait?condition=not-running"
  api GET "/containers/$id/json"
  ADHOC_RC=$(printf '%s' "$API_BODY" | jq -r '.State.ExitCode')
  api DELETE "/containers/$id?force=true"
}

# The listing script: every folder and file that this user can write (the trees of /proc and /sys left out), and each
# top-level folder that 1.4 does not name: empty, closed to this user, or open.
# shellcheck disable=SC2016  # the text is a script for the container
LIST_SCRIPT='
echo "user: $(id)" >/work/out/user
find / \( -path /proc -o -path /sys \) -prune -o \( -type d -o -type f \) -writable -print 2>/dev/null | sort >/work/out/writable
for p in /dev/null /dev/zero /dev/full /dev/random /dev/urandom /dev/tty; do echo "$p $(stat -c "%F %t:%T" "$p" 2>&1)"; done >/work/out/devs
for d in /*; do
  [ -d "$d" ] && [ ! -L "$d" ] || continue
  case "$d" in /etc | /opt | /var | /run | /sys | /proc | /dev | /tmp | /work | /usr) continue ;; esac
  if ! ls -A "$d" >/work/out/ls 2>/dev/null; then echo "TOP $d closed"
  elif [ -s /work/out/ls ]; then echo "TOP $d OPEN: $(tr "\n" " " </work/out/ls | head -c 120)"
  else echo "TOP $d empty"; fi
done >/work/out/top
'

# ck_listing <label> <hex image>: the list of writable places and the top-level folders, and the control that proves that
# the search finds what it should: a container of the same image with a writable tmpfs at /wb-control and a file under /srv
ck_listing() {
  local label=$1 img=$2 d bad open ctl
  step "$RT: writable places of the worker's user, $label"
  adhoc "list-$label" "$img" "$LIST_SCRIPT" || return 1
  d=$ADHOC_DIR
  [ "$ADHOC_RC" = 0 ] || { fail "$RT: $label: the listing script ended with $ADHOC_RC"; return 1; }
  echo "container-check: $RT: $label: $(cat "$d/out/user")"
  echo "container-check: $RT: $label: $(wc -l <"$d/out/writable" | tr -d ' ') writable places in all; the ones outside /tmp and /work:"
  bad=$(grep -vE '^(/tmp|/work)(/|$)' "$d/out/writable")
  # Podman binds six devices into /dev one by one (Docker makes them itself). Exactly these six are allowed, and only when
  # each is a character device with the number that the kernel gives it (major:minor in hex, as stat prints them); anything
  # else below /dev stays a failure.
  echo "container-check: $RT: $label: the six devices, as the worker sees them: $(tr '\n' ';' <"$d/out/devs")"
  local dev expect
  for dev in null:1:3 zero:1:5 full:1:7 random:1:8 urandom:1:9 tty:5:0; do
    expect="/dev/${dev%%:*} character special file ${dev#*:}"
    if grep -qxF "$expect" "$d/out/devs"; then bad=$(printf '%s\n' "$bad" | grep -vxF "/dev/${dev%%:*}"); fi
  done
  printf '%s\n' "$bad" | sed 's/^/  /'
  echo "container-check: $RT: $label: top-level folders:"
  sed 's/^/  /' "$d/out/top"
  open=$(grep -c ' OPEN' "$d/out/top")
  if [ -n "$bad" ]; then fail "$RT: $label: the worker's user can write outside /tmp and /work (list above)"; fi
  if [ "$open" -ne 0 ]; then fail "$RT: $label: a top-level folder that 1.4 does not name is neither empty nor closed (list above)"; fi
  # /tmp must be in the list: it is the proof that the search finds a writable place at all
  grep -qx '/tmp' "$d/out/writable" || fail "$RT: $label: /tmp is not in the list of writable places; the search does not work"
  # the control
  ctl=$work/control-file-$RT
  say "control" >"$ctl"
  adhoc "listctl-$label" "$img" "$LIST_SCRIPT" "$(jq -nc --arg f "$ctl" '[{Type: "bind", Source: $f, Target: "/srv/wb-control-file", ReadOnly: true}]')" '{"/wb-control": "rw,size=4k"}' || return 1
  if grep -qx '/wb-control' "$ADHOC_DIR/out/writable" && grep -q '^TOP /srv OPEN' "$ADHOC_DIR/out/top"; then
    echo "container-check: $RT: $label: control: a writable tmpfs and a file under /srv are found by the same search"
  else
    fail "$RT: $label: control failed: the search did not find a writable /wb-control or a non-empty /srv that it was given"
  fi
}

# ck_texts <label> <hex image> <file in the image> <found|absent>: for each text of scripts/switch-texts.sh, in the file of
# the image, from inside
ck_texts() {
  local label=$1 img=$2 file=$3 want=$4 list texts=() quoted n_wrong script
  if [ "$want" = absent ]; then list=switch_texts; else list=switch_controls; fi
  mapfile -t texts < <($list wb-worker)
  quoted=$(printf '%q ' "${texts[@]}")
  # the texts are in the script itself, so that no file of the host has to be mounted
  script="for t in $quoted; do if grep -a -q -F -e \"\$t\" $file; then echo \"found \$t\"; else echo \"absent \$t\"; fi; done >/work/out/result; test -f $file"
  adhoc "texts-$label" "$img" "$script" || return 1
  [ "$ADHOC_RC" = 0 ] || { fail "$RT: $label: $file is not in the image, or the search did not run (exit $ADHOC_RC)"; return 1; }
  n_wrong=$(grep -vc "^$want " "$ADHOC_DIR/out/result")
  if [ "$n_wrong" -eq 0 ] && [ -s "$ADHOC_DIR/out/result" ]; then
    echo "container-check: $RT: $label: every text of the list is $want in $file (${#texts[@]} texts)"
  else
    fail "$RT: $label: $n_wrong text(s) are not $want in $file: $(grep -v "^$want " "$ADHOC_DIR/out/result" | tr '\n' ';')"
  fi
}

# ---- the tests, one at a time

# leftovers: the containers that carry a node label, made by a test and not removed (10D-06 leaves a foreign one on purpose)
sweep() {
  local ids id n=0
  api GET '/containers/json?all=true&filters=%7B%22label%22%3A%5B%22wb.node_id%22%5D%7D'
  ids=$(printf '%s' "$API_BODY" | jq -r '.[]?.Id' 2>/dev/null)
  for id in $ids; do
    api DELETE "/containers/$id?force=true"
    n=$((n + 1))
  done
  [ "$n" -eq 0 ] || echo "container-check: $RT: removed $n container(s) that the last test left behind"
}

n_pass=0
n_fail=0
n_missing=0
summary=""

run_tests() {
  local name verdict rc passed log
  for name in "${test_names[@]}"; do
    step "$RT: $name"
    sweep
    log=$work/test-$RT-$name.log
    # to a file, not a pipe, so that a helper process that outlives a test cannot hang the step; shown afterwards
    # shellcheck source=/dev/null
    if (. "$work/env.$RT" && timeout --kill-after=30 900 cargo test -p wb-acceptance --test d_container -- --include-ignored --exact "$name" --test-threads=1 --nocapture >"$log" 2>&1); then rc=0; else rc=$?; fi
    cat "$log"
    passed=$(sed -nE 's/^test result: [A-Za-z]+\. ([0-9]+) passed.*/\1/p' "$log" | awk '{ n += $1 } END { print n + 0 }')
    if [ "$rc" -eq 0 ] && [ "$passed" -eq 1 ]; then
      verdict=PASS
      n_pass=$((n_pass + 1))
    elif [ "$rc" -eq 0 ] && [ "$passed" -eq 0 ]; then
      verdict="MISSING (no test ran: skipped or filtered out)"
      n_missing=$((n_missing + 1))
    else
      verdict="FAIL (rc=$rc, $passed passed)"
      n_fail=$((n_fail + 1))
      api GET '/containers/json?all=true'
      echo "container-check: $RT: containers after the failure: $(printf '%s' "$API_BODY" | jq -c '[.[]? | {n: (.Names | join(",")), s: .State}]' 2>/dev/null)"
    fi
    echo "container-check: TEST $RT $name $verdict"
    summary="$summary$RT $name $verdict"$'\n'
  done
}

# prepare_runtime <runtime>: the service of the runtime and the facts about it. It changes the machine, so it runs here, one
# runtime after the other, before the two work at the same time. A marker file says that the runtime is ready.
prepare_runtime() {
  RT=$1
  step "runtime $RT"
  if [ "$RT" = podman ]; then setup_podman || return 1; else setup_docker || return 1; fi
  # How the runtime names itself over its socket: D-03 recognises the runtime by these names. Facts, no judgement.
  api GET /version
  echo "container-check: $RT: GET /version: HTTP $API_CODE, whole body: $(printf '%s' "$API_BODY" | jq -c . 2>/dev/null || printf '%s' "$API_BODY" | head -c 2000)"
  api GET /info
  echo "container-check: $RT: GET /info: HTTP $API_CODE, fields: $(printf '%s' "$API_BODY" | jq -c '{OSType, Name, SecurityOptions, CgroupVersion, CgroupDriver, NCPU}' 2>/dev/null || echo 'not JSON')"
  printf '%s\n' "$SOCK" >"$work/sock.$RT"
}

# probe_first: the probe test with the test build of the daemon and the images of this runtime, before any key. 0: the
# profile is reported; 1: not (the log of the test is shown: it holds the log of the daemon and the reason from `status`).
probe_first() {
  local log=$work/probe-$RT.log rc passed
  step "$RT: $probe_test first (the test build of the daemon)"
  if [ ! -f "$repo/crates/wb-daemon/tests/$probe_test.rs" ]; then
    echo "container-check: $RT: NOT RUN: crates/wb-daemon/tests/$probe_test.rs does not exist (task D-03), so it cannot be said that the profile is reported"
    return 1
  fi
  # shellcheck source=/dev/null
  if (. "$work/env.$RT" && timeout --kill-after=30 300 cargo test -p wb-daemon --test "$probe_test" -- --include-ignored --exact "$probe_test" --test-threads=1 --nocapture >"$log" 2>&1); then rc=0; else rc=$?; fi
  cat "$log"
  passed=$(sed -nE 's/^test result: [A-Za-z]+\. ([0-9]+) passed.*/\1/p' "$log" | awk '{ n += $1 } END { print n + 0 }')
  if [ "$rc" -eq 0 ] && [ "$passed" -eq 1 ]; then
    echo "container-check: $RT: $probe_test PASS: the profile is reported; the tests follow"
    return 0
  fi
  echo "container-check: $RT: $probe_test FAIL (rc=$rc, $passed passed): the profile is not reported; the log of the daemon and the reason from status are in the output of the test above"
  return 1
}

tests_done=0
# work_runtime: everything after the service, for the runtime RT. Runs in a subshell: its counters are written to
# $work/res.$RT at its end, whatever happened.
work_runtime() {
  inner_runtime
  local name
  if [ "$tests_done" -ne 1 ]; then
    # nothing got as far as the tests: each of them is NOT RUN, and counts as missing
    for name in "${test_names[@]}"; do
      echo "container-check: TEST $RT $name NOT RUN (the runtime did not get as far as the tests; see the FAIL lines)"
      summary="$summary$RT $name NOT RUN"$'\n'
      n_missing=$((n_missing + 1))
    done
  fi
  printf '%s %s %s %s\n' "$n_pass" "$n_fail" "$n_missing" "$fails" >"$work/res.$RT"
  printf '%s' "$summary" >"$work/sum.$RT"
}

inner_runtime() {
  local name
  build_images || return 1
  check_config product "$IMG_PRODUCT"
  check_config fake "$IMG_FAKE"
  check_config probe "$IMG_PROBE"
  check_config refuse "$IMG_GOOD"
  check_config no-filter "$IMG_NOFILTER"
  check_config dumpable "$IMG_DUMPABLE"
  check_config deaf "$IMG_DEAF"
  check_config spare "$IMG_SPARE"
  # no test-only text in the product image; the control: the failpoints worker of the no-filter image holds each of them
  ck_texts product "$IMG_PRODUCT" /usr/local/bin/wb-worker absent
  ck_texts control-no-filter "$IMG_NOFILTER" /usr/local/bin/wb-worker.real found
  # the same for the worker of the image that the last step uses
  ck_texts good "$IMG_GOOD" /usr/local/bin/wb-worker absent
  ck_listing product "$IMG_PRODUCT"
  ck_listing good "$IMG_GOOD"
  # what the tests read
  {
    printf 'export WB_CONTAINER_RUNTIME=%s\n' "$RT"
    printf 'export WB_CONTAINER_SOCKET=%s\n' "$SOCK"
    printf 'export WB_CONTAINER_PROXY_MARKER=%s\n' "$MARKER"
    printf 'export WB_CONTAINER_IMAGE=sha256:%s\n' "$IMG_GOOD"
    printf 'export WB_CONTAINER_PROBE_IMAGE=sha256:%s\n' "$IMG_PROBE"
    printf 'export WB_CONTAINER_NO_FILTER_IMAGE=sha256:%s\n' "$IMG_NOFILTER"
    printf 'export WB_CONTAINER_DUMPABLE_IMAGE=sha256:%s\n' "$IMG_DUMPABLE"
    printf 'export WB_CONTAINER_DEAF_IMAGE=sha256:%s\n' "$IMG_DEAF"
    printf 'export WB_CONTAINER_SPARE_IMAGE=sha256:%s\n' "$IMG_SPARE"
    printf 'export WB_DAEMON_BIN=%s\n' "$daemon_fault"
    printf 'export WB_WORKER_TEST_BIN=%s\n' "$worker_fault"
  } >"$work/env.$RT"
  if ! probe_first; then
    for name in "${test_names[@]}"; do
      echo "container-check: TEST $RT $name NOT RUN (the probe failed: no test waits for a profile that is not there)"
      summary="$summary$RT $name NOT RUN (probe failed)"$'\n'
      n_missing=$((n_missing + 1))
    done
    tests_done=1
    return 1
  fi
  run_tests
  tests_done=1
}

# Setup, one runtime after the other; then the work of the two at the same time.
for runtime in podman docker; do
  prepare_runtime "$runtime" || echo "container-check: runtime $runtime did not start (see the FAIL lines)"
done
pids=()
for runtime in podman docker; do
  if [ -f "$work/sock.$runtime" ]; then
    (
      RT=$runtime
      SOCK=$(cat "$work/sock.$runtime")
      work_runtime
    ) 2>&1 | sed -u "s/^/[$runtime] /" &
    pids+=("$!")
  fi
done
for pid in "${pids[@]}"; do wait "$pid"; done
# What the two subshells counted. A runtime without a result file did not finish: every test of it is missing.
summary=""
for runtime in podman docker; do
  if [ -f "$work/res.$runtime" ]; then
    read -r a b c d <"$work/res.$runtime"
    n_pass=$((n_pass + a))
    n_fail=$((n_fail + b))
    n_missing=$((n_missing + c))
    fails=$((fails + d))
    summary="$summary$(cat "$work/sum.$runtime")"$'\n'
  else
    n_missing=$((n_missing + ${#test_names[@]}))
    summary="$summary$runtime: no result (${#test_names[@]} tests missing)"$'\n'
    fails=$((fails + 1))
    echo "container-check: FAIL $runtime: it did not start or did not finish; its ${#test_names[@]} tests are NOT RUN"
  fi
done

# ---------------------------------------------------------------- 4. the normal build (no criterion)

# The last step: wb-daemon with no feature, next to the normal worker that the images hold. Until now only the failpoints
# daemon ran the profile. The test starts the daemon of WB_DAEMON_BIN, which must probe the fake image (the product image
# has no agent) and report `container`: it passes only if the shipped build works. It is a test of wb-daemon, one test per
# runtime, run by its exact name.
step "normal build of wb-daemon (no criterion)"
n_extra_fail=0
normal_ok=1
normal_daemon="$normal_target/debug/wb-daemon"
cargo build -q -p wb-daemon --target-dir "$normal_target" || normal_ok=0
if [ "$normal_ok" -eq 1 ]; then
  while IFS= read -r text; do
    if grep -a -q -F -e "$text" "$normal_daemon"; then echo "container-check: the normal wb-daemon holds the test-only text '$text'"; normal_ok=0; fi
  done < <(switch_texts wb-daemon)
  # the control: the failpoints daemon holds them
  while IFS= read -r text; do
    grep -a -q -F -e "$text" "$daemon_fault" || { echo "container-check: control failed: the failpoints wb-daemon lacks '$text'"; normal_ok=0; }
  done < <(switch_controls wb-daemon)
fi
if [ ! -f "$repo/crates/wb-daemon/tests/$probe_test.rs" ]; then
  echo "container-check: NOT RUN: crates/wb-daemon/tests/$probe_test.rs does not exist (task D-03), so the probe of the shipped build cannot run. This is a failure, not a pass"
  normal_ok=0
fi
for runtime in podman docker; do
  if [ "$normal_ok" -eq 1 ] && [ -f "$work/env.$runtime" ]; then
    RT=$runtime
    step "$RT: $probe_test with the normal wb-daemon"
    log=$work/normal-$RT.log
    # shellcheck source=/dev/null
    if (. "$work/env.$RT" && export WB_DAEMON_BIN="$normal_daemon" && timeout --kill-after=30 900 cargo test -p wb-daemon --test "$probe_test" -- --include-ignored --exact "$probe_test" --test-threads=1 --nocapture >"$log" 2>&1); then rc=0; else rc=$?; fi
    cat "$log"
    passed=$(sed -nE 's/^test result: [A-Za-z]+\. ([0-9]+) passed.*/\1/p' "$log" | awk '{ n += $1 } END { print n + 0 }')
    if [ "$rc" -eq 0 ] && [ "$passed" -eq 1 ]; then
      echo "container-check: EXTRA normal_build $RT PASS (no criterion)"
    else
      echo "container-check: EXTRA normal_build $RT FAIL (rc=$rc, $passed passed)"
      n_extra_fail=$((n_extra_fail + 1))
    fi
  else
    echo "container-check: EXTRA normal_build $runtime FAIL (not run)"
    n_extra_fail=$((n_extra_fail + 1))
  fi
done

step "summary"
printf '%s' "$summary"
expected=$((${#test_names[@]} * 2))
echo "container-check: TESTS pass=$n_pass fail=$n_fail missing=$n_missing of $expected; checks failed: $fails; extra steps failed: $n_extra_fail of 2"
if [ "$n_pass" -ne "$expected" ] || [ "$n_fail" -ne 0 ] || [ "$n_missing" -ne 0 ]; then die "not all $expected tests passed"; fi
if [ "$fails" -ne 0 ]; then die "$fails check(s) failed (see the FAIL lines)"; fi
if [ "$n_extra_fail" -ne 0 ]; then die "$n_extra_fail of the 2 normal-build steps failed"; fi
echo "container-check: passed"
