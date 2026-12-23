#!/usr/bin/env bash
# The root cases of WB-008 8A-35 and 8B-13, run as real root (docs/specs/WB-008-tasks.md B-04, 2.15).
#
#   scripts/root-refusal-check.sh      takes no argument; run from anywhere
#
# The `linux` job of ci.yml runs as root in its container and drops to the user `wb` for the Check step only.
# After that step this script runs the two tests that refuse a root user, with the test binaries that the
# Check step already built. It builds nothing, needs no credential and no environment of the test cluster, and
# runs the tests with a clean environment. It must stay that way (design review of 2026-12-23): no build tool
# call, no credential, no variable of a data store, no privilege escalation.
#
# Each test must report exactly one passed test and print its marker line, `RAN AS ROOT: 8A-35` and
# `RAN AS ROOT: 8B-13`. Anything else fails, also when no test matches. Exit 0 only if both pass.
set -euo pipefail

[ "$#" -eq 0 ] || { echo "root-refusal-check: takes no argument" >&2; exit 2; }

die() { echo "root-refusal-check: $*" >&2; exit 1; }

[ "$(id -u)" -eq 0 ] || die "must run as root (uid 0); it is the root case"
# A throwaway container or runner only, so nobody runs this as root on a workstation by mistake.
if [ ! -e /.dockerenv ] && [ -z "${GITHUB_ACTIONS:-}" ]; then
  die "refusing to run as root outside a container or a hosted runner (no /.dockerenv, no GITHUB_ACTIONS)"
fi

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
deps="$root/target/debug/deps"
[ -d "$deps" ] || die "$deps not found: the Check step has not built the test binaries"

# newest_bin <test target>: the newest executable file named <target>-<hash> with no extension.
newest_bin() {
  local f best=""
  for f in "$deps/$1"-*; do
    [ -f "$f" ] && [ -x "$f" ] || continue
    case "${f##*/}" in *.*) continue ;; esac
    if [ -z "$best" ] || [ "$f" -nt "$best" ]; then best=$f; fi
  done
  [ -n "$best" ] || return 1
  printf '%s\n' "$best"
}

out=$(mktemp)
trap 'rm -f "$out"' EXIT

# run_case <test target> <test name prefix> <marker>
run_case() {
  local target=$1 prefix=$2 marker=$3 bin
  bin=$(newest_bin "$target") || die "no test binary $target-<hash> in $deps (the Check step builds it)"
  echo "==> $target $prefix"
  # Clean environment: the tests need no variable of the Check step.
  if ! (cd "$root" && env -i PATH="$PATH" HOME="${HOME:-/root}" RUST_BACKTRACE=1 "$bin" "$prefix" --nocapture --test-threads=1) >"$out" 2>&1; then
    tail -n 30 "$out" >&2
    die "$target $prefix failed"
  fi
  grep -qE '^test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; [0-9]+ filtered out' "$out" \
    || { tail -n 30 "$out" >&2; die "$target $prefix did not report exactly 1 passed test (a missing test is a failure)"; }
  grep -qF "$marker" "$out" || { tail -n 30 "$out" >&2; die "$target $prefix passed but did not print '$marker'"; }
  echo "root-refusal-check: PASS $marker"
}

run_case n_enroll t8a35_ "RAN AS ROOT: 8A-35"
run_case n_channel t8b13_ "RAN AS ROOT: 8B-13"
echo "root-refusal-check: both root cases passed"
