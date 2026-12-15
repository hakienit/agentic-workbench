#!/usr/bin/env bash
# The single check command (WB-001 contract 2.13). Run from anywhere; takes no options.
# Needs the throwaway Postgres cluster: scripts/pg-test-cluster.sh start
set -euo pipefail

[ "$#" -eq 0 ] || { echo "check.sh: takes no options" >&2; exit 2; }
cd "$(dirname "${BASH_SOURCE[0]}")/.."

# This command never blesses the proto baseline (a stale export would make A-12 pass trivially).
unset WB_BLESS_PROTO_BASELINE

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
# The acceptance harness runs this binary. Own target dir: the failpoints build never shares the
# default one (3C-04), so the default build never gets the feature (CI-11).
acceptance_target="$PWD/target/wb-acceptance"
step "cargo clippy -p wb-server --features failpoints -- -D warnings"
cargo clippy -p wb-server --features failpoints --target-dir "$acceptance_target" -- -D warnings
step "cargo build -p wb-server --features failpoints"
cargo build -q -p wb-server --features failpoints --target-dir "$acceptance_target"
export WB_SERVER_BIN="$acceptance_target/debug/wb-server"
step "cargo test --workspace"
cargo test --workspace
step "wb-server openapi matches crates/wb-server/openapi.json"
cargo run -q -p wb-server -- openapi | diff -u crates/wb-server/openapi.json -
echo "check.sh: all checks passed"
