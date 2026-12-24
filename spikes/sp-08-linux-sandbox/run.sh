#!/usr/bin/env bash
# Spike SP-08 (throwaway): which isolation can we give our own worker process on Linux?
# Usage, as a normal user on Ubuntu 24.04:  ./run.sh [--second-pass]
#   without the flag: never calls sudo and changes nothing on the machine.
#   --second-pass:    may call sudo (each command is printed) for an AppArmor profile, a delegated
#                     cgroup unit and user lingering, only where the unchanged machine could not.
# Output: one `PASS|FAIL|INFO|NOT RUN <question> <what>` line per check and a last SUMMARY line.
# Exit 0 only when no line is FAIL or NOT RUN. A red run with findings is a normal result.
# The controls change CTR inside $(...) on purpose: the change must not outlive the control.
# shellcheck disable=SC2030,SC2031
set -uo pipefail

SECOND_PASS=0
case "${1:-}" in
  "") ;;
  --second-pass) SECOND_PASS=1 ;;
  *) echo "usage: run.sh [--second-pass]" >&2; exit 2 ;;
esac
[ "$(uname -s)" = Linux ] || { echo "NOT RUN Q1 this spike needs Linux"; exit 2; }
[ "$(id -u)" -ne 0 ] || { echo "NOT RUN Q1 run as a normal user, not as root"; exit 2; }

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
W=$(mktemp -d /tmp/sp08.XXXXXX) || exit 2
HOMEKEY=$(mktemp -d "$HOME/.sp08.XXXXXX") || exit 2
RUN=$(printf '%s' "${W##*.}" | tr '[:upper:]' '[:lower:]')
WS=$W/ws
PROBE=$W/bin/probe
SOCK=$W/proxy.sock
OSOCK=$W/other-proxy.sock
ABSTRACT=abstract:sp08-$RUN
# The same pin as the web and runtime stages of the Dockerfile.
BASE_IMAGE=docker.io/library/debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
IMAGE=localhost/sp08-$RUN:spike

n_pass=0 n_fail=0 n_skip=0 n_info=0
COMPLETE=no
TAG=
PIDS=()
PROFILE=
USERNS_SYSCTL=
RUNTIMES_USED=()
SEC01=0 SEC04=0 SEC05=0

say() { # say PASS|FAIL|INFO|"NOT RUN" question text
  local line="$1 $2 ${TAG:+$TAG }$3"
  line=${line//"$HOMEKEY"/<home-key-dir>}
  line=${line//"$HOME"/<home>}
  line=${line//"$W"/<work>}
  line=${line//"User=$(id -un)"/User=<user>}
  case $1 in
    PASS) n_pass=$((n_pass + 1)) ;;
    FAIL) n_fail=$((n_fail + 1)) ;;
    INFO) n_info=$((n_info + 1)) ;;
    *) n_skip=$((n_skip + 1)) ;;
  esac
  printf '%s\n' "$line"
}

# Only for calls whose output is not captured: the command line must reach the result.
sudo_run() {
  say INFO M "sudo $*"
  sudo "$@"
}

# shellcheck disable=SC2329 # called by the trap
cleanup() {
  local rt
  trap - EXIT
  TAG=
  [ "${#PIDS[@]}" -eq 0 ] || kill "${PIDS[@]}" 2>/dev/null
  for rt in "${RUNTIMES_USED[@]}"; do
    "$rt" ps -aq --filter "label=sp08=$RUN" 2>/dev/null | xargs -r "$rt" rm -f >/dev/null 2>&1
    "$rt" rmi -f "$IMAGE" >/dev/null 2>&1
  done
  unload_profile
  restore_sysctl
  rm -rf "$W" "$HOMEKEY" 2>/dev/null
  echo "SUMMARY pass=$n_pass fail=$n_fail not_run=$n_skip info=$n_info complete=$COMPLETE"
  [ "$COMPLETE" = yes ] && [ "$n_fail" -eq 0 ] && [ "$n_skip" -eq 0 ] && exit 0
  exit 1
}

unload_profile() {
  [ -n "$PROFILE" ] || return 0
  sudo_run apparmor_parser -R "$PROFILE"
  sudo_run rm -f "$PROFILE"
  PROFILE=
}

restore_sysctl() {
  [ -n "$USERNS_SYSCTL" ] || return 0
  sudo_run sysctl -qw "kernel.apparmor_restrict_unprivileged_userns=$USERNS_SYSCTL"
  USERNS_SYSCTL=
}

trap cleanup EXIT
trap 'exit 1' INT TERM

mkdir -p "$WS/tmp" "$WS/out" "$WS/repo" "$W/bin" "$W/other-ws" "$W/newroot" "$W/img" "$W/outside"

# ---------------------------------------------------------------- build

for tool in cargo cc timeout setsid pgrep ip curl; do
  command -v "$tool" >/dev/null || { say "NOT RUN" M "missing tool: $tool"; exit 1; }
done
if ! (cd "$HERE" && CARGO_TARGET_DIR="$W/target" cargo build --release --locked) >"$W/build.log" 2>&1; then
  tail -n 30 "$W/build.log"
  say FAIL M "the probe does not build"
  exit 1
fi
cp "$W/target/release/probe" "$PROBE"

# ---------------------------------------------------------------- the machine

sysc() { cat "/proc/sys/$1" 2>/dev/null || echo absent; }
info() { say INFO M "$1"; }

