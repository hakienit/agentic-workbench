#!/usr/bin/env bash
# Sandbox tests of WB-010 part C (docs/specs/WB-010-tasks-c.md, sections 9 and 10): the AppArmor file of
# deploy/service/, wb-daemon and wb-worker installed at /usr/local/bin, then the ignored tests of the
# criteria 10C-01 to 10C-21, one at a time.
#
#   scripts/sandbox-check.sh              every key 10C-01 .. 10C-21, then the four keys of the ignored-files task that need the
#                                         sandbox (t10i03p_, t10i04p_, t10i08_, t10i09p_ of d_sandbox.rs, found by their prefix
#                                         and run by their full name) and t12a10p_ (12A-10 `process`, WB-012 part A, the
#                                         same way); a missing or failed key fails the run. The keys that run
#                                         everywhere (t10i02, 04, 05, 07, 09 of d_ignored.rs) are counted by scripts/check.sh
#                                         After the 21 keys it also runs the two tests of wb-daemon on the installed
#                                         programs, launcher_starts_worker and probe_passes, and a last step (EXTRA normal_build) with the
#                                         daemon and worker built with no feature: no criteria, but a failure fails the run.
#   scripts/sandbox-check.sh <test name>  ONE test of wb-daemon, a first measurement: the exact name of the test,
#                                         which is also the name of its file under crates/wb-daemon/tests/
#                                         (today: proc_visibility). Exactly one test must pass. It says
#                                         "measurement, no criteria" and counts no key
#
# The tests that need the worker with test switches (the two worker faults of the spec, section 9) install it
# themselves from WB_WORKER_TEST_BIN (the failpoints build of wb-worker) and put the normal one back. Before every
# key the script compares /usr/local/bin/wb-worker with the normal build, puts the normal build back if it differs
# (and says so), and after the last key it puts it back once more.
# THIS SCRIPT CHANGES THE MACHINE: it uses sudo, writes /usr/local/bin and /etc/apparmor.d and loads a
# profile. It removes nothing at the end, because a hosted runner is thrown away. It must never run on a
# person's machine, so the first statement refuses unless both are set: WB_SERVICE_TESTS=1 (set only by the
# hosted job) and RUNNER_ENVIRONMENT=github-hosted (set by the hosted runner itself) and the user is `runner`. The tests that use
# sudo repeat the guard. No secret is needed or read. No Postgres and no network are used.
#
# The tests do not exist yet (tasks C-08 and C-13). Until they do, this script fails with a message that
# says so: a run without tests is never a pass. Every test of a key is `t10cNN...` (NN is the number of the
# key) in tests/d_sandbox.rs or tests/d_consent.rs of wb-acceptance.
set -euo pipefail

# The third condition cannot be faked with a variable: it asks the system for the user name, and the user of the
# hosted runner is `runner`. (Nobody sets RUNNER_ENVIRONMENT by hand either, but a variable is easy to set.)
if [ "${WB_SERVICE_TESTS:-}" != 1 ] || [ "${RUNNER_ENVIRONMENT:-}" != github-hosted ] || [ "$(id -un)" != runner ]; then
  echo "sandbox-check: refusing to run: it installs a profile and programs and needs sudo; it runs only in the hosted CI job" >&2
  echo "sandbox-check: (WB_SERVICE_TESTS=1, RUNNER_ENVIRONMENT=github-hosted and the user runner are all required)" >&2
  exit 1
fi

die() { echo "sandbox-check: $*" >&2; exit 1; }
step() { echo "==> $*"; }

measure=""
case "$#" in
  0) ;;
  1)
    measure=$1
    case "$measure" in
      '' | -* | *[!A-Za-z0-9_]*) die "the test name may hold only letters, digits and _ (and not start with -)" ;;
    esac
    ;;
  *) echo "usage: scripts/sandbox-check.sh [test name]" >&2; exit 2 ;;
esac

cd "$(dirname "${BASH_SOURCE[0]}")/.."
repo=$PWD
tests_dir=$repo/crates/wb-acceptance/tests
# The failpoints builds (daemon and worker) live in the acceptance directory; the normal wb-worker, which is
# the one that stays installed, has a directory of its own so that the two never overwrite each other.
target="$repo/target/wb-acceptance"
worker_fault="$target/debug/wb-worker"
worker_normal="$repo/target/sandbox-normal/debug/wb-worker"

# install_worker: the line of deploy/service/README.md, word for word; WB_WORKER_BIN is the build to install.
install_worker() {
  sudo install -m 0755 -o root -g root "$WB_WORKER_BIN" /usr/local/bin/wb-worker
}

