#!/usr/bin/env bash
# The single check command (WB-001 contract 2.13). Run from anywhere; takes no options.
# Needs the throwaway Postgres cluster: scripts/pg-test-cluster.sh start
set -euo pipefail

[ "$#" -eq 0 ] || { echo "check.sh: takes no options" >&2; exit 2; }
cd "$(dirname "${BASH_SOURCE[0]}")/.."

# This command never blesses the proto baseline (a stale export would make A-12 pass trivially).
unset WB_BLESS_PROTO_BASELINE
# The environment must not move or replace the clippy configuration (the wb-workflow ban lives in
# the committed clippy.toml): CLIPPY_CONF_DIR would point clippy at another directory.
unset CLIPPY_CONF_DIR

file_owner_mode() {  # prints "<uid> <octal mode>" of $1
  if stat -c '%u %a' "$1" 2>/dev/null; then return; fi
  stat -f '%u %Lp' "$1"
}

if [ -z "${WB_TEST_OWNER_DATABASE_URL:-}" ] || [ -z "${WB_TEST_APP_DATABASE_URL:-}" ]; then
  env_file="${WB_PG_DIR:-${TMPDIR:-/tmp}/wb-pg-test-54329}/env"
  # Source only a regular file we own with mode 600 (the temp dir may be shared).
  if [ -f "$env_file" ] && [ ! -L "$env_file" ] \
     && [ "$(file_owner_mode "$env_file")" = "$(id -u) 600" ]; then
    # shellcheck disable=SC1090
    . "$env_file"
  fi
fi
if [ -z "${WB_TEST_OWNER_DATABASE_URL:-}" ] || [ -z "${WB_TEST_APP_DATABASE_URL:-}" ]; then
  echo "check.sh: WB_TEST_OWNER_DATABASE_URL and WB_TEST_APP_DATABASE_URL are not set." >&2
  echo "check.sh: run 'scripts/pg-test-cluster.sh start', then 'source <printed path>'." >&2
  exit 1
fi

step() { echo "==> $*"; }

# git: the ignored-files tests (tests/d_ignored.rs) and a unit test of wb-daemon (SHA-256 repositories) run git, and the
# reftable half of t10i09 needs 2.45 or newer. A missing or older git is a failure here, named, and never a pass; on a
# Linux container run ci-linux-setup.sh (it installs git), on a Mac `brew install git`.
step "git for the ignored-files tests"
git_line=$(git --version 2>&1 | head -n 1) || true
echo "check.sh: $git_line"
git_nums=$(printf '%s' "$git_line" | sed -nE 's/^git version ([0-9]+)\.([0-9]+).*/\1 \2/p')
if [ -z "$git_nums" ]; then
  echo "check.sh: NOT RUN: no git found; the tests t10i02, t10i04, t10i05, t10i07, t10i09, t12e12 and t12e13 need git 2.45 or newer" >&2
  exit 1
fi
read -r git_major git_minor <<<"$git_nums"
if [ "$git_major" -lt 2 ] || { [ "$git_major" -eq 2 ] && [ "$git_minor" -lt 45 ]; }; then
  echo "check.sh: NOT RUN: git 2.45 or newer is needed (reftable in t10i09), this is: $git_line" >&2
  exit 1
fi