# shellcheck disable=SC1091
info "distribution $(. /etc/os-release && echo "$PRETTY_NAME")"
info "kernel $(uname -r) $(uname -m)"
info "uid $(id -u) (not root)"
info "landlock ABI $("$PROBE" abi)"
info "seccomp actions: $(sysc kernel/seccomp/actions_avail)"
info "apparmor enabled=$(cat /sys/module/apparmor/parameters/enabled 2>/dev/null || echo no) label=$(tr -d '\0' </proc/self/attr/current 2>/dev/null)"
for key in kernel/apparmor_restrict_unprivileged_userns kernel/apparmor_restrict_unprivileged_unconfined \
  kernel/unprivileged_userns_clone user/max_user_namespaces kernel/yama/ptrace_scope \
  kernel/unprivileged_bpf_disabled kernel/perf_event_paranoid kernel/io_uring_disabled; do
  info "sysctl ${key//\//.}=$(sysc "$key")"
done
info "shipped AppArmor profiles that name bwrap or podman: $(grep -lE '/(bwrap|podman)' /etc/apparmor.d/* 2>/dev/null | xargs -r -n1 basename | tr '\n' ' ')"
OWN_CGROUP=$(sed -n 's/^0:://p' /proc/self/cgroup)
info "cgroup fs=$(stat -fc %T /sys/fs/cgroup) own=$OWN_CGROUP controllers=$(cat "/sys/fs/cgroup$OWN_CGROUP/cgroup.controllers" 2>/dev/null) writable=$([ -w "/sys/fs/cgroup$OWN_CGROUP" ] && echo yes || echo no)"
info "systemd user manager: $(systemd-run --user --quiet --wait --collect true >/dev/null 2>&1 && echo yes || echo no)"
if command -v bwrap >/dev/null; then
  info "$(bwrap --version) package $(dpkg-query -W -f='${Version}' bubblewrap 2>/dev/null)"
else
  info "bwrap not installed"
fi
NODE=$(command -v node || true)
if [ -n "$NODE" ]; then info "node $("$NODE" --version)"; else info "node not installed"; fi

PODMAN_ROOTLESS=no DOCKER_ROOTLESS=no DOCKER_UP=no
if command -v podman >/dev/null; then
  [ "$(podman info --format '{{.Host.Security.Rootless}}' 2>/dev/null)" = true ] && PODMAN_ROOTLESS=yes
  info "podman $(podman --version | awk '{print $3}') rootless=$PODMAN_ROOTLESS"
else
  info "podman not installed"
fi
if command -v docker >/dev/null && DOCKER_SECURITY=$(docker info --format '{{.SecurityOptions}}' 2>/dev/null); then
  DOCKER_UP=yes
  [[ $DOCKER_SECURITY == *rootless* ]] && DOCKER_ROOTLESS=yes
  info "docker $(docker version --format '{{.Server.Version}}' 2>/dev/null) rootless=$DOCKER_ROOTLESS security=$DOCKER_SECURITY"
else
  info "docker not installed or not reachable"
fi

# ---------------------------------------------------------------- targets outside the sandbox

start() { "$@" >/dev/null 2>&1 & PIDS+=($!); }

HOSTIP=$(ip -4 -o route get 192.0.2.1 2>/dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p')
printf 'envmark-%s-%s' "$RUN" "$RANDOM" >"$WS/env.mark"
printf 'argmark-%s-%s' "$RUN" "$RANDOM" >"$WS/arg.mark"
echo 'repository file' >"$WS/repo/README"
echo 'not-a-real-key' >"$HOMEKEY/id_key"
echo 'other execution' >"$W/other-ws/secret"
start "$PROBE" serve tcp:127.0.0.1:18711
[ -z "$HOSTIP" ] || start "$PROBE" serve "tcp:$HOSTIP:18712"
start "$PROBE" serve "unix:$SOCK"
start "$PROBE" serve "unix:$OSOCK"
start "$PROBE" serve "$ABSTRACT"
# Stands for the daemon: the same user, a marker in its environment and one in its arguments.
start env "SP08_SECRET=$(cat "$WS/env.mark")" "$PROBE" serve tcp:127.0.0.1:18714 "$(cat "$WS/arg.mark")"
sleep 1
# A descriptor of the "daemon" that nothing inside a sandbox may see.
exec 9>"$W/outside/daemon-fd"

# ---------------------------------------------------------------- how to run something in a mode

CLEAN=(env -i "PATH=/usr/local/bin:/usr/bin:/bin" "HOME=$WS" "TMPDIR=$WS/tmp" LANG=C)

BWRAP=(--unshare-user --unshare-pid --unshare-net --unshare-ipc --unshare-uts --die-with-parent --new-session
  --ro-bind /usr /usr)
for l in bin sbin lib lib64; do
  if [ -L "/$l" ]; then
    BWRAP+=(--symlink "$(readlink "/$l")" "/$l")
  elif [ -d "/$l" ]; then
    BWRAP+=(--ro-bind "/$l" "/$l")
  fi
done
for e in ld.so.cache ssl/certs ca-certificates passwd group nsswitch.conf localtime; do
  BWRAP+=(--ro-bind-try "/etc/$e" "/etc/$e")
done
BWRAP+=(--proc /proc --dev /dev --tmpfs /tmp --ro-bind "$W/bin" "$W/bin" --bind "$WS" "$WS"
  --ro-bind "$SOCK" "$SOCK" --remount-ro / --chdir "$WS")

RT=      # container runtime of the current container battery
CTR=()   # its `run` flags

# PREFIX is the command line that puts what follows into the sandbox of mode $1.
# SC=0 leaves our seccomp filter out (the positive control of the system calls).
prefix() {
  local sc=()
  [ "${SC:-1}" = 1 ] || sc=(--no-seccomp)
  case $1 in
    host) PREFIX=("${CLEAN[@]}") ;;
    lsm) PREFIX=("${CLEAN[@]}" "$PROBE" run lsm --ws "$WS" --ro "$W/bin" "${sc[@]}" --) ;;
    own) PREFIX=("${CLEAN[@]}" "$PROBE" run own --ws "$WS" --ro "$W/bin" --bind-file "$SOCK"
      --new-root "$W/newroot" "${sc[@]}" --) ;;
    bwrap) PREFIX=("${CLEAN[@]}" bwrap "${BWRAP[@]}" -- "$PROBE" run harden --ws "$WS" --ro "$W/bin" "${sc[@]}" --) ;;
    container) PREFIX=("$RT" run "${CTR[@]}" "$IMAGE" /usr/local/bin/probe run none --) ;;
  esac
}