# Which test files exist. Before the part C tests, a full run cannot count anything: fail early and say why,
# before the build and the install.
test_targets=()
for t in d_sandbox d_consent; do
  if [ -f "$tests_dir/$t.rs" ]; then test_targets+=(--test "$t"); fi
done
if [ -z "$measure" ] && [ "${#test_targets[@]}" -eq 0 ]; then
  die "NOT RUN: crates/wb-acceptance/tests/d_sandbox.rs and d_consent.rs do not exist yet (tasks C-08 and C-13 of WB-010-tasks-c.md), so no key of 10C-01 .. 10C-21 can run. This is a failure, not a pass. To measure one test now: scripts/sandbox-check.sh <test name>"
fi

[ "$(uname -s)" = Linux ] || die "this needs Linux, this is $(uname -s)"
[ "$(id -u)" -ne 0 ] || die "run as the normal runner user, not root (the sandbox refuses uid 0)"
command -v sudo >/dev/null 2>&1 || die "sudo not found"
sudo -n true 2>/dev/null || die "sudo needs a password; a hosted runner has none"

# 1. Build. The daemon and a worker with the test switches are the failpoints builds (only the daemon has the
# feed; the worker switches are for the two faults of the worker); the worker that stays installed is the normal build.
step "cargo build wb-daemon and wb-worker (failpoints), wb-worker (normal)"
cargo build -q -p wb-daemon --features failpoints --target-dir "$target"
cargo build -q -p wb-worker --features failpoints --target-dir "$target"
cargo build -q -p wb-worker --target-dir "$repo/target/sandbox-normal"
# The tests start the fake agent (the program that the worker runs inside the sandbox), found next to the daemon of the
# acceptance directory, and the examples `refuse` and `fake_worker` of wb-acceptance (10C-01, 10C-09, 10C-16).
cargo build -q -p wb-fake-agent --target-dir "$target"
# The examples go into the default target folder: the tests look for them in target/debug/examples, next to the folder of
# their own build (not in the acceptance directory).
cargo build -q -p wb-acceptance --examples
[ -x "$target/debug/wb-daemon" ] && [ -x "$worker_fault" ] && [ -x "$worker_normal" ] \
  || die "the build did not make wb-daemon and both builds of wb-worker"
WB_DAEMON_BIN="$target/debug/wb-daemon"
WB_WORKER_BIN=$worker_normal

# The two builds of the worker are what they should be: the normal one holds none of the test-only texts and the
# failpoints build holds every one (scripts/switch-texts.sh). A normal build with a switch, or a "fault" build without
# one, would make every key below mean nothing.
# shellcheck source=scripts/switch-texts.sh
. scripts/switch-texts.sh
while IFS= read -r text; do
  if grep -a -q -F -e "$text" "$worker_normal"; then die "the normal build of wb-worker holds the test-only text '$text'"; fi
  grep -a -q -F -e "$text" "$worker_fault" || die "the failpoints build of wb-worker lacks the text '$text'"
done < <(switch_texts wb-worker)

# 2. Install, as root: the programs and the profile. The files must be owned by root and not writable by
# others, and so must every parent folder, or the runner user could swap what the profile is tied to.
step "install wb-daemon, wb-worker and the AppArmor file"
sudo install -m 0755 -o root -g root "$WB_DAEMON_BIN" /usr/local/bin/wb-daemon
install_worker
sudo install -m 0644 -o root -g root deploy/service/wb-daemon.apparmor /etc/apparmor.d/wb-daemon
sudo apparmor_parser -r /etc/apparmor.d/wb-daemon

