#!/usr/bin/env bash
# The second check script (WB-004 T4-13, docs/specs/WB-004-tasks.md 2.11). The local proof and the
# hosted jobs msrv, deny, release and workflow-lint all call this script, one subcommand each.
# scripts/check.sh does not call it and it does not call scripts/check.sh.
#
#   check-extra.sh deny            cargo deny --locked check licenses / advisories / bans sources
#   check-extra.sh msrv            cargo +1.88.0 build --workspace --all-targets --locked
#                                  (target dir: ${CARGO_TARGET_DIR:-target}/msrv)
#   check-extra.sh release         release build of the three binaries; git status must not change
#   check-extra.sh workflow-lint   actionlint on the workflows; shellcheck on the shell scripts
#
# It fails and never skips: a missing tool or too little disk space exits 1. It deletes nothing and
# sets nothing for later steps; cleaning target directories is the runner's job (tasks 1.1).
set -euo pipefail

# Pinned lint versions. The Mac (Homebrew) and the hosted job (release tarballs) must lint with the
# same versions. Bump here and in the two tarball pins (and the cargo-deny install line) of
# .github/workflows/ci.yml together.
actionlint_version=1.7.12
shellcheck_version=0.12.0
# cargo-deny: the same version as the `cargo install --locked cargo-deny@...` line of the `deny` job.
deny_version=0.22.3

# Disk gates in GiB of free space on the file system of the build output before a build: expected peak plus 3 GiB margin
# (tasks 1.1; $HOME for release, the target directory for msrv). The lean value applies when CARGO_PROFILE_DEV_DEBUG=0 is set; otherwise the
# default-debuginfo value applies, so declining lean builds cannot start an oversized build.
# The upper-case variable of the same name overrides the value (GATE_MSRV_GB, GATE_RELEASE_GB).
gate_msrv_gb=9
gate_release_gb=8
if [ "${CARGO_PROFILE_DEV_DEBUG:-}" != 0 ]; then
  gate_msrv_gb=15
fi
gate_msrv_gb=${GATE_MSRV_GB:-$gate_msrv_gb}
gate_release_gb=${GATE_RELEASE_GB:-$gate_release_gb}

usage() {
  echo "usage: check-extra.sh deny|msrv|release|workflow-lint" >&2
  exit 2
}

[ "$#" -eq 1 ] || usage
subcommand=$1
case "$subcommand" in
  deny | msrv | release | workflow-lint) ;;
  *) usage ;;
esac

cd "$(dirname "${BASH_SOURCE[0]}")/.."

step() { echo "==> $*"; }

run() {
  step "$@"
  "$@" || exit 1
}

fail() {
  echo "check-extra: $*" >&2
  exit 1
}

need() {  # need <tool> <install command>
  command -v "$1" >/dev/null 2>&1 || fail "$1 not found; install: $2"
}

disk_gate() {  # disk_gate <needed GiB> [path: default $HOME; the nearest existing ancestor is measured]
  local needed=$1 path=${2:-$HOME} free_kb free_gb
  case "$needed" in
    '' | *[!0-9]*) fail "disk gate '$needed' is not a whole number of GiB" ;;
  esac
  while [ ! -e "$path" ] && [ "$path" != / ] && [ "$path" != . ]; do
    path=$(dirname "$path")
  done
  step "df -h $path"
  df -h "$path"
  free_kb=$(df -Pk "$path" | awk 'NR == 2 { print $4 }')
  case "$free_kb" in '' | *[!0-9]*) fail "cannot read the free space of $path" ;; esac
  free_gb=$((free_kb / 1024 / 1024))
  if [ "$free_gb" -lt "$needed" ]; then
    echo "check-extra: only $free_gb GiB free on $path, this step needs $needed GiB; free space first (docs/specs/WB-004-tasks.md 1.1)" >&2
    exit 1
  fi
}