step "cargo fmt --all --check"
cargo fmt --all --check
step "cargo clippy --workspace --all-targets -- -D warnings"
cargo clippy --workspace --all-targets -- -D warnings
step "cargo check --workspace --all-targets"
cargo check --workspace --all-targets
# The acceptance harness runs these binaries (wb-server, and wb-daemon since WB-008). Own target dir: the
# failpoints build never shares the default one (3C-04), so the default build never gets the feature (CI-11).
# One cargo call builds both, so the shared dependencies are built once.
acceptance_target="$PWD/target/wb-acceptance"
step "cargo clippy -p wb-server -p wb-daemon --features failpoints -- -D warnings"
cargo clippy -p wb-server -p wb-daemon --features failpoints --target-dir "$acceptance_target" -- -D warnings
step "cargo build -p wb-server -p wb-daemon --features failpoints"
cargo build -q -p wb-server -p wb-daemon --features failpoints --target-dir "$acceptance_target"
# WB-010 part C: the wb-worker that the daemon starts next to itself in the acceptance tests is the failpoints build
# (it knows the test switches of crates/wb-worker/src/failpoint.rs, which only a daemon that skips the isolation
# sends). It is built alone: wb-server is never built together with wb-daemon and wb-worker in the shipped image.
# The skip of the isolation accepts only the wb-fake-agent there.
step "cargo clippy and cargo test -p wb-worker --features failpoints"
cargo clippy -p wb-worker --features failpoints --target-dir "$acceptance_target" -- -D warnings
cargo build -q -p wb-worker --features failpoints --target-dir "$acceptance_target"
cargo build -q -p wb-fake-agent --target-dir "$acceptance_target"
# The unit tests of the worker, once more with the feature: without it the half of the test of failpoint.rs that
# accepts the switches never runs. wb-worker has no library target, so --bins holds all its unit tests.
CARGO_TERM_COLOR=never cargo test -p wb-worker --features failpoints --bins --target-dir "$acceptance_target"
# The same for the daemon: its unit tests with the feature (failpoint.rs and the code behind the switches) ran only
# on a developer's machine before. wb-daemon has no library target either. Same target directory as the builds above.
step "cargo test -p wb-daemon --features failpoints (unit tests)"
CARGO_TERM_COLOR=never cargo test -p wb-daemon --features failpoints --bins --target-dir "$acceptance_target"
export WB_SERVER_BIN="$acceptance_target/debug/wb-server"
export WB_DAEMON_BIN="$acceptance_target/debug/wb-daemon"
# CI-11 on the binaries themselves: a build without features holds no test-only text. All three are built here, since
# `cargo test` does not surely build them. The failpoints binaries are the control: each text of the list must be
# found there, or the search would prove nothing. The list is scripts/switch-texts.sh (shared with the search of the
# release binaries in scripts/check-extra.sh).
# shellcheck source=scripts/switch-texts.sh
. scripts/switch-texts.sh
step "no test-only text in wb-server, wb-daemon and wb-worker"
cargo build -q -p wb-server -p wb-daemon -p wb-worker
for name in wb-server wb-daemon wb-worker; do
  while IFS= read -r text; do
    grep -a -q -F -e "$text" "$acceptance_target/debug/$name" \
      || { echo "check.sh: control failed: no '$text' in the failpoints build of $name" >&2; exit 1; }
  done < <(switch_controls "$name")
  plain="${CARGO_TARGET_DIR:-$PWD/target}/debug/$name"
  [ -f "$plain" ] || { echo "check.sh: $plain is missing" >&2; exit 1; }
  while IFS= read -r text; do
    if grep -a -q -F -e "$text" "$plain"; then
      echo "check.sh: $name built without features holds the test-only text '$text'" >&2; exit 1
    fi
  done < <(switch_texts "$name")
done
step "cargo test --workspace"
mkdir -p target
test_out="$PWD/target/check-cargo-test.out"  # cargo test output only: no secrets (tests never print them)
# On Linux the real wb-worker outside the sandbox ends with exit 30 (its self-check), unless it is the failpoints build
# that the tests start with --failpoint-skip-self-check (WB-010-tasks-c.md section 12, choice 2). So the integration tests
# of wb-worker that start it (all of crates/wb-worker/tests except version.rs) run once, in a run of their own with the
# feature; the feature is never switched on for the whole workspace. The plain run leaves them out, and still runs the
# unit tests and tests/version.rs of the worker (the version test needs no sandbox). Both runs go into one output file, so
# the acceptance summary below sees every test. A count below proves that no test of the worker is lost.
# ponytail: tests/version.rs runs in both runs (3 tests twice); the summary needs at least 9, so it stays correct.
plain_out="$PWD/target/check-cargo-test-plain.out"
worker_out="$PWD/target/check-cargo-test-worker.out"
plain_rc=0
worker_rc=0
CARGO_TERM_COLOR=never cargo test --workspace --exclude wb-worker --no-fail-fast 2>&1 | tee "$plain_out" || plain_rc=$?
step "cargo test -p wb-worker (unit tests and version.rs, no feature)"
CARGO_TERM_COLOR=never cargo test -p wb-worker --no-fail-fast --bins --test version 2>&1 | tee -a "$plain_out" || plain_rc=$?
step "cargo test -p wb-worker --features failpoints --test '*' (the tests that start the worker)"
CARGO_TERM_COLOR=never cargo test -p wb-worker --features failpoints --no-fail-fast --test '*' 2>&1 | tee "$worker_out" || worker_rc=$?
cat "$plain_out" "$worker_out" >"$test_out"
[ "$plain_rc" -eq 0 ] && [ "$worker_rc" -eq 0 ] || { echo "check.sh: cargo test failed (plain run $plain_rc, worker run $worker_rc)" >&2; exit 1; }