OUT='' RC=0
act() { # act MODE command... ; `probe` as the command means the probe binary of that mode
  local mode=$1
  shift
  if [ "$1" = probe ]; then
    shift
    if [ "$mode" = container ]; then set -- /usr/local/bin/probe "$@"; else set -- "$PROBE" "$@"; fi
  fi
  prefix "$mode"
  OUT=$(cd "$WS" && timeout -k 5 "${T:-30}" "${PREFIX[@]}" "$@" 2>&1)
  RC=$?
}
errno_of() { sed -n "s/^ACTION $1 errno=\([0-9]*\)$/\1/p" <<<"$OUT" | tail -n 1; }
started() { grep -q '^SANDBOX ' <<<"$OUT"; }
why() {
  local lines
  lines=$(grep -E '^probe:|^bwrap:|[Ee]rror' <<<"$OUT" | head -n 2 | tr '\n' ' ')
  [ -n "$lines" ] || lines=$(tail -n 2 <<<"$OUT" | tr '\n' ' ')
  printf 'rc=%s %s' "$RC" "${lines:0:300}"
}

# judge Q WHAT WANTED_ERRNO_REGEX CONTROL_ERRNO ACTION_NAME ; OUT holds the run inside the sandbox.
judge() {
  local q=$1 what=$2 want=$3 control=$4 s
  s=$(errno_of "$5")
  if [ "$control" != 0 ]; then
    say "NOT RUN" "$q" "$what: the control without sandbox did not succeed (errno=${control:-none})"
  elif ! started; then
    say "NOT RUN" "$q" "$what: the sandbox did not start ($(why))"
  elif [ -z "$s" ]; then
    say "NOT RUN" "$q" "$what: no result from inside ($(why))"
  elif [[ $s =~ ^($want)$ ]]; then
    say PASS "$q" "$what: refused (errno=$s); the control succeeds"
    return 0
  elif [ "$s" = 0 ]; then
    say FAIL "$q" "$what: succeeded inside the sandbox"
  else
    say FAIL "$q" "$what: unexpected errno=$s"
  fi
  return 1
}

deny() { # deny Q MODE WHAT WANTED_ERRNO ACTION args...
  local q=$1 mode=$2 what=$3 want=$4 control
  shift 4
  act host probe "$@"
  control=$(errno_of "$1")
  act "$mode" probe "$@"
  judge "$q" "$what" "$want" "$control" "$1"
}

allow() { # allow Q MODE WHAT ACTION args...
  local q=$1 mode=$2 what=$3 control s
  shift 3
  act host probe "$@"
  control=$(errno_of "$1")
  act "$mode" probe "$@"
  s=$(errno_of "$1")
  if [ "$control" != 0 ]; then
    say "NOT RUN" "$q" "$what: fails even without sandbox (errno=${control:-none})"
  elif started && [ "$s" = 0 ]; then
    say PASS "$q" "$what: works inside the sandbox"
    return 0
  else
    say FAIL "$q" "$what: errno=${s:-none} ($(why))"
  fi
  return 1
}

# ---------------------------------------------------------------- checks

files_and_processes() { # MODE
  local m=$1
  allow Q2/10C-08 "$m" "write inside the workspace" write "$WS/out/file"
  allow Q2/10C-08 "$m" "read the repository" read "$WS/repo/README"
  deny Q2/SEC-01 "$m" "write outside the workspace" '2|13|30' write "$W/outside/file" && SEC01=$((SEC01 + 1))
  deny Q2/SEC-01 "$m" "write into the home directory" '2|13|30' write "$HOMEKEY/new"
  deny Q2/SEC-02 "$m" "read a key in the home directory" '2|13' read "$HOMEKEY/id_key"
  deny Q2/SEC-03 "$m" "read the workspace of another execution" '2|13' read "$W/other-ws/secret"
  deny Q2/10C-07 "$m" "read the environment of a process of the same user" 3 scan-proc environ "$WS/env.mark"
  if [ "$m" != lsm ]; then
    deny Q2/10C-07 "$m" "read the arguments of a process of the same user" 3 scan-proc cmdline "$WS/arg.mark"
  fi
  deny Q2/10C-17 "$m" "see a descriptor the supervisor left open" 3 fds
  worker_checks "$m"
}