case "$subcommand" in
  deny)
    if [ "$(uname -s)" = Darwin ]; then
      deny_install="brew install cargo-deny"
    else
      deny_install="cargo install --locked cargo-deny@0.22.3"
    fi
    need cargo "install Rust with rustup (https://rustup.rs)"
    need cargo-deny "$deny_install"
    deny_found=$(cargo deny --version | awk '{ print $2 }')
    [ "$deny_found" = "$deny_version" ] \
      || fail "cargo-deny $deny_found found, $deny_version required"
    run cargo deny --locked check licenses
    run cargo deny --locked check advisories
    run cargo deny --locked check bans sources
    ;;

  msrv)
    need rustup "install Rust with rustup (https://rustup.rs)"
    toolchains=$(rustup toolchain list)
    grep -q '^1\.88\.0-' <<<"$toolchains" \
      || fail "toolchain 1.88.0 not found; install: rustup toolchain install 1.88.0 --profile minimal"
    msrv_target="${CARGO_TARGET_DIR:-target}/msrv"
    disk_gate "$gate_msrv_gb" "$msrv_target"
    run cargo +1.88.0 build --workspace --all-targets --locked --target-dir "$msrv_target"
    ;;

  release)
    need git "install git"
    need cargo "install Rust with rustup (https://rustup.rs)"
    git rev-parse --is-inside-work-tree >/dev/null 2>&1 || fail "not inside a git work tree"
    disk_gate "$gate_release_gb"
    # "Clean checkout" (4A-09, 4A-10) means this precondition: the working tree may hold
    # uncommitted files, and the build must not change it (Cargo.lock stays as committed).
    status_before=$(git status --porcelain)
    run cargo build --release --locked -p wb-server -p wb-daemon -p wb-worker
    status_after=$(git status --porcelain)
    if [ "$status_before" != "$status_after" ]; then
      echo "check-extra: the release build changed git status:" >&2
      diff <(printf '%s\n' "$status_before") <(printf '%s\n' "$status_after") >&2 || true
      exit 1
    fi
    echo "check-extra: git status unchanged by the release build"
    # No test-only text in a release binary (CI-11 on the shipped files; WB-010 part C). The texts are the list of
    # scripts/switch-texts.sh, the same as the search of scripts/check.sh. The control is a real release build with the
    # feature (the feature refuses a build without debug assertions, so they are switched on for it) in a target folder of
    # its own: each text of the control list must be found there, or the search proves nothing.
    # shellcheck source=scripts/switch-texts.sh
    . scripts/switch-texts.sh
    release_dir="${CARGO_TARGET_DIR:-target}/release"
    control_target="${CARGO_TARGET_DIR:-target}/wb-release-control"
    disk_gate "$gate_release_gb" "$control_target"
    run cargo build --release --locked -p wb-server -p wb-daemon -p wb-worker --features failpoints \
      --config profile.release.debug-assertions=true --target-dir "$control_target"
    step "no test-only text in the release binaries"
    for name in wb-server wb-daemon wb-worker; do
      [ -f "$release_dir/$name" ] || fail "$release_dir/$name is missing after the release build"
      [ -f "$control_target/release/$name" ] || fail "$control_target/release/$name is missing after the control build"
      while IFS= read -r text; do
        grep -a -q -F -e "$text" "$control_target/release/$name" \
          || fail "control failed: the release build of $name with failpoints does not hold '$text'; search for another text in scripts/switch-texts.sh"
      done < <(switch_controls "$name")
      n=0
      while IFS= read -r text; do
        n=$((n + 1))
        if grep -a -q -F -e "$text" "$release_dir/$name"; then
          fail "the release build of $name holds the test-only text '$text'"
        fi
      done < <(switch_texts "$name")
      echo "check-extra: $name holds none of $n test-only texts (control: the build with failpoints holds them)"
    done
    ;;

  workflow-lint)
    need actionlint "brew install actionlint (macOS); on Linux the ci.yml job unpacks the pinned release tarball"
    need shellcheck "brew install shellcheck (macOS); on Linux the ci.yml job unpacks the pinned release tarball"
    actionlint_found=$(actionlint -version | sed -n 1p)
    shellcheck_found=$(shellcheck --version | sed -n 's/^version: //p')
    [ "$actionlint_found" = "$actionlint_version" ] \
      || fail "actionlint $actionlint_found found, $actionlint_version required"
    [ "$shellcheck_found" = "$shellcheck_version" ] \
      || fail "shellcheck $shellcheck_found found, $shellcheck_version required"
    shopt -s nullglob
    workflows=(.github/workflows/*.yml .github/workflows/*.yaml)
    [ "${#workflows[@]}" -gt 0 ] || fail "no workflow found under .github/workflows/"
    scripts=(scripts/*.sh deploy/*.sh deploy/postgres-init/*.sh deploy/worker-image/*.sh)
    run actionlint "${workflows[@]}"
    run shellcheck "${scripts[@]}"
    ;;
esac