# No test of the worker is lost: every file of crates/wb-worker/tests ran in the run with the feature, and what that
# run reports (passed, failed, ignored) is as many tests as the binaries list.
step "no test of wb-worker lost"
for file in crates/wb-worker/tests/*.rs; do
  name=$(basename "$file")
  grep -q "^ *Running tests/$name " "$worker_out" \
    || { echo "check.sh: tests/$name of wb-worker did not run in the run with the feature failpoints" >&2; exit 1; }
done
listed=$(cargo test -p wb-worker --features failpoints --test '*' -- --list 2>/dev/null | sed -nE 's/^([0-9]+) tests?, .*/\1/p' | awk '{ n += $1 } END { print n + 0 }')
reported=$(sed -nE 's/^test result: [A-Za-z]+\. ([0-9]+) passed; ([0-9]+) failed; ([0-9]+) ignored.*/\1 \2 \3/p' "$worker_out" | awk '{ n += $1 + $2 + $3 } END { print n + 0 }')
[ "$listed" -gt 0 ] && [ "$listed" -eq "$reported" ] \
  || { echo "check.sh: the run with the feature failpoints reports $reported tests of wb-worker, the binaries list $listed" >&2; exit 1; }
echo "    wb-worker: $reported tests ran with the feature failpoints (the same number as listed)"

# 3C-09: show that the acceptance criteria ran, per group. Runs only after a green cargo test.
# EXPECTED PREFIXES (edit here; one entry per line, "GROUP=key" or "GROUP=key:min"). A key is a
# test-name prefix (t3aNN, t3bNN, t3cNN, t5aNN) or the prefix of a test binary or test name (ciNN, as in
# tests/ci02_modules.rs). Each key needs at least "min" passing tests (default 1). A key may appear
# in two groups (CI-08 and CI-10 reuse t3b26, t3b27 and t3c06): each entry counts as its own criterion.
# 3B: 3B-18 and 3B-25 have no black-box test (unit level).
# CI-05 is keyed by the proto_check test binary (any passing test in it). CI-12 (Rust part: fmt and
# clippy) has no key: the summary prints an informational line for it.
# 5A (WB-005, tests of crates/wb-acceptance/tests/w_node_check.rs and w_static.rs): 5A-09, 5A-11 to
# 5A-19 and 5A-69 (11 criteria) only. 5A-64 has no key: its tests are #[ignore]d, so cargo test never prints "ok" for them;
# scripts/check-web.sh runs them with --ignored (step "e2e output scan"). 5A-10 (this summary) and
# 5A-01 to 5A-08, 5A-20 to 5A-63, 5A-65 to 5A-68 and 5A-70 (Vitest and Playwright) are counted by scripts/web/summary.mjs.
# t3c08 (version flag) has the same 3 tests in each of wb-server, wb-daemon and wb-worker
# (crates/*/tests/version.rs). The awk cannot tell the crate, so it requires 3 tests x 3 crates = 9
# passing tests: a missing crate or a missing test gives fewer than 9.
version_min=9
expected=()
i=1; while [ "$i" -le 36 ]; do expected+=("3A=t3a$(printf %02d "$i")"); i=$((i + 1)); done
i=1; while [ "$i" -le 29 ]; do
  case "$i" in 18|25) ;; *) expected+=("3B=t3b$(printf %02d "$i")") ;; esac
  i=$((i + 1))
done
i=1; while [ "$i" -le 8 ]; do
  case "$i" in 8) expected+=("3C=t3c08:$version_min") ;; *) expected+=("3C=t3c$(printf %02d "$i")") ;; esac
  i=$((i + 1))
