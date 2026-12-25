#!/usr/bin/env bash
# Builds the image of the worker on this node and prints the line for daemon.toml on stdout; all else
# goes to stderr. It compiles nothing and pushes nothing. See README.md.
#
#   build.sh <podman|docker> <wb-worker>                        the product image
#   build.sh <podman|docker> <wb-worker> fake <wb-fake-agent>   test image with the fake agent
#   build.sh <podman|docker> <wb-worker> probe                  test image with the probe agent
#
# The search for the test switches is for the product image only: a test image may hold a test build.
set -euo pipefail

die() { echo "build.sh: $*" >&2; exit 1; }
usage="usage: build.sh <podman|docker> <wb-worker> [fake <wb-fake-agent> | probe]"

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
repo=$(cd "$here/../.." && pwd)

[ "$#" -ge 2 ] || die "$usage"
engine=$1 worker=$2
case $engine in podman | docker) ;; *) die "$usage" ;; esac
case "${3:-}:$#" in
  :2) target=product name=wb-worker agent= ;;
  fake:4) target=test-fake name=wb-worker-test-fake agent=$4 ;;
  probe:3) target=test-probe name=wb-worker-test-probe agent=$repo/crates/wb-acceptance/tests/support/probe_agent.py ;;
  *) die "$usage" ;;
esac
command -v "$engine" >/dev/null 2>&1 || die "$engine not found"

case $(uname -m) in
  x86_64) machine=3e00 ;;
  aarch64) machine=b700 ;;
  *) die "unsupported architecture $(uname -m)" ;;
esac

# elf <file>: a 64-bit little-endian Linux program of this machine's architecture, by its header.
elf() {
  local header
  header=$(od -An -tx1 -N20 "$1" | tr -d ' \n')
  # shellcheck disable=SC2254 # $machine is four hex digits
  case $header in
    7f454c460201010[03]????????????????0[23]00$machine) ;;
    *) die "not a Linux ELF program for $(uname -m): ${1##*/}" ;;
  esac
}

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/context"

# Every check reads the copy in the build context: those are the bytes that enter the image.
[ -f "$worker" ] || die "no such file: $worker"
install -m 0755 "$worker" "$tmp/context/wb-worker"
elf "$tmp/context/wb-worker"
if [ -n "$agent" ]; then
  [ -f "$agent" ] || die "no such file: $agent"
  install -m 0755 "$agent" "$tmp/context/agent"
  if [ "$target" = test-fake ]; then elf "$tmp/context/agent"; fi
fi

if [ "$target" = product ]; then
  # shellcheck source=scripts/switch-texts.sh
  . "$repo/scripts/switch-texts.sh"
  texts=$(switch_texts wb-worker)
  [ -n "$texts" ] || die "no switch texts to search for"
  found=0
  LC_ALL=C grep -a -q -F -e "$texts" "$tmp/context/wb-worker" || found=$?
  case $found in
    1) ;;
    0) die "wb-worker holds a text of a test switch (a failpoints build); build it without features" ;;
    *) die "cannot search wb-worker" ;;
  esac
fi

# podman would add a label of its own, which the daemon refuses on the container.
label=
if [ "$engine" = podman ]; then label=--identity-label=false; fi

"$engine" build ${label:+"$label"} --target "$target" --iidfile "$tmp/iid" \
  -f "$here/Containerfile" "$tmp/context" >&2

id=$(cat "$tmp/iid")
id=${id#sha256:}
[[ $id =~ ^[0-9a-f]{64}$ ]] || die "$engine gave no image id of the expected form: '$id'"
# A name, so that a prune of untagged images does not remove it. daemon.toml takes the id, never this.
"$engine" tag "$id" "$name:${id:0:12}" >&2

echo "build.sh: built $name:${id:0:12}; the line below belongs under [adapters.claude-code]" >&2
printf 'image = "sha256:%s"\n' "$id"
