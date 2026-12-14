#!/bin/sh
# SP-01 runner wrapper. macOS only. No sudo, no network beyond loopback, no real credentials.
# Usage: ./run.sh [scratch-root]   (default: a fresh dir under /private/tmp; results in <root>/logs)
set -eu
[ "$(uname -s)" = Darwin ] || { echo "macOS only" >&2; exit 2; }
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=${1:-${WB_SP01_ROOT:-$(mktemp -d /private/tmp/wb-sp01.XXXXXX)}}
node "$HERE/run.mjs" --root "$ROOT"
echo "results: $ROOT/logs/results.json  denials: $ROOT/logs/sandbox-denials.txt"