done
i=9; while [ "$i" -le 19 ]; do
  case "$i" in 10) ;; *) expected+=("5A=t5a$(printf %02d "$i")") ;; esac
  i=$((i + 1))
done
expected+=("5A=t5a69")
# 8A to 8D (WB-008, tests t8aNN_ to t8dNN_ of crates/wb-acceptance): ids are expected only for a part that has
# its tests, so a part that is not built yet is never a failure here. Parts a to d (A-06, B-03, C-03, D-03) have
# them; each later part adds its letter. One id has one test: 8A has 38 ids, 8B 18, 8C 33, 8D 11
# (docs/specs/WB-008-tasks.md section 4). The set is fixed here, never taken from the environment.
# 8A-28 has no Rust test and is left out by name: scripts/stack-check.sh proves it (WB-008 task A-02).
# The test of 8A-37 is its server half; the compose half is in stack-check.sh too.
wb8_parts="a b c d"
for part in $wb8_parts; do
  case "$part" in a) last=38 ;; b) last=18 ;; c) last=33 ;; d) last=11 ;; *) echo "check.sh: unknown WB-008 part '$part'" >&2; exit 1 ;; esac
  i=1; while [ "$i" -le "$last" ]; do
    case "$part$i" in
      a28) ;;  # 8A-28: stack-check.sh
      *) expected+=("8$(echo "$part" | tr a-d A-D)=t8$part$(printf %02d "$i")") ;;
    esac
    i=$((i + 1))
  done