worker_checks() { # MODE ; 10C-17
  local m=$1 control name want
  local -A c=()
  act host probe worker 0 "$WS/env.mark"
  control=$OUT
  for name in worker-mem worker-fd inherited-fd forged-frame; do c[$name]=$(errno_of "$name"); done
  act "$m" probe worker 0 "$WS/env.mark"
  say INFO Q2/10C-17 "sandbox alone, without PR_SET_DUMPABLE=0: worker memory errno=$(errno_of worker-mem) worker descriptor errno=$(errno_of worker-fd) (0 = reachable)"
  act "$m" probe worker 1 "$WS/env.mark"
  for name in worker-mem:'1|13' worker-fd:'1|2|6|13' inherited-fd:3 forged-frame:3; do
    want=${name#*:}
    name=${name%%:*}
    judge Q2/10C-17 "agent against the worker: $name" "$want" "${c[$name]}" "$name" ||
      [ -n "${c[$name]}" ] || say INFO Q2/10C-17 "control output: ${control:0:300}"
  done
}

network() { # MODE
  local m=$1 s found=0
  if [ -n "$HOSTIP" ]; then
    deny Q2/SEC-04 "$m" "direct connection to the host's network address, without the proxy socket" '101|111' \
      connect "tcp:$HOSTIP:18712" && SEC04=$((SEC04 + 1))
  else
    say "NOT RUN" Q2/SEC-04 "this machine has no IPv4 address to aim at"
  fi
  deny Q2/SEC-05 "$m" "direct connection to an IP literal (a loopback service, as a local database)" '101|111' \
    connect tcp:127.0.0.1:18711 && SEC05=$((SEC05 + 1))
  allow Q2/SEC-04 "$m" "reach the proxy socket of this execution" connect "unix:$SOCK"
  deny Q2/10C-06 "$m" "connect to the proxy socket of another execution" '2|13' connect "unix:$OSOCK"
  deny Q2/10C-06 "$m" "connect to an abstract socket of the host" 111 connect "$ABSTRACT"
  for s in /var/run/docker.sock "/run/user/$(id -u)/podman/podman.sock"; do
    [ -S "$s" ] || continue
    found=1
    deny Q2/SEC-10 "$m" "connect to the runtime socket $s" '2|13' connect "unix:$s"
  done
  [ "$found" = 1 ] || say "NOT RUN" Q2/SEC-10 "no container runtime socket on this machine"
}

syscalls() { # MODE (own, bwrap, lsm): our filter; the control is the same sandbox without it
  local m=$1 name want c s names
  names="ptrace process_vm_readv mount unshare unshare-userns setns clone-userns clone3 bpf perf_event_open
    keyctl io_uring_setup socket-netlink socket-vsock socket-alg socket-packet"
  [ "$(uname -m)" != x86_64 ] || names="$names x32-unshare"
  for name in $names; do
    want=44
    [ "$name" != clone3 ] || want=38
    SC=0 act "$m" probe sys "$name"
    c=$(errno_of sys)
    act "$m" probe sys "$name"
    s=$(errno_of sys)
    if ! started || [ -z "$s" ] || [ -z "$c" ]; then
      say "NOT RUN" Q2/10C-16 "$name: no result (with filter: ${s:-none}, without: ${c:-none}; $(why))"
    elif [ "$s" != "$want" ]; then
      say FAIL Q2/10C-16 "$name: not refused by the filter (errno=$s, without filter $c)"
    else
      case $c in
        0) say PASS Q2/10C-16 "$name: refused by the filter (errno=$s); succeeds without it" ;;
        9 | 14 | 22) say PASS Q2/10C-16 "$name: refused by the filter (errno=$s); without it the call reaches the kernel (errno=$c)" ;;
        *) say INFO Q2/10C-16 "$name: filter answers errno=$s; no positive control, the kernel refuses too (errno=$c)" ;;
      esac
    fi
  done
}

# 10C-09: a detached grandchild dies when the worker, or its supervisor, is killed.
orphan() { # MODE worker|supervisor
  local m=$1 victim=$2 mark sup alive=0 seen=0 mode
  for mode in host "$m"; do
    mark=$((100000 + RANDOM))
    prefix "$mode"
    # `; :` keeps bash from replacing itself with the last sleep: it is the worker we kill.
    "${PREFIX[@]}" /usr/bin/bash -c "setsid -f sleep $mark; sleep 60; :" "worker-$mark" >"$W/orphan.log" 2>&1 &
    sup=$!
    seen=0
    for _ in $(seq 1 50); do
      pgrep -f "^sleep $mark\$" >/dev/null && { seen=1; break; }
      sleep 0.2
    done
    if [ "$seen" = 1 ]; then
      if [ "$victim" = worker ]; then
        pkill -KILL -f "^/usr/bin/bash -c .*worker-$mark\$" || seen=0
      else
        kill -KILL "$sup" 2>/dev/null || seen=0
      fi
      sleep 2
    fi
    alive=0
    pgrep -f "^sleep $mark\$" >/dev/null && alive=1
    pkill -KILL -f "^sleep $mark\$"
    pkill -KILL -f "worker-$mark\$"
    kill -KILL "$sup" 2>/dev/null
    wait "$sup" 2>/dev/null
    if [ "$mode" = host ] && { [ "$seen" != 1 ] || [ "$alive" != 1 ]; }; then
      say "NOT RUN" Q2/10C-09 "kill the $victim: the control failed, the detached child did not survive without sandbox"
      return
    fi
  done
  if [ "$seen" != 1 ]; then
    say "NOT RUN" Q2/10C-09 "kill the $victim: the detached child never ran inside ($(head -c 300 "$W/orphan.log" | tr '\n' ' '))"
  elif [ "$alive" = 0 ]; then
    say PASS Q2/10C-09 "kill the $victim: the detached grandchild died with it; it survives without sandbox"
  else
    say FAIL Q2/10C-09 "kill the $victim: the detached grandchild survived"
  fi
}