# secure_path <path>: the resolved file and every parent up to / must be owned by root and not writable by
# group or others. A hosted image may ship a looser mode: then it is corrected, with a line that says so
# (the runner is thrown away, so this changes nothing of value).
secure_path() {
  local p owner mode
  p=$(readlink -f "$1")
  while :; do
    owner=$(stat -c '%u' "$p")
    mode=$(stat -c '%a' "$p")
    if [ "$owner" != 0 ] || [ $((8#$mode & 8#022)) -ne 0 ]; then
      echo "sandbox-check: CORRECTED $p: owner uid $owner and mode $mode were too open; set to root and go-w"
      sudo chown root "$p"
      sudo chmod go-w "$p"
    else
      echo "sandbox-check: $p is owned by root and not writable by group or others (mode $mode)"
    fi
    if [ "$p" = / ]; then break; fi
    p=$(dirname "$p")
  done
}
secure_path /usr/local/bin/wb-daemon
secure_path /usr/local/bin/wb-worker
secure_path /etc/apparmor.d/wb-daemon

# 3. The machine, as the tests will find it. Only reads; a value that cannot be read says so.
step "machine"
uname -srvm
sed -n 's/^PRETTY_NAME=//p' /etc/os-release 2>/dev/null || true
echo "user: $(id -un) uid $(id -u)"
echo "lsm: $(cat /sys/kernel/security/lsm 2>/dev/null || echo 'cannot read')"
# The Landlock ABI is the answer of landlock_create_ruleset(NULL, 0, VERSION) (syscall 444 on every
# architecture that has it). Not a sandbox test: it only asks the kernel for the number.
landlock_abi=$(python3 -I -c 'import ctypes,sys; r=ctypes.CDLL(None,use_errno=True).syscall(444,None,0,1); sys.stdout.write(str(r) if r>0 else "unavailable (errno %d)" % ctypes.get_errno())' 2>/dev/null || echo "unknown (no python3)")
echo "landlock abi: $landlock_abi"
echo "apparmor enabled: $(cat /sys/module/apparmor/parameters/enabled 2>/dev/null || echo 'cannot read')"
for k in kernel.apparmor_restrict_unprivileged_userns kernel.apparmor_restrict_unprivileged_unconfined \
  kernel.unprivileged_userns_clone user.max_user_namespaces kernel.yama.ptrace_scope kernel.io_uring_disabled; do
  echo "$k = $(sysctl -n "$k" 2>/dev/null || echo 'absent')"
done
if profile_line=$(sudo grep '^wb-daemon ' /sys/kernel/security/apparmor/profiles 2>/dev/null); then
  echo "apparmor profile wb-daemon: loaded ($profile_line)"
else
  echo "apparmor profile wb-daemon: NOT LOADED"
  die "the AppArmor profile wb-daemon is NOT LOADED after apparmor_parser -r; without it the sandbox cannot start, so no test can say anything. Read the machine lines above (kernel.apparmor_restrict_unprivileged_userns, lsm)"
fi
echo "session cgroup: $(cat /proc/self/cgroup 2>/dev/null || echo 'cannot read')"
echo "git: $(git --version 2>&1 | head -n 1)"
echo "disk:"
df -h / /mnt "$repo" 2>/dev/null || df -h /

# The tests find the installed programs here (the profile is tied to this path).
WB_DAEMON_BIN=/usr/local/bin/wb-daemon
WB_WORKER_BIN=/usr/local/bin/wb-worker
WB_WORKER_TEST_BIN=$worker_fault
export WB_DAEMON_BIN WB_WORKER_BIN WB_WORKER_TEST_BIN

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# restore_worker <when>: the installed wb-worker must be the normal build, byte for byte. A test that swapped in the
# failpoints build and did not put it back is named, and the normal build is installed again.
restore_worker() {
  if ! cmp -s "$worker_normal" /usr/local/bin/wb-worker; then
    echo "sandbox-check: the installed wb-worker was not the normal build $1; installing the normal build"
    WB_WORKER_BIN=$worker_normal install_worker
    cmp -s "$worker_normal" /usr/local/bin/wb-worker || die "the installed wb-worker is still not the normal build $1"
  fi
}

# run_tests <log> <cargo test arguments>: to a file, not a pipe, so that a helper process that outlives a test
# cannot hang the step. The log is shown afterwards. Sets rc, and passed from the "test result" lines.
rc=0
passed=0
run_tests() {
  local log=$1
  shift
  if timeout --kill-after=30 900 cargo test "$@" >"$log" 2>&1; then rc=0; else rc=$?; fi
  cat "$log"
  passed=$(sed -nE 's/^test result: [A-Za-z]+\. ([0-9]+) passed.*/\1/p' "$log" | awk '{ n += $1 } END { print n + 0 }')
}

# 4a. One named test: a measurement. It counts no key.
if [ -n "$measure" ]; then
  step "measurement of $measure"
  echo "sandbox-check: measurement, no criteria: this run reports what one test sees; it proves no key of 10C-01 .. 10C-21"
  run_tests "$work/measure.log" -p wb-daemon --test "$measure" -- --include-ignored --exact "$measure" --nocapture --test-threads=1
  [ "$rc" -eq 0 ] || die "measurement, no criteria: '$measure' failed (rc=$rc, $passed passed)"
  [ "$passed" -eq 1 ] || die "measurement, no criteria: expected exactly 1 passed test named '$measure', saw $passed"
  echo "sandbox-check: measurement, no criteria: '$measure' passed; no key counted"
  exit 0
fi

# 4b. Every key, one test at a time (10C-01 and 10C-02 change the machine and put it back). The ignored
# tests are included: [L] tests are #[ignore] on other machines. A key must find exactly one test and it must
# pass; a key with no test is MISSING and fails the run.
step "the 21 keys of 10C-01 .. 10C-21"
n_pass=0
n_fail=0
n_missing=0
summary=""
for i in $(seq 1 21); do
  nn=$(printf '%02d' "$i")
  key="10C-$nn"
  step "$key (t10c$nn)"
  restore_worker "before $key"
  # 10C-12 to 10C-15 (d_consent) need no sandbox: they use the build folder, where the daemon, the failpoints worker
  # and the fake agent lie together. Every other key uses the installed programs.
  case "$nn" in
    12 | 13 | 14 | 15) key_daemon="$target/debug/wb-daemon" ;;
    *) key_daemon=/usr/local/bin/wb-daemon ;;
  esac
  WB_DAEMON_BIN=$key_daemon run_tests "$work/$nn.log" -p wb-acceptance "${test_targets[@]}" -- --include-ignored --test-threads=1 "t10c$nn"
  if [ "$rc" -eq 0 ] && [ "$passed" -eq 1 ]; then
    verdict=PASS
    n_pass=$((n_pass + 1))
  elif [ "$rc" -eq 0 ] && [ "$passed" -eq 0 ]; then
    verdict="MISSING (no test t10c$nn)"
    n_missing=$((n_missing + 1))
  else
    verdict="FAIL (rc=$rc, $passed passed)"
    n_fail=$((n_fail + 1))
  fi
  echo "sandbox-check: KEY $key $verdict"
  summary="$summary$key $verdict"$'\n'
done

restore_worker "after the last key"

# 4c. The keys of the ignored-files task that need the installed sandbox (docs/specs/WB-010-tasks-ignored-files.md, I-02), and
# t12a10p_ of WB-012 part A (12A-10 `process`: a clean stop deletes out/, home/ and tmp/ of the attempt). Each
# is found in d_sandbox.rs by the prefix of its name (exactly one test), run by its full name, and must pass once. The prefix
# ends in an underscore, so t10i04p_ is never taken for t10i04_ of d_ignored.rs. These tests need git 2.45 or newer: without
# it each key is MISSING with that reason (counted, and it fails the run).
step "the 5 keys of the ignored-files task (I-02) and of 12A-10 process"
git_ok=0
git_line=$(git --version 2>&1 | head -n 1)
git_nums=$(printf '%s' "$git_line" | sed -nE 's/^git version ([0-9]+)\.([0-9]+).*/\1 \2/p')
if [ -n "$git_nums" ]; then
  read -r git_major git_minor <<<"$git_nums"
  if [ "$git_major" -gt 2 ] || { [ "$git_major" -eq 2 ] && [ "$git_minor" -ge 45 ]; }; then git_ok=1; fi
fi
i_prefixes=(t10i03p_ t10i04p_ t10i08_ t10i09p_ t12a10p_)
i_pass=0
i_fail=0
i_missing=0
for prefix in "${i_prefixes[@]}"; do
  step "$prefix"
  restore_worker "before $prefix"
  mapfile -t found < <(awk -v p="$prefix" '/^(async )?fn / { n = $0; sub(/^(async )?fn /, "", n); sub(/\(.*/, "", n); if (index(n, p) == 1) print n }' "$tests_dir/d_sandbox.rs")
  if [ "${#found[@]}" -ne 1 ]; then
    verdict="MISSING (${#found[@]} tests of d_sandbox.rs start with $prefix, expected 1)"
    i_missing=$((i_missing + 1))
  elif [ "$git_ok" -ne 1 ]; then
    verdict="MISSING (NOT RUN: git 2.45 or newer is needed, this is: ${git_line:-no git})"
    i_missing=$((i_missing + 1))
  else
    WB_DAEMON_BIN=/usr/local/bin/wb-daemon run_tests "$work/i-$prefix.log" -p wb-acceptance --test d_sandbox -- --include-ignored --exact "${found[0]}" --test-threads=1
    if [ "$rc" -eq 0 ] && [ "$passed" -eq 1 ]; then
      verdict="PASS (${found[0]})"
      i_pass=$((i_pass + 1))
    else
      verdict="FAIL (${found[0]}: rc=$rc, $passed passed)"
      i_fail=$((i_fail + 1))
    fi
  fi
  echo "sandbox-check: KEY $prefix $verdict"
  summary="$summary$prefix $verdict"$'\n'
done
restore_worker "after the keys of the ignored-files task and 12A-10"

# The two Linux tests of wb-daemon that run on the installed programs. They are no criteria and count no key, but a
# failure is a failure of the run, and so is a test that does not run (exactly one test must pass, found by its exact name).
step "the two tests of wb-daemon on the installed programs (no criteria)"
n_extra_fail=0
for t in launcher_starts_worker probe_passes; do
  step "wb-daemon: $t"
  restore_worker "before $t"
  run_tests "$work/extra-$t.log" -p wb-daemon --test "$t" -- --include-ignored --exact "$t" --test-threads=1
  if [ "$rc" -eq 0 ] && [ "$passed" -eq 1 ]; then
    echo "sandbox-check: EXTRA $t PASS (no criterion)"
  else
    echo "sandbox-check: EXTRA $t FAIL (rc=$rc, $passed passed)"
    n_extra_fail=$((n_extra_fail + 1))
  fi
done
restore_worker "after the extra tests"

# The last step: the daemon and the worker that we ship, built with no feature, installed at the path of the profile.
# Until now only the failpoints daemon built a sandbox. probe_passes takes the daemon from WB_DAEMON_BIN, starts the
# launcher with no fault argument, and the worker next to the daemon runs its self-check in the sandbox: exit 0 only if
# the sandbox was built and the self-check passed. This is the last step, so nothing is put back after it: the machine
# ends with the normal build installed.
step "normal build of wb-daemon and wb-worker (no criterion)"
normal_ok=1
cargo build -q -p wb-daemon -p wb-worker --target-dir "$repo/target/sandbox-normal" || normal_ok=0
normal_daemon="$repo/target/sandbox-normal/debug/wb-daemon"
if [ "$normal_ok" -eq 1 ]; then
  # Neither program may hold a test-only text, or the proof below says nothing about the shipped build.
  while IFS= read -r text; do
    if grep -a -q -F -e "$text" "$normal_daemon"; then echo "sandbox-check: the normal wb-daemon holds the test-only text '$text'"; normal_ok=0; fi
  done < <(switch_texts wb-daemon)
fi
if [ "$normal_ok" -eq 1 ]; then
  sudo install -m 0755 -o root -g root "$normal_daemon" /usr/local/bin/wb-daemon
  WB_WORKER_BIN=$worker_normal install_worker
  secure_path /usr/local/bin/wb-daemon
  secure_path /usr/local/bin/wb-worker
  cmp -s "$normal_daemon" /usr/local/bin/wb-daemon || { echo "sandbox-check: the installed wb-daemon is not the normal build"; normal_ok=0; }
fi
if [ "$normal_ok" -eq 1 ]; then
  WB_DAEMON_BIN=/usr/local/bin/wb-daemon run_tests "$work/extra-normal.log" -p wb-daemon --test probe_passes -- --include-ignored --exact probe_passes --test-threads=1
  if [ "$rc" -ne 0 ] || [ "$passed" -ne 1 ]; then normal_ok=0; fi
fi
if [ "$normal_ok" -eq 1 ]; then
  echo "sandbox-check: EXTRA normal_build PASS (no criterion)"
else
  echo "sandbox-check: EXTRA normal_build FAIL"
  n_extra_fail=$((n_extra_fail + 1))
fi

step "summary"
printf '%s' "$summary"
echo "sandbox-check: KEYS pass=$n_pass fail=$n_fail missing=$n_missing of 21; extra tests failed: $n_extra_fail of 3"
echo "sandbox-check: IGNORED-FILES AND 12A-10 KEYS pass=$i_pass fail=$i_fail missing=$i_missing of 5"
if [ "$n_pass" -ne 21 ] || [ "$n_fail" -ne 0 ] || [ "$n_missing" -ne 0 ]; then die "not all 21 keys passed"; fi
if [ "$i_pass" -ne 5 ] || [ "$i_fail" -ne 0 ] || [ "$i_missing" -ne 0 ]; then die "not all 5 keys of the ignored-files task and 12A-10 passed"; fi
if [ "$n_extra_fail" -ne 0 ]; then die "$n_extra_fail of the 3 extra steps (launcher_starts_worker, probe_passes, normal_build) failed"; fi
echo "sandbox-check: passed"