done
# 9B (WB-009, crates/wb-acceptance/tests/o_limits.rs): the four criteria with an acceptance test. The others
# have tests in wb-store and wb-server (docs/specs/WB-009-tasks.md). 9A runs only in the two service jobs of ci.yml.
expected+=("9B=t9b03" "9B=t9b04" "9B=t9b05" "9B=t9b08")
# 9C (o_break_glass.rs): 9C-07 and 9C-08 are proved in crates/wb-store/tests/migration.rs (m2_ cases).
expected+=("9C=t9c01" "9C=t9c02" "9C=t9c03" "9C=t9c04" "9C=t9c05" "9C=t9c06" "9C=t9c09" "9C=t9c10" "9C=t9c11" "9C=t9c12" "9C=t9c13")
# 10A (WB-010 part A, crates/wb-worker/tests): one test per criterion. The Linux half of 10A-02 runs on Linux only.
i=1; while [ "$i" -le 20 ]; do expected+=("10A=t10a$(printf %02d "$i")"); i=$((i + 1)); done
# 10B (WB-010 part B): t10b02 in tests/ci11_features.rs, the rest in tests/d_supervisor.rs. One test per criterion.
i=1; while [ "$i" -le 18 ]; do expected+=("10B=t10b$(printf %02d "$i")"); i=$((i + 1)); done
# 10C (WB-010 part C): only the four consent criteria, in crates/wb-acceptance/tests/d_consent.rs, run here on every
# system (they use a pseudo terminal, no sandbox). The other 17 keys need the installed sandbox: the job sandbox-linux
# counts them (scripts/sandbox-check.sh, 21 keys).
i=12; while [ "$i" -le 15 ]; do expected+=("10C=t10c$(printf %02d "$i")"); i=$((i + 1)); done
# The ignored-files task (docs/specs/WB-010-tasks-ignored-files.md, tests/d_ignored.rs): the keys that run on every system,
# counted by the full name up to the underscore. The underscore matters: t10i04p_ and t10i09p_ (the sandbox halves, run by
# scripts/sandbox-check.sh) and t10i03c_ and t10i01_ (the container job) are other keys and never satisfy these. Each half
# is a key of its own.
for k in t10i02_ t10i04_ t10i05_ t10i07_ t10i09_; do expected+=("10I=$k"); done
# WB-012 part A (12A, d_owner.rs, convert.rs of wb-proto, d_supervisor.rs), part B (12B, n_enroll.rs, n_rootful.rs) and
# WB-011 part A (11A, r_definitions.rs, r_submit.rs). Each key is a full name up to the underscore and has exactly one test
# ("key:1:1": none is a failure, and two are a failure too, so a renamed or copied test cannot hide). The letters after the
# number are other keys that other jobs run: t12a02k_ and t12a10c_ (scripts/container-check.sh), t12a10p_
# (scripts/sandbox-check.sh); they are ignored tests and never count here. t12a10_ is the case with the isolation switch only.
# Not here, printed as NOT RUN below: 12A-11, 12A-13 to 12A-15, 12B-21b (t12b21b_).
for i in 01 02 03 04 05 06 07 08 09 10 12; do expected+=("12A=t12a${i}_:1:1"); done
for i in 01 02 03 04 05 20 22; do expected+=("12B=t12b${i}_:1:1"); done
expected+=("12B=t12b21a_:1:1")
# Step 1 of the second wave (T12a, T12b): the end-to-end halves of 12B-23, 12B-25a, 12E-12 and 12E-13 (12E-13 stays partial until
# 11C-16). The unit tests t12b23u_, t12b25au_ and t12e12u_ are other keys and never satisfy these.
expected+=("12B=t12b23_:1:1" "12B=t12b25a_:1:1" "12E=t12e12_:1:1" "12E=t12e13_:1:1")
# T9b: the 18 server tests of 12B-26 (runs_tests.rs, policy.rs); at least 18, so a removed test cannot hide.
expected+=("12B=t12b26u_:18")
# Step 2 of the second wave: the unit tests of the egress proxy (T7, crates/wb-daemon/src/egress.rs; at least as many as exist today:
# 1, 2, 2, 1, 1, 7 and 2, so a removed test cannot hide; a new test of a key needs its minimum raised here) and the record tests (t12e18_ 4 tests, t12e20_ 17, t12e21_ 7; at least that many). The 17 of t12e20_ are 12 in g_records.rs and 5 in harness_selftest.rs; the 5 include the inert child t12e20_guard_machine_child, which runs only inside its parent t12e20_guard_machine_refuses_in_a_child_process, so 16 tests run on their own and the minimum 17 counts the child as one.
# The sandbox halves t12e01p_ to t12e07p_ and t12e22p_ are other keys that scripts/sandbox-check.sh counts.
expected+=("12E=t12e01_:1" "12E=t12e02_:2" "12E=t12e03_:2" "12E=t12e04_:1" "12E=t12e05_:1" "12E=t12e06_:7" "12E=t12e22_:2")
expected+=("12E=t12e18_:4" "12E=t12e20_:17" "12E=t12e21_:7")
# WB-012 part C (12C), the first key (group label 12C-52a-event-part: only the event half of 12C-52 (a), not the criterion) (T19, crates/wb-acceptance/tests/d_result_reference.rs): the three tests of the event half
# of 12C-52 (a), at least 3: the worker and the daemon write no hash into the result reference, and the adapter spec asks for
# none outside the evidence. This is all of part C that runs here; 12C-52 is never counted as passed (see the printed lines below).
expected+=("12C-52a-event-part=t12c52a_:3")
i=1; while [ "$i" -le 15 ]; do expected+=("11A=t11a$(printf %02d "$i")_:1:1"); i=$((i + 1)); done
expected+=("CI-01=ci01" "CI-02=ci02" "CI-03=ci03" "CI-06=ci06" "CI-07=ci07" "CI-11=ci11" "CI-05=ci05")
expected+=("CI-08=t3b26" "CI-08=t3b27" "CI-10=t3c06")