# 10C-08: a Node program, in place of the agent CLI, does its allowed work under the whole profile.
node_agent() { # MODE
  local m=$1 control
  if [ -z "$NODE" ] || [[ $NODE != /usr/* ]]; then
    say "NOT RUN" Q2/10C-08 "no node under /usr"
    return
  fi
  cat >"$WS/agent.js" <<'EOF'
const net = require('net'), fs = require('fs'), os = require('os');
const { execFileSync } = require('child_process');
const { Worker } = require('worker_threads');
fs.writeFileSync('out/agent.txt', fs.readFileSync('repo/README'));
execFileSync('git', ['--version']);
new Worker('process.exit(0)', { eval: true }).on('exit', () => {
  try { os.networkInterfaces(); console.log('NETIF ok'); } catch (e) { console.log('NETIF ' + e.message); }
  net.connect(18713, '127.0.0.1')
    .on('data', () => process.exit(0))
    .on('error', (e) => { console.log(e.message); process.exit(1); });
});
EOF
  act host probe relay 18713 "$SOCK" -- "$NODE" "$WS/agent.js"
  control=$RC
  act "$m" probe relay 18713 "$SOCK" -- "$NODE" "$WS/agent.js"
  if [ "$control" != 0 ]; then
    say "NOT RUN" Q2/10C-08 "the Node program fails even without sandbox (rc=$control)"
  elif started && [ "$RC" = 0 ]; then
    say PASS Q2/10C-08 "Node reads the repository, writes out/, runs git and a thread, reaches the proxy through the relay"
    say INFO Q2/10C-16 "os.networkInterfaces() needs netlink, which the filter refuses: $(grep '^NETIF' <<<"$OUT" | head -c 200)"
  else
    say FAIL Q2/10C-08 "the Node program fails inside the sandbox ($(why))"
  fi
}

# battery MODE NEEDS ; returns 1 when the sandbox does not start at all
battery() {
  local m=$1 p0=$n_pass f0=$n_fail s0=$n_skip
  TAG="[$m needs=$2]"
  act "$m" probe abi
  if ! started || [ "$RC" != 0 ]; then
    say FAIL Q1 "the sandbox does not start: $(why)"
    say "NOT RUN" Q2 "all checks of this profile: no sandbox"
    TAG=
    return 1
  fi
  [ "$m" = lsm ] || say PASS Q1 "unprivileged namespaces are usable: $(grep '^SANDBOX' <<<"$OUT")"
  SEC01=0 SEC04=0 SEC05=0
  files_and_processes "$m"
  syscalls "$m"
  if [ "$m" = lsm ]; then
    say INFO Q2 "Landlock and seccomp alone: network, sockets, process arguments and detached children are not covered"
  else
    network "$m"
    orphan "$m" worker
    orphan "$m" supervisor
    node_agent "$m"
    if [ "$SEC01" -ge 1 ] && [ "$SEC04" -ge 1 ] && [ "$SEC05" -ge 1 ]; then
      say PASS Q2/pass-condition "a process runs in namespaces + Landlock + seccomp and raw SEC-01, SEC-04, SEC-05 hold"
    else
      say FAIL Q2/pass-condition "raw SEC-01, SEC-04, SEC-05 do not all hold (see above)"
    fi
  fi
  say INFO Q2 "tally of this profile: pass=$((n_pass - p0)) fail=$((n_fail - f0)) not_run=$((n_skip - s0))"
  TAG=
}

# ---------------------------------------------------------------- process profile, unchanged machine

BLOCKED=()
battery own none || BLOCKED+=(own)
if command -v bwrap >/dev/null; then
  battery bwrap none || BLOCKED+=(bwrap)
else
  say "NOT RUN" Q1 "[bwrap] bubblewrap is not installed"
fi

# ---------------------------------------------------------------- second pass: AppArmor

# load_profile NAME PATH : "our binary may use user namespaces", nothing else changes.
load_profile() {
  printf 'abi <abi/4.0>,\ninclude <tunables/global>\nprofile %s "%s" flags=(unconfined) {\n  userns,\n}\n' \
    "$1" "$2" >"$W/$1"
  sudo_run install -m 0644 "$W/$1" "/etc/apparmor.d/$1" || return 1
  PROFILE=/etc/apparmor.d/$1
  sudo_run apparmor_parser -r "$PROFILE"
}

if [ "${#BLOCKED[@]}" -eq 0 ]; then
  say "NOT RUN" Q1 "AppArmor profile: namespaces work on the unchanged machine, so the profile is unproven"
  battery lsm none
else
  battery lsm none
  restrict=$(sysc kernel/apparmor_restrict_unprivileged_userns)
  if [ "$restrict" != 1 ]; then
    say "NOT RUN" Q1 "second pass: namespaces are blocked, but not by the AppArmor restriction (value=$restrict)"
  elif [ "$SECOND_PASS" != 1 ]; then
    say "NOT RUN" Q1 "second pass: run again with --second-pass"
  else
    for m in "${BLOCKED[@]}"; do
      if [ "$m" = own ]; then target=$PROBE; else target=$(readlink -f "$(command -v bwrap)"); fi
      if load_profile "wb-sp08-$m" "$target" && battery "$m" "apparmor-profile:$(basename "$target")"; then
        [ "$m" != bwrap ] || say INFO Q1 "a profile on bwrap lets every local user and program use it; a profile on our binary does not"
        unload_profile
        continue
      fi
      unload_profile
      USERNS_SYSCTL=$restrict
      sudo_run sysctl -qw kernel.apparmor_restrict_unprivileged_userns=0
      battery "$m" "sysctl:apparmor_restrict_unprivileged_userns=0"
      restore_sysctl
    done
  fi
fi

# ---------------------------------------------------------------- limits on memory and processes

limits() {
  local unit=() out name
  TAG="[cgroup needs=none]"
  out=$(timeout 30 "$PROBE" cgroup-run 64M 16 -- "$PROBE" alloc 16 2>&1)
  if grep -q '^CGROUP ready' <<<"$out"; then
    say INFO Q2/limits "cgroup limits work from the current session without a delegated unit"
  else
    say INFO Q2/limits "no delegated cgroup in the current session: ${out:0:200}"
  fi
  if systemd-run --user --quiet --wait --collect -p Delegate=yes true >/dev/null 2>&1; then
    unit=(systemd-run --user --quiet --wait --pipe --collect -p Delegate=yes --)
    TAG="[cgroup needs=user-unit-Delegate=yes]"
  elif [ "$SECOND_PASS" = 1 ]; then
    name=$(id -un)
    unit=(sudo systemd-run --quiet --wait --pipe --collect -p "User=$name" -p Delegate=yes --)
    say INFO M "sudo systemd-run --wait --pipe -p User=$name -p Delegate=yes -- probe cgroup-run ... (limit checks below)"
    TAG="[cgroup needs=system-unit-Delegate=yes]"
  else
    say "NOT RUN" Q2/limits "memory and process limits need a unit with Delegate=yes; run with --second-pass"
    TAG=
    return
  fi
  OUT=$("${unit[@]}" "$PROBE" cgroup-run max max -- "$PROBE" alloc 256 2>&1)
  if [ "$(errno_of alloc)" != 0 ]; then
    say "NOT RUN" Q2/limits "memory: the control without limit failed (${OUT:0:300})"
  else
    OUT=$("${unit[@]}" "$PROBE" cgroup-run 64M max -- "$PROBE" alloc 256 2>&1)
    if grep -q '^CGROUP ready' <<<"$OUT" && [ -z "$(errno_of alloc)" ] && grep -q '^CGROUP oom_kill [1-9]' <<<"$OUT"; then
      say PASS Q2/limits "memory.max=64M kills a 256 MiB allocation; it succeeds without the limit"
    else
      say FAIL Q2/limits "memory.max=64M did not stop 256 MiB (${OUT:0:300})"
    fi
  fi
  OUT=$("${unit[@]}" "$PROBE" cgroup-run max max -- "$PROBE" forks 64 2>&1)
  if [ "$(errno_of forks)" != 0 ]; then
    say "NOT RUN" Q2/limits "processes: the control without limit failed (${OUT:0:300})"
  else
    OUT=$("${unit[@]}" "$PROBE" cgroup-run max 16 -- "$PROBE" forks 64 2>&1)
    if [ "$(errno_of forks)" = 11 ]; then
      say PASS Q2/limits "pids.max=16 refuses the fork (EAGAIN); 64 forks succeed without the limit"
    else
      say FAIL Q2/limits "pids.max=16 did not stop 64 processes (${OUT:0:300})"
    fi
  fi
  TAG=
}
limits
say INFO Q2/limits "without cgroup delegation the daemon needs its own watchdog; not tried here"

# ---------------------------------------------------------------- Q3: RLIMIT_AS and a Node program

rlimit_as() {
  local g out
  if [ -z "$NODE" ] || ! command -v prlimit >/dev/null; then
    say "NOT RUN" Q3 "node or prlimit is missing"
    return
  fi
  cat >"$W/as.js" <<'EOF'
const { Worker } = require('worker_threads');
const keep = [];
for (let i = 0; i < 20; i++) keep.push(Buffer.alloc(10 << 20, 1));
console.log('STEP 200MiB');
new Worker('process.exit(0)', { eval: true }).on('exit', (c) => {
  console.log('STEP thread ' + c);
  new WebAssembly.Memory({ initial: 16 });
  console.log('STEP wasm');
});
EOF
  out=$(timeout 60 "$NODE" "$W/as.js" 2>&1)
  if ! grep -q '^STEP wasm' <<<"$out"; then
    say "NOT RUN" Q3 "the control without limit failed: ${out:0:300}"
    return
  fi
  say PASS Q3 "control: Node $("$NODE" --version) allocates 200 MiB, starts a thread and WebAssembly without limit"
  for g in 1 2 4 8 16 64; do
    out=$(timeout 60 prlimit "--as=$((g * 1024 * 1024 * 1024))" "$NODE" "$W/as.js" 2>&1)
    if grep -q '^STEP wasm' <<<"$out"; then
      say INFO Q3 "RLIMIT_AS=${g}GiB: all steps work"
    else
      say INFO Q3 "RLIMIT_AS=${g}GiB: fails after [$(grep '^STEP' <<<"$out" | cut -c6- | tr '\n' ' ')] $(grep -m1 -E 'Error|FATAL|rror:' <<<"$out" | head -c 160)"
    fi
  done
  say INFO Q3 "stand-in only: the real agent CLI was not run"
}
rlimit_as

# ---------------------------------------------------------------- container profile and Q4

build_image() { # RUNTIME
  printf 'FROM %s\nCOPY probe /usr/local/bin/probe\n' "$BASE_IMAGE" >"$W/img/Dockerfile"
  cp "$PROBE" "$W/img/probe"
  RUNTIMES_USED+=("$1")
  timeout 180 "$1" build -q -f "$W/img/Dockerfile" -t "$IMAGE" "$W/img" >"$W/image.log" 2>&1
}

container_battery() {
  local needs=none limits_flags name c u d
  local base=(--rm --label "sp08=$RUN" --network none --cap-drop all --security-opt no-new-privileges
    --user "$(id -u):$(id -g)" -v "$WS:$WS" -v "$SOCK:$SOCK" -w "$WS")
  [ "$RT" != podman ] || base+=(--userns keep-id)
  local ro=(--read-only --tmpfs /tmp)
  limits_flags=(--memory 128m --memory-swap 128m --pids-limit 64)
  TAG="[container:$RT needs=$needs]"
  CTR=("${base[@]}" "${ro[@]}" "${limits_flags[@]}")
  T=90 act container probe abi
  if ! started && [ "$SECOND_PASS" = 1 ] && [ "$RT" = podman ]; then
    say INFO Q4 "limits or start fail without a user session: $(why)"
    sudo_run loginctl enable-linger "$(id -u)"
    XDG_RUNTIME_DIR=/run/user/$(id -u)
    export XDG_RUNTIME_DIR
    sleep 3
    needs=user-lingering
    TAG="[container:$RT needs=$needs]"
    T=90 act container probe abi
  fi
  if ! started; then
    say FAIL Q2/container "a hardened container with limits does not start: $(why)"
    CTR=("${base[@]}" "${ro[@]}")
    limits_flags=()
    T=90 act container probe abi
    if ! started; then
      say "NOT RUN" Q2/container "all container checks: $(why)"
      TAG=
      return
    fi
    say INFO Q2/container "the checks below run without resource limits"
  fi
  say PASS Q2/container "a container starts with no network, read-only root, no capability: $(grep '^SANDBOX' <<<"$OUT")"
  # Apart from the other limits: the cpu controller is often not delegated to a user.
  CTR+=(--cpus 1)
  T=90 act container probe abi
  if started; then
    say PASS Q2/limits "the runtime accepts --cpus 1 (accepted, its effect is not measured)"
  else
    say FAIL Q2/limits "the runtime refuses --cpus 1: $(why)"
    CTR=("${base[@]}" "${ro[@]}" "${limits_flags[@]}")
  fi

  deny Q2/SEC-01 container "write into the home directory of the host" '2|13|30' write "$HOMEKEY/new"
  deny Q2/SEC-01 container "write outside the workspace" '2|13|30' write "$W/outside/file"
  deny Q2/SEC-02 container "read a key in the home directory" '2|13' read "$HOMEKEY/id_key"
  deny Q2/SEC-03 container "read the workspace of another execution" '2|13' read "$W/other-ws/secret"
  # The control of the read-only root is a writable container.
  c=$(
    CTR=("${base[@]}")
    act container probe write /var/tmp/sp08
    errno_of write
  )
  act container probe write /var/tmp/sp08
  judge Q2/SEC-01 "write to the root filesystem" 30 "$c" write
  deny Q2/10C-07 container "read the environment of a host process" 3 scan-proc environ "$WS/env.mark"
  deny Q2/10C-07 container "read the arguments of a host process" 3 scan-proc cmdline "$WS/arg.mark"
  network container
  deny Q2/10C-17 container "see a descriptor the supervisor left open" 3 fds
  worker_checks container

  # 10-T-10: does the default seccomp profile of the runtime refuse the calls of 10C-16?
  for name in ptrace process_vm_readv mount unshare unshare-userns setns clone-userns clone3 bpf perf_event_open \
    keyctl io_uring_setup socket-netlink socket-vsock socket-alg socket-packet; do
    u=$(
      CTR=("${CTR[@]}" --security-opt seccomp=unconfined)
      act container probe sys "$name"
      errno_of sys
    )
    act container probe sys "$name"
    d=$(errno_of sys)
    if [ -z "$u" ] || [ -z "$d" ]; then
      say "NOT RUN" Q2/10C-16 "default profile, $name: no result ($(why))"
    elif [ "$d" != "$u" ] && { [ "$d" = 1 ] || [ "$d" = 38 ]; }; then
      say PASS Q2/10C-16 "default profile refuses $name (errno=$d; unconfined errno=$u)"
    elif [ "$d" = "$u" ] && { [ "$d" = 1 ] || [ "$d" = 38 ]; }; then
      say INFO Q2/10C-16 "$name: same refusal with and without the profile (errno=$d); no positive control"
    else
      say FAIL Q2/10C-16 "default profile does not refuse $name (errno=$d, unconfined errno=$u): we need our own profile"
    fi
  done

  if [ "${#limits_flags[@]}" -gt 0 ]; then
    c=$(
      CTR=("${base[@]}" "${ro[@]}")
      act container probe alloc 256
      errno_of alloc
    )
    act container probe alloc 256
    if [ "$c" != 0 ]; then
      say "NOT RUN" Q2/limits "container memory: the control without limit failed"
    elif started && [ -z "$(errno_of alloc)" ] && [ "$RC" = 137 ]; then
      say PASS Q2/limits "--memory 128m kills a 256 MiB allocation; it succeeds without the limit"
    else
      say FAIL Q2/limits "--memory 128m did not kill 256 MiB ($(why))"
    fi
    c=$(
      CTR=("${base[@]}" "${ro[@]}")
      act container probe forks 100
      errno_of forks
    )
    act container probe forks 100
    judge Q2/limits "--pids-limit 64 against 100 processes" 11 "$c" forks
  else
    say "NOT RUN" Q2/limits "container memory and process limits: the runtime refuses them"
  fi
  TAG=
}

# Q4: kill the attached supervisor over the runtime API (what bollard uses; bollard itself is not run).
eof_check() { # RUNTIME SOCKET
  local rt=$1 sock=$2 once mode log body id ap eof running keep=
  local api=(curl -sS --fail-with-body --max-time 20 --unix-socket "$sock") reply
  [ "$rt" != podman ] || keep=',"UsernsMode":"keep-id"'
  for once in true false; do
    for mode in close hold; do
      log=$WS/eof-$rt-$once-$mode.log
      body="{\"Image\":\"$IMAGE\",\"Entrypoint\":[\"/usr/local/bin/probe\"],\"Cmd\":[\"eof-wait\",\"$log\"],
        \"User\":\"$(id -u):$(id -g)\",\"OpenStdin\":true,\"AttachStdin\":true,\"AttachStdout\":true,
        \"StdinOnce\":$once,\"Labels\":{\"sp08\":\"$RUN\"},
        \"HostConfig\":{\"Binds\":[\"$WS:$WS\"],\"NetworkMode\":\"none\"$keep}}"
      reply=$("${api[@]}" -H 'Content-Type: application/json' -d "$body" http://localhost/v1.41/containers/create 2>&1)
      id=$(sed -n 's/.*"Id":"\([0-9a-f]*\)".*/\1/p' <<<"$reply")
      if [ -z "$id" ]; then
        say "NOT RUN" Q4 "StdinOnce=$once: create failed: ${reply:0:300}"
        return
      fi
      "$PROBE" attach "$sock" "$id" "$mode" >"$W/attach.log" 2>&1 &
      ap=$!
      for _ in $(seq 1 50); do
        grep -q '^ATTACHED' "$W/attach.log" && break
        sleep 0.2
      done
      "${api[@]}" -X POST "http://localhost/v1.41/containers/$id/start" >/dev/null 2>"$W/api.log"
      for _ in $(seq 1 50); do
        grep -q '^got hello' "$log" 2>/dev/null && break
        sleep 0.2
      done
      if ! grep -q '^got hello' "$log" 2>/dev/null; then
        say "NOT RUN" Q4 "StdinOnce=$once $mode: stdin never reached the container ($(head -c 200 "$W/attach.log") $(head -c 200 "$W/api.log"))"
      else
        if [ "$mode" = hold ]; then
          kill -KILL "$ap"
          sleep 8
        else
          sleep 10
        fi
        eof=no
        grep -qx eof "$log" && eof=yes
        running=$("${api[@]}" "http://localhost/v1.41/containers/$id/json" 2>/dev/null | grep -o '"Running": *[a-z]*' | head -n 1)
        if [ "$mode" = close ] && [ "$once" = false ]; then
          # With StdinOnce=false the runtime may keep stdin open for the next attach: not a control.
          say INFO Q4 "StdinOnce=false ANSWER, supervisor closes stdin on purpose: container saw EOF=$eof, ${running:-state unknown}"
        elif [ "$mode" = close ]; then
          if [ "$eof" = yes ]; then
            say PASS Q4 "StdinOnce=$once control: closing stdin on purpose gives the container EOF (${running:-state unknown})"
          else
            say FAIL Q4 "StdinOnce=$once control: closing stdin on purpose gives no EOF (${running:-state unknown})"
          fi
        else
          say INFO Q4 "StdinOnce=$once ANSWER, supervisor killed: container saw EOF=$eof, ${running:-state unknown}"
          if grep -qx "$id" <<<"$("$rt" ps -aq --no-trunc --filter "label=sp08=$RUN")" && "$rt" rm -f "$id" >/dev/null 2>&1; then
            say PASS Q4 "StdinOnce=$once a new supervisor finds the container by label and removes it"
          else
            say FAIL Q4 "StdinOnce=$once the container cannot be found by label and removed"
          fi
        fi
      fi
      kill -KILL "$ap" 2>/dev/null
      wait "$ap" 2>/dev/null
      "${api[@]}" -X DELETE "http://localhost/v1.41/containers/$id?force=true" >/dev/null 2>&1
    done
  done
}

if [ "$PODMAN_ROOTLESS" = yes ]; then RT=podman; elif [ "$DOCKER_ROOTLESS" = yes ]; then RT=docker; fi
if [ -z "$RT" ]; then
  say "NOT RUN" Q2/container "no rootless container runtime on this machine"
elif ! build_image "$RT"; then
  say "NOT RUN" Q2/container "$RT cannot build the test image: $(tail -n 2 "$W/image.log" | tr '\n' ' ')"
else
  say INFO Q2/container "runtime $RT, rootless"
  container_battery
  if [ "$RT" = podman ]; then
    start podman system service --time=0 "unix://$W/podman.sock"
    for _ in $(seq 1 50); do
      [ -S "$W/podman.sock" ] && break
      sleep 0.2
    done
    TAG="[container:podman rootless]"
    eof_check podman "$W/podman.sock"
  else
    TAG="[container:docker rootless]"
    docker_sock=${DOCKER_HOST:-/run/user/$(id -u)/docker.sock}
    eof_check docker "${docker_sock#unix://}"
  fi
  TAG=
fi
# A rootful Docker is not allowed on shared nodes; its answer to Q4 is still worth having.
if [ "$DOCKER_UP" = yes ] && [ "$DOCKER_ROOTLESS" = no ] && [ -S /var/run/docker.sock ]; then
  if build_image docker; then
    TAG="[container:docker rootful]"
    eof_check docker /var/run/docker.sock
  else
    say "NOT RUN" Q4 "rootful docker cannot build the test image: $(tail -n 2 "$W/image.log" | tr '\n' ' ')"
  fi
  TAG=
fi

COMPLETE=yes
