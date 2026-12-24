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
# The daemon starts the wb-worker next to itself, and the skip of the isolation accepts only the wb-fake-agent there.
cargo build -q -p wb-worker -p wb-fake-agent --target-dir "$acceptance_target"
export WB_SERVER_BIN="$acceptance_target/debug/wb-server"
export WB_DAEMON_BIN="$acceptance_target/debug/wb-daemon"
# CI-11 on the binaries themselves: a build without features holds no test-only switch. Both are built
# here, since `cargo test` does not surely build both. The failpoints binaries are the control: without
# a hit there, the search would prove nothing.
step "no test-only switch in wb-server and wb-daemon"
cargo build -q -p wb-server -p wb-daemon
grep -a -q 'isolation is off (test build)' "$acceptance_target/debug/wb-daemon" \
  || { echo "check.sh: control failed: no isolation warning in the failpoints build of wb-daemon" >&2; exit 1; }
for name in wb-server wb-daemon; do
  grep -a -q 'WB_TEST_' "$acceptance_target/debug/$name" \
    || { echo "check.sh: control failed: no WB_TEST_ in the failpoints build of $name" >&2; exit 1; }
  plain="${CARGO_TARGET_DIR:-$PWD/target}/debug/$name"
  [ -f "$plain" ] || { echo "check.sh: $plain is missing" >&2; exit 1; }
  if grep -a -q -e 'WB_TEST_' -e 'WB_FAILPOINTS' -e 'isolation is off (test build)' "$plain"; then
    echo "check.sh: $name built without features holds a test-only switch" >&2; exit 1
  fi
done
step "cargo test --workspace"
mkdir -p target
test_out="$PWD/target/check-cargo-test.out"  # cargo test output only: no secrets (tests never print them)
CARGO_TERM_COLOR=never cargo test --workspace --no-fail-fast 2>&1 | tee "$test_out"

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
    else if (n ~ /^t10[ab][0-9][0-9]/) seen[substr(n, 1, 6)]++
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
      key = km[1]; min = (km[2] == "") ? 1 : km[2] + 0
      if (!(kv[1] in total)) order[++ng] = kv[1]
      total[kv[1]]++
      if (seen[key] >= min) { hit[kv[1]]++; tests[kv[1]] += seen[key] }
      else miss[kv[1]] = miss[kv[1]] " " key "(" seen[key] + 0 "/" min " tests)"
    }
    bad = 0
    for (g = 1; g <= ng; g++) {
      k = order[g]
      printf "    %-6s %d/%d criteria with a passing test, %d passing tests\n", k, hit[k] + 0, total[k], tests[k] + 0
      if (miss[k] != "") { printf "check.sh: %s: no passing test for:%s\n", k, miss[k] > "/dev/stderr"; bad = 1 }
    }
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