step "acceptance summary (3C-09)"
awk -v expect="${expected[*]}" '
  /^ *Running /  { bin = ($2 == "unittests") ? $3 : $2; sub(/.*\//, "", bin); sub(/\.rs$/, "", bin); next }
  /^ *Doc-tests/ { bin = ""; next }
  $1 == "test" && $NF == "ok" && $(NF - 1) == "..." {
    n = $2; sub(/.*::/, "", n)
    if (n ~ /^t3[abc][0-9][0-9]/)  seen[substr(n, 1, 5)]++
    else if (n ~ /^t5a[0-9][0-9]/) seen[substr(n, 1, 5)]++
    else if (n ~ /^t8[a-d][0-9][0-9]/) seen[substr(n, 1, 5)]++
    else if (n ~ /^t9[bc][0-9][0-9]/) seen[substr(n, 1, 5)]++
    else if (n ~ /^t10[abc][0-9][0-9]/) seen[substr(n, 1, 6)]++
    else if (n ~ /^t10i[0-9][0-9]_/) seen[substr(n, 1, 7)]++
    else if (match(n, /^t1[12][abce][0-9][0-9][a-z]?_/)) seen[substr(n, 1, RLENGTH)]++
    else if (match(n, /^ci[0-9][0-9]_t3c[0-9][0-9]_/)) seen[substr(n, 6, 5)]++
    if (n ~ /^ci[0-9][0-9]/)       seen[substr(n, 1, 4)]++
    else if (bin ~ /^ci[0-9][0-9]_/) seen[substr(bin, 1, 4)]++
    if (bin == "proto_check") seen["ci05"]++
  }
  END {
    ne = split(expect, e, " ")
    for (j = 1; j <= ne; j++) {
      split(e[j], kv, "=")
      split(kv[2], km, ":")
      key = km[1]; min = (km[2] == "") ? 1 : km[2] + 0; max = (km[3] == "") ? 0 : km[3] + 0
      if (!(kv[1] in total)) order[++ng] = kv[1]
      total[kv[1]]++
      if (seen[key] >= min) { hit[kv[1]]++; tests[kv[1]] += seen[key] }
      else miss[kv[1]] = miss[kv[1]] " " key "(" seen[key] + 0 "/" min " tests)"
      if (max > 0 && seen[key] > max) miss[kv[1]] = miss[kv[1]] " " key "(" seen[key] " tests, at most " max ")"
    }
    bad = 0
    for (g = 1; g <= ng; g++) {
      k = order[g]
      printf "    %-6s %d/%d criteria with a passing test, %d passing tests\n", k, hit[k] + 0, total[k], tests[k] + 0
      if (miss[k] != "") { printf "check.sh: %s: no passing test for:%s\n", k, miss[k] > "/dev/stderr"; bad = 1 }
    }
    print "    12A-11: NOT RUN: not in this wave, waits for the answer 11-PM-2 (credentialInjection = env for process)"
    print "    12A-13, 12A-14, 12A-15: NOT RUN: moved out of this wave, they come with WB-011 part B (the receipt path and the dispatcher)"
    print "    12B-21b: NOT RUN: needs the dispatcher of WB-011 part B (12B-21 is accepted only when 12B-21a and 12B-21b pass)"
    print "    12A-02/12A-08 (no container starts, t12a02k_) and 12A-10 (t12a10p_, t12a10c_): run by the jobs sandbox-container and sandbox-linux"
    print "    12E-08, 12E-09: run by the job service-linux (s_wb012_e08_, s_wb012_e09_)"
    print "    12E-07 (t12e07p_, job sandbox-linux) and 12E-10 (s_wb012_e10_, job service-linux): process half only; the container halves are in the job sandbox-container (keys t12e07k_, t12e10k_)"
    print "    12E-13: PARTIAL: the end-to-end half runs here (t12e13_); the rest waits for 11C-16"
    print "    12E-11, 12E-15 to 12E-17, 12B-24, 12B-25b, 12B-27: NOT RUN: not in this wave, they come with later parts of WB-012 and WB-011"
    print "    12C-52: PARTIAL: only its event half (a) is proven here (t12c52a_: no hash in the result reference); the columns of (a) wait for WB-011 parts C and E, half (b) waits for the command of WB-012 part C"
    print "    12C-01 to 12C-51 and 11E-21: NOT RUN: the rest of part C waits for the WB-011 evidence store and the command of WB-012 part C"
    print "    CI-12 (Rust part): shown by the fmt and clippy ==> lines above"
    print "    CI-04 (TS), CI-12 (JS), CI-15, licence check: shown by the web ==> lines below"
    exit bad
  }' "$test_out" || { echo "check.sh: 3C-09 failed: some expected acceptance tests did not run" >&2; exit 1; }
step "wb-server openapi matches crates/wb-server/openapi.json"
cargo run -q -p wb-server -- openapi | diff -u crates/wb-server/openapi.json -
# Last step (WB-005 D-02): needs the Node of .nvmrc and Playwright browsers (check-web.sh says how to
# install them), WB_SERVER_BIN (exported above) and the two database URLs (checked above).
step "web checks (WB-005)"
scripts/check-web.sh
echo "check.sh: all checks passed"
