#!/usr/bin/env bash
# Part B checks of WB-004 (docs/specs/WB-004-tasks.md 2.15 and 2.17; criteria 4B-01 to 4B-26 of
# docs/specs/WB-004.md). They need a container engine; on the PM's Mac that is the Colima VM.
#
#   scripts/stack-check.sh preflight   engine and disk report and gate (no criterion)
#   scripts/stack-check.sh image       4B-01, 4B-03 (per binary), 4B-04, 7B-07 to 7B-09 (WB-007 part B)
#   scripts/stack-check.sh stack       4B-02, 4B-05 to 4B-19, 4B-21 to 4B-26, 7B-10 to 7B-16 (WB-007 part B), 8A-28, 8A-37 (WB-008), 9C-12 container (WB-009)
#   scripts/stack-check.sh linux       4B-20
#
# One line per criterion (per case where it has cases): "PASS 4B-nn" or "FAIL 4B-nn: <reason>", then
# "stack-check: <passed>/<total> passed". Exit 0 if all pass, 1 otherwise, 2 for usage. It fails and never
# skips: a missing tool or an unreachable engine is a failure that names it.
#
# Safety on the engine (tasks 2.17), which this script never leaves unchecked:
#   - it never starts, stops, configures or deletes Colima, and never runs a prune command;
#   - every container, compose project and image it creates is named wb-check-<pid> (project),
#     wb-check-<pid>-* or wb-check-linux-<pid> (containers) or wb-server:check-<pid> (image); it removes them
#     by exact name or by the compose project, and nothing else;
#   - the only host ports it publishes are two, 127.0.0.1:<18080..18999> for HTTP and another for the node channel
#     (never 5432);
#   - where the colima command exists, the docker context must be colima.
# Seeds (the secrets, the admin password, the session cookie) live in files under the scratch directory and
# are given to grep with -f and to curl with --data @file; they never appear in an argument or a message.
set -euo pipefail

# Disk gates in GiB (tasks 1.1): expected peak plus 3 GiB (lean linux gate 8 GiB: PM-approved 2026-12-16 from the measured 3.9 GB peak), checked on the Mac ($HOME) and inside the VM.
# The lean value applies when CARGO_PROFILE_DEV_DEBUG=0 is set, otherwise the default-debuginfo value
# applies. The upper-case variable of the same name overrides (GATE_IMAGE_GB, GATE_LINUX_GB). `preflight`
# uses WB_DISK_GATE_GB and WB_VM_DISK_GATE_GB (default 10; Q-02 gives 8 before `linux`).
gate_image_gb=10
gate_linux_gb=8
if [ "${CARGO_PROFILE_DEV_DEBUG:-}" != 0 ]; then
  gate_linux_gb=23
fi
gate_image_gb=${GATE_IMAGE_GB:-$gate_image_gb}
gate_linux_gb=${GATE_LINUX_GB:-$gate_linux_gb}
preflight_host_gb=${WB_DISK_GATE_GB:-10}
preflight_vm_gb=${WB_VM_DISK_GATE_GB:-10}

# The pinned build image of the Dockerfile and of the `linux` job of ci.yml (one digest, risk R-13).
rust_image="rust:1.99.0-slim-trixie@sha256:2752b332db73fdbb7dc576f06c82ed1f312005784ef913d7e04a28f5f55dc581"
# The Linux check command of tasks 2.13: the same string as the `linux` job of ci.yml.
# shellcheck disable=SC2016  # single quotes are intended: the text runs inside the container
linux_check_cmd='runuser -u wb -- env HOME=/home/wb WB_PG_BIN=/usr/lib/postgresql/17/bin bash -c '\''scripts/pg-test-cluster.sh start && eval "$(scripts/pg-test-cluster.sh env)" && scripts/check.sh'\'''
admin_email="admin@example.test"
admin_name="WB Check"
secret_names="wb_pg_superuser_password wb_owner_password wb_app_password wb_master_key wb_database_url"

# ---------------------------------------------------------------- output

n_pass=0
n_total=0
reason=""

oneline() { printf '%s' "$1" | tr '\n\r' '  ' | cut -c1-500; }
ok() { n_pass=$((n_pass + 1)); n_total=$((n_total + 1)); echo "PASS $1${2:+ $2}"; }
bad() { n_total=$((n_total + 1)); echo "FAIL $1${3:+ $3}: $(oneline "$2")"; }
bad_all() {  # bad_all <reason> <id|id:case>...
  local r=$1 a
  shift
  for a in "$@"; do
    case "$a" in
      *:*) bad "${a%%:*}" "$r" "${a#*:}" ;;
      *) bad "$a" "$r" ;;
    esac
  done
}
show_tail() { echo "    --- last lines of $(basename "$1"):"; tail -n 15 "$1" | sed 's/^/    | /'; }
note() { echo "==> $*" >&2; }
die() { echo "stack-check: $*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

# ---------------------------------------------------------------- pure checkers (testable by sourcing this file)

# cookie_ok <header file>: the wb_session cookie of a plain-http loopback stack has HttpOnly, SameSite=Lax, Path=/,
# no Domain and no Secure (WB-003 amendment D-3). Every caller runs with an http WB_PUBLIC_URL; an https login needs Secure.
cookie_ok() {
  local line tok attrs
  line=$(tr -d '\r' <"$1" 2>/dev/null | awk 'tolower($0) ~ /^set-cookie:[ \t]*wb_session=/ && !done { print; done = 1 }')
  [ -n "$line" ] || { reason="no Set-Cookie: wb_session=... header"; return 1; }
  # the attributes after the first ';', lower-cased, one per line
  attrs=$(printf '%s' "${line#*:}" | tr ';' '\n' | sed 's/^[[:space:]]*//; s/[[:space:]]*$//' | tail -n +2 | tr '[:upper:]' '[:lower:]')
  for tok in httponly samesite=lax path=/; do
    grep -qxF "$tok" <<<"$attrs" || { reason="the cookie lacks the attribute $tok"; return 1; }
  done
  if grep -q '^domain=' <<<"$attrs"; then
    reason="the cookie has a Domain attribute"
    return 1
  fi
  if grep -Eq '^secure[[:space:]]*(=|$)' <<<"$attrs"; then
    reason="the cookie has Secure although WB_PUBLIC_URL is plain http"
    return 1
  fi
}
cookie_value() {  # cookie_value <header file>: prints the wb_session value
  tr -d '\r' <"$1" | awk 'tolower($0) ~ /^set-cookie:[ \t]*wb_session=/ && !done { v = $0; sub(/^[^=]*=/, "", v); sub(/;.*/, "", v); print v; done = 1 }'
}

# ---- pure helpers of 7B-10 to 7B-16 (WB-007 part B). They read files only, so they are testable by sourcing this file.

# The CSP of the web UI, copied from docs/p0/08-security-sandbox.md section 11 (line 494, the `Content-Security-Policy:` line) and
# equal to the constant CSP of crates/wb-server/src/api/web.rs.
web_csp="default-src 'self'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'"
web_erofs_re='EROFS|Read-only file system'  # the search expression of 7A-24, used by 7B-16

web_hdr() {  # web_hdr <header file> <name>: the values of that header, one per line (name case-insensitive, CR and edge blanks cut)
  tr -d '\r' <"$1" | awk -v n="$2" '
    BEGIN { n = tolower(n) }
    { i = index($0, ":") }
    i > 0 && tolower(substr($0, 1, i - 1)) == n { v = substr($0, i + 1); sub(/^[ \t]+/, "", v); sub(/[ \t]+$/, "", v); print v }'
}
hdr_is() {  # hdr_is <header file> <name> <value>: the header is there exactly once, with exactly that value; sets reason
  local got n
  got=$(web_hdr "$1" "$2")
  n=$(grep -c . <<<"$got" || true)
  [ "$n" -eq 1 ] || { reason="header $2 appears $n time(s), expected once"; return 1; }
  [ "$got" = "$3" ] || { reason="header $2 is '$got', expected '$3'"; return 1; }
}
web_index_headers_ok() {  # web_index_headers_ok <header file>: the five headers of the page (7B-10)
  hdr_is "$1" Content-Type 'text/html; charset=utf-8' \
    && hdr_is "$1" Content-Security-Policy "$web_csp" \
    && hdr_is "$1" X-Content-Type-Options nosniff \
    && hdr_is "$1" Referrer-Policy no-referrer \
    && hdr_is "$1" Cache-Control no-cache
}
asset_urls() {  # asset_urls <index.html>: the /assets/<name> URLs of src and href attributes, one per line, unique
  { grep -Eo '(src|href)="/assets/[A-Za-z0-9._-]+"' "$1" | sed 's/^[a-z]*="//; s/"$//' | sort -u; } || true
}
# is_hashed_name <file name>: the rule of ADR-0024 (is_hashed in crates/wb-server/src/api/web.rs): the stem, up to the first dot,
# ends in "-" and 8 characters of [A-Za-z0-9_-] with at least one character before the "-"; the extension is [A-Za-z0-9.]+
is_hashed_name() { grep -Eq '^[^.]+-[A-Za-z0-9_-]{8}\.[A-Za-z0-9.]+$' <<<"$1"; }
manifest_hash() {  # manifest_hash <manifest> <./path>: the SHA-256 the manifest lists for that path (exactly one entry), else nothing
  awk -v f="$2" '$2 == f { h = $1; n++ } END { if (n == 1) print h }' "$1"
}
json_not_found() {  # json_not_found <status> <header file> <body file>: a 404 JSON error with code not_found, never cached; sets reason
  [ "$1" = 404 ] || { reason="answered $1, expected 404"; return 1; }
  hdr_is "$2" Content-Type application/json || return 1
  jq -e '.error.code == "not_found"' "$3" >/dev/null 2>&1 || { reason="the body is not a JSON error with error.code not_found"; return 1; }
  hdr_is "$2" Cache-Control no-store
}

# summary_ok <output file of scripts/check.sh>: 3A 36/36, 3B 27/27, 3C 8/8, 5A 11/11 (no fewer) and every CI group with a
# passing test; check.sh pads the group name (%-6s), so the match allows any run of spaces
summary_ok() {
  local f=$1 g min res
  [ -s "$f" ] || { reason="no output of scripts/check.sh"; return 1; }
  grep -q '^check.sh: all checks passed' "$f" || { reason="scripts/check.sh did not print 'all checks passed'"; return 1; }
  for g in 3A:36 3B:27 3C:8 5A:11 CI-01:1 CI-02:1 CI-03:1 CI-05:1 CI-06:1 CI-07:1 CI-08:1 CI-10:1 CI-11:1; do
    min=${g#*:}
    res=$(awk -v g="${g%%:*}" -v min="$min" '
      $1 == g && $3 == "criteria" && $4 == "with" && $5 == "a" && $6 == "passing" && $7 == "test," {
        split($2, h, "/"); found = 1
        if (h[1] == h[2] && h[2] + 0 >= min + 0 && $8 + 0 >= 1) ok = 1; else bad = $2 " with " $8 " passing tests"
      }
      END { if (!found) print "missing"; else if (ok) print "ok"; else print "short " bad }' "$f")
    [ "$res" = ok ] || { reason="summary group ${g%%:*} (needs ${g#*:}/${g#*:} or more, each with a passing test): $res"; return 1; }
  done
}

# latest_migration <migrations dir>: prints the highest version of the NNNN_name.sql files. The files must be numbered
# 1..N with no gap and no duplicate, so a missing or misnamed file fails here and never lowers what 4B-21 expects.
# Returns 1 with the reason in $reason otherwise.
latest_migration() {
  local d=$1 f b n=0 max=0 v
  for f in "$d"/*.sql; do
    [ -f "$f" ] || continue
    b=${f##*/}
    [[ $b =~ ^[0-9]{4}_[A-Za-z0-9_]+\.sql$ ]] || { reason="migration file $b is not named NNNN_name.sql"; return 1; }
    v=$((10#${b%%_*}))
    n=$((n + 1))
    [ "$v" -le "$max" ] || max=$v
  done
  [ "$n" -ge 1 ] || { reason="no migration file in $d"; return 1; }
  [ "$max" -eq "$n" ] || { reason="migration files in $d are not numbered 1 to $n without a gap or a duplicate (highest $max, $n files)"; return 1; }
  echo "$max"
}

# scan_save <dir of an unpacked docker save> <file of canary values, one per line> <work dir>
# Sets scan_layers (layers scanned), scan_hits (what was found; empty is clean), scan_control (1 when a string
# known to be in the image was found by the same scan, so a clean result is not vacuous). Layers come from
# manifest.json. Returns 1 on a structural problem (reason set).
scan_layers=0
scan_hits=""
scan_control=0
scan_save() {
  local sd=$1 canaries=$2 wd=$3 layer i=0 hit pat
  scan_layers=0
  scan_hits=""
  scan_control=0
  [ -f "$sd/manifest.json" ] || { reason="docker save holds no manifest.json"; return 1; }
  jq -r '.[].Layers[]' "$sd/manifest.json" >"$wd/layers.txt" 2>/dev/null || { reason="cannot read the layer list of manifest.json"; return 1; }
  [ -s "$wd/layers.txt" ] || { reason="manifest.json lists no layer"; return 1; }
  while IFS= read -r layer; do
    [ -f "$sd/$layer" ] || { reason="layer $layer of manifest.json is missing from docker save"; return 1; }
    i=$((i + 1))
    tar -tf "$sd/$layer" >"$wd/names.$i" 2>/dev/null || { reason="layer $layer is not a readable tar archive"; return 1; }
    for pat in '(^|/)secrets(/|$)' '(^|/)\.env($|\.)' '(^|/)\.git(/|$)'; do
      hit=$(grep -m 1 -E "$pat" "$wd/names.$i" || true)
      [ -z "$hit" ] || scan_hits="${scan_hits:+$scan_hits; }path in layer $i: $hit"
    done
    mkdir "$wd/l$i"
    tar -xf "$sd/$layer" -C "$wd/l$i" >/dev/null 2>&1 || true  # device nodes cannot be made by a normal user
    chmod -R u+rwX "$wd/l$i" 2>/dev/null || true
    hit=$(grep -rlF -f "$canaries" "$wd/l$i" 2>/dev/null || true)
    [ -z "$hit" ] || scan_hits="${scan_hits:+$scan_hits; }canary value in layer $i"
    hit=$(grep -rlF 'wb-entrypoint:' "$wd/l$i" 2>/dev/null || true)
    [ -z "$hit" ] || scan_control=1
  done <"$wd/layers.txt"
  scan_layers=$i
}

# ---------------------------------------------------------------- state of one run (set by main)

pid=""
project=""
image=""
linux_ctr=""
scratch=""
home_base=""
port=""
node_port=""
compose_kind=""
project_started=0
image_made=0
linux_started=0
work=""
rc=0

run_cap() {  # run_cap <outfile> <cmd...>: output to the file, exit status in $rc (never aborts)
  local out=$1
  shift
  rc=0
  "$@" >"$out" 2>&1 || rc=$?
}
wfile() { mktemp "$work/out.XXXXXX"; }

cleanup() {
  local code=$? c
  set +e
  if [ "$project_started" = 1 ] && [ -n "$scratch" ] && [ -f "$scratch/compose.yaml" ]; then
    note "removing compose project $project (down -v)"
    compose_p down -v --remove-orphans >/dev/null 2>&1
  fi
  if [ "$linux_started" = 1 ]; then docker rm -f "$linux_ctr" >/dev/null 2>&1; fi
  for c in "wb-check-$pid-version" "wb-check-$pid-no-cargo" "wb-check-$pid-no-rustc" "wb-check-$pid-setuid" \
    "wb-check-$pid-web-sum" "wb-check-$pid-no-node" "wb-check-$pid-web-perm" "wb-check-$pid-web-write"; do
    [ "$image_made" = 1 ] && docker rm -f "$c" >/dev/null 2>&1
  done
  if [ "$image_made" = 1 ]; then docker rmi "$image" >/dev/null 2>&1; fi
  for c in "$scratch" "$work"; do
    case "$c" in
      "$home_base"/.wb-check/[0-9]*)
        chmod -R u+rwX "$c" 2>/dev/null
        rm -rf "$c"
        ;;
    esac
  done
  exit "$code"
}

# ---------------------------------------------------------------- engine, disk gates

engine_context() { docker context show 2>/dev/null || echo unknown; }

engine_check() {  # exits 1 when the engine is not the reachable Colima VM (or, without colima, a reachable engine)
  have docker || die "docker not found"
  local ctx
  ctx=$(engine_context)
  if have colima && [ "$ctx" != colima ]; then
    die "docker context is '$ctx', not 'colima'; this script touches only the Colima engine (docs/specs/WB-004-tasks.md 2.17)"
  fi
  docker version --format '{{.Server.Version}}' >/dev/null 2>&1 \
    || die "container engine unreachable (docker context '$ctx'); start it first (Colima: 'colima start', run by the operator; this script never starts or stops it)"
}

compose_detect() {
  if docker compose version >/dev/null 2>&1; then
    compose_kind=plugin
  elif have docker-compose; then
    compose_kind=standalone
  else
    die "neither 'docker compose' nor 'docker-compose' found"
  fi
}

compose_p() {  # compose of the check project, with a clean environment (no shell value may override .env)
  if [ "$compose_kind" = plugin ]; then
    env -u WB_PUBLIC_URL -u WB_HOST_PORT -u WB_NODE_GATEWAY_URL -u WB_HOST_NODE_PORT -u WB_NODE_CONNECTIONS_PER_ADDRESS -u WB_IMAGE_TAG -u COMPOSE_FILE -u COMPOSE_PROJECT_NAME -u COMPOSE_PROFILES -u COMPOSE_ENV_FILES \
      docker compose -p "$project" --project-directory "$scratch" -f "$scratch/compose.yaml" "$@"
  else
    env -u WB_PUBLIC_URL -u WB_HOST_PORT -u WB_NODE_GATEWAY_URL -u WB_HOST_NODE_PORT -u WB_NODE_CONNECTIONS_PER_ADDRESS -u WB_IMAGE_TAG -u COMPOSE_FILE -u COMPOSE_PROJECT_NAME -u COMPOSE_PROFILES -u COMPOSE_ENV_FILES \
      docker-compose -p "$project" --project-directory "$scratch" -f "$scratch/compose.yaml" "$@"
  fi
}

free_gib() {  # free_gib <path>: whole GiB free on the file system of the path, empty when unreadable
  local kb
  kb=$(df -Pk "$1" 2>/dev/null | awk 'END { print $4 }')
  case "$kb" in '' | *[!0-9]*) return 0 ;; esac
  echo $((kb / 1024 / 1024))
}
vm_free_gib() {  # inside the Colima VM, else the file system of the Docker root (a hosted runner)
  local kb root_dir g=""
  if have colima && [ "$(engine_context)" = colima ]; then
    kb=$(colima ssh -- df -Pk /var/lib/docker 2>/dev/null | awk 'END { print $4 }')
    case "$kb" in '' | *[!0-9]*) return 0 ;; esac
    echo $((kb / 1024 / 1024))
    return 0
  fi
  root_dir=$(docker info --format '{{.DockerRootDir}}' 2>/dev/null || true)
  if [ -n "$root_dir" ]; then g=$(free_gib "$root_dir"); fi
  if [ -z "$g" ]; then g=$(free_gib /); fi
  echo "$g"
}

gate_disk() {  # gate_disk <host GiB> <vm GiB>
  local host_need=$1 vm_need=$2 free vm_free
  note "df -h $HOME"
  df -h "$HOME" >&2
  free=$(free_gib "$HOME")
  [ -n "$free" ] || die "cannot read the free space of $HOME"
  if [ "$free" -lt "$host_need" ]; then
    die "only $free GiB free on $HOME, this step needs $host_need GiB; free space first (docs/specs/WB-004-tasks.md 1.1)"
  fi
  vm_free=$(vm_free_gib)
  [ -n "$vm_free" ] || die "cannot read the free space inside the container engine"
  if [ "$vm_free" -lt "$vm_need" ]; then
    die "only $vm_free GiB free inside the container engine, this step needs $vm_need GiB; free space first (docs/specs/WB-004-tasks.md 1.1)"
  fi
}

# ---------------------------------------------------------------- scratch copy of the tree

scratch_make() {  # sets scratch under $HOME/.wb-check/<pid> (the Colima VM mounts $HOME, not /var/folders)
  local f n=0 root
  root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
  git -C "$root" rev-parse --is-inside-work-tree >/dev/null 2>&1 || die "$root is not a git work tree (the scratch copy is made with git ls-files)"
  # set the variable only after mkdir succeeded: mkdir fails on an existing name, and the EXIT trap removes only
  # what $scratch names, so a directory that this run did not create is never removed (SEC L-5)
  local s="$home_base/.wb-check/$pid"
  mkdir "$s" || die "$s exists or cannot be created; remove it by hand if it is stale"
  scratch=$s
  while IFS= read -r -d '' f; do
    case "$f" in
      .env.example) ;;
      .env | .env.* | secrets | secrets/* | target | target/* | node_modules | */node_modules/*) continue ;;
    esac
    [ -f "$root/$f" ] || [ -L "$root/$f" ] || continue
    mkdir -p "$scratch/$(dirname "$f")"
    cp -pP "$root/$f" "$scratch/$f"
    n=$((n + 1))
  done < <(git -C "$root" ls-files -z --cached --others --exclude-standard)
  [ "$n" -gt 0 ] && [ -f "$scratch/Dockerfile" ] || die "the scratch copy has no Dockerfile (is the tree complete?)"
}

set_env() {  # set_env <KEY> <VALUE>: set one variable of the scratch .env
  local f="$scratch/.env"
  { grep -v "^$1=" "$f" 2>/dev/null || true; printf '%s=%s\n' "$1" "$2"; } >"$f.new"
  mv "$f.new" "$f"
}

hexval() { od -An -N"$1" -tx1 /dev/urandom | tr -d ' \n'; }

free_port() {  # free_port [skip]: first free host port in 18080..18999 other than skip (a port is free if connecting to it fails)
  local p=18080
  while [ "$p" -le 18999 ]; do
    if [ "$p" != "${1:-}" ] && ! bash -c 'exec 3<>/dev/tcp/127.0.0.1/$1' _ "$p" 2>/dev/null; then
      echo "$p"
      return 0
    fi
    p=$((p + 1))
  done
  return 1
}

# ---------------------------------------------------------------- preflight

cmd_preflight() {
  local ctx
  have docker || die "docker not found"
  ctx=$(engine_context)
  echo "==> docker context show"
  echo "$ctx"
  if have colima; then
    echo "==> colima status"
    colima status 2>&1 || true
  fi
  echo "==> docker version --format '{{.Server.Version}}'"
  engine_check
  docker version --format '{{.Server.Version}}'
  echo "==> docker system df"
  docker system df
  echo "==> df -h $HOME"
  df -h "$HOME"
  if [ -d "$HOME/.colima" ]; then
    echo "==> du -sh $HOME/.colima"
    du -sh "$HOME/.colima" 2>/dev/null || true
  fi
  if have colima && [ "$ctx" = colima ]; then
    echo "==> colima ssh -- df -h /var/lib/docker"
    colima ssh -- df -h /var/lib/docker 2>&1 || true
  fi
  gate_disk "$preflight_host_gb" "$preflight_vm_gb"
  echo "stack-check: preflight passed (host gate $preflight_host_gb GiB, engine gate $preflight_vm_gb GiB)"
}

# ---------------------------------------------------------------- image: 4B-01, 4B-03, 4B-04

make_scan_fixture() {  # make_scan_fixture <dir> <good|bad> <canary value>: an unpacked docker save of one layer
  local d=$1 kind=$2 canary=$3 t
  t=$(mktemp -d "$d.src.XXXXXX")
  mkdir -p "$t/usr/local/bin"
  printf '#!/bin/sh\necho "wb-entrypoint: demo"\n' >"$t/usr/local/bin/wb-entrypoint"
  if [ "$kind" = bad ]; then
    mkdir -p "$t/app/secrets" "$t/srv/.git"
    printf '%s\n' "$canary" >"$t/app/secrets/wb_app_password"
    printf 'X=1\n' >"$t/app/.env"
    printf 'x\n' >"$t/srv/.git/config"
  fi
  mkdir -p "$d"
  COPYFILE_DISABLE=1 tar -C "$t" -cf "$d/layer0.tar" .
  printf '[{"Config":"c.json","RepoTags":["x:y"],"Layers":["layer0.tar"]}]\n' >"$d/manifest.json"
  rm -rf "$t"
}

# the scan itself is proven first on two fixtures: a clean layer must scan clean, a bad one must be caught
scan_selftest() {  # scan_selftest <work dir>: sets reason on failure
  local wd=$1 canary="wbcanary_selftest_value" msg=""
  printf '%s\n' "$canary" >"$wd/st-canary"
  make_scan_fixture "$wd/st-good" good "$canary"
  make_scan_fixture "$wd/st-bad" bad "$canary"
  mkdir -p "$wd/st-w1" "$wd/st-w2"
  scan_save "$wd/st-good" "$wd/st-canary" "$wd/st-w1" || { reason="scan self-test: $reason"; return 1; }
  [ -z "$scan_hits" ] || msg="clean fixture reported: $scan_hits"
  [ "$scan_control" -eq 1 ] || msg="${msg:+$msg; }control string not found in clean fixture"
  scan_save "$wd/st-bad" "$wd/st-canary" "$wd/st-w2" || { reason="scan self-test: $reason"; return 1; }
  case "$scan_hits" in *secrets*) ;; *) msg="${msg:+$msg; }bad fixture: secrets/ path missed" ;; esac
  case "$scan_hits" in *.env*) ;; *) msg="${msg:+$msg; }bad fixture: .env path missed" ;; esac
  case "$scan_hits" in *.git*) ;; *) msg="${msg:+$msg; }bad fixture: .git/ path missed" ;; esac
  case "$scan_hits" in *"canary value"*) ;; *) msg="${msg:+$msg; }bad fixture: canary value missed" ;; esac
  [ -z "$msg" ] || { reason="scan self-test failed: $msg"; return 1; }
}

cmd_image() {
  local out ver canaries c n wd
  engine_check
  gate_disk "$gate_image_gb" "$gate_image_gb"
  have jq || die "jq not found"
  scratch_make
  # canaries: values in secrets/ and .env of the build context, and a .git directory; none may reach the image
  canaries="$work/canaries"
  : >"$canaries"
  mkdir -m 700 "$scratch/secrets"
  for n in $secret_names; do
    c="wbcanary$(hexval 24)"
    printf '%s' "$c" >"$scratch/secrets/$n"
    chmod 644 "$scratch/secrets/$n"
    printf '%s\n' "$c" >>"$canaries"
  done
  c="wbcanary$(hexval 24)"
  printf 'WB_CANARY_ENV=%s\n' "$c" >"$scratch/.env"
  printf '%s\n' "$c" >>"$canaries"
  # nested env file and secrets directory (SEC L-2): the ignore patterns must hold at any depth
  c="wbcanary$(hexval 24)"
  mkdir -p "$scratch/apps/web/secrets"
  printf 'WB_CANARY_NESTED_ENV=%s\n' "$c" >"$scratch/apps/web/.env.local"
  printf '%s\n' "$c" >>"$canaries"
  c="wbcanary$(hexval 24)"
  printf '%s' "$c" >"$scratch/apps/web/secrets/wb_app_password"
  printf '%s\n' "$c" >>"$canaries"
  c="wbcanary$(hexval 24)"
  mkdir "$scratch/.git"
  printf 'canary=%s\n' "$c" >"$scratch/.git/config"
  printf '%s\n' "$c" >>"$canaries"

  # 4B-01: plain docker build (no BuildKit-only syntax) of a clean copy, then --version
  image_made=1
  out=$(wfile)
  note "docker build -t $image <scratch>"
  run_cap "$out" docker build -t "$image" "$scratch"
  if [ "$rc" -ne 0 ]; then
    bad_all "docker build exited $rc" 4B-01 4B-03:cargo 4B-03:rustc 4B-04 7B-07 7B-08 7B-09
    show_tail "$out"
    finish 7
    return
  fi
  ver=$(awk '/^\[workspace\.package\]/ { s = 1; next } /^\[/ { s = 0 } s && /^version[[:space:]]*=/ { gsub(/[" ]/, "", $0); sub(/^version=/, "", $0); print; exit }' "$scratch/Cargo.toml")
  out=$(wfile)
  run_cap "$out" docker run --rm --name "wb-check-$pid-version" "$image" --version
  if [ -z "$ver" ]; then
    bad 4B-01 "cannot read the workspace version from Cargo.toml"
  elif [ "$rc" -ne 0 ]; then
    bad 4B-01 "docker run --version exited $rc"
    show_tail "$out"
  elif ! grep -qF 'wb-server' "$out" || ! grep -qF "$ver" "$out"; then
    bad 4B-01 "--version printed '$(oneline "$(cat "$out")")', expected wb-server and $ver"
  else
    ok 4B-01
  fi

  # 4B-03: wb-server is found (control) and neither cargo nor rustc is
  for c in cargo rustc; do
    out=$(wfile)
    run_cap "$out" docker run --rm --name "wb-check-$pid-no-$c" --entrypoint bash "$image" -c "command -v wb-server >/dev/null && ! command -v $c"
    if [ "$rc" -eq 0 ]; then ok 4B-03 "$c"; else bad 4B-03 "docker run exited $rc: wb-server is not found or $c is found (or the container did not run)" "$c"; show_tail "$out"; fi
  done

  # 4B-04: every layer of docker save, by manifest.json
  wd=$(mktemp -d "$work/scan.XXXXXX")
  if ! scan_selftest "$wd"; then
    bad 4B-04 "$reason"
  else
    mkdir -p "$wd/save" "$wd/work"
    out=$(wfile)
    run_cap "$out" docker save -o "$wd/save.tar" "$image"
    if [ "$rc" -ne 0 ]; then
      bad 4B-04 "docker save exited $rc"
      show_tail "$out"
    elif ! tar -xf "$wd/save.tar" -C "$wd/save" 2>/dev/null; then
      bad 4B-04 "cannot unpack docker save"
    elif ! scan_save "$wd/save" "$canaries" "$wd/work"; then
      bad 4B-04 "$reason"
    elif [ "$scan_layers" -lt 1 ]; then
      bad 4B-04 "no layer was scanned"
    elif [ "$scan_control" -ne 1 ]; then
      bad 4B-04 "the scan of $scan_layers layers did not find a string known to be in the image (wb-entrypoint), so a clean result would prove nothing"
    elif [ -n "$scan_hits" ]; then
      bad 4B-04 "$scan_hits"
    else
      ok 4B-04
    fi
  fi
  web_image_checks
  finish 7
}

# 7B-07 to 7B-09 (WB-007 part B): the web build inside the image. Each runs in its own container with the entrypoint replaced
# by bash (as 4B-03 and 4B-25 do), named wb-check-<pid>-* and removed by cleanup. 7B-08 and 7B-09 run as root so that find reads
# every directory; the controls are in the same command.
web_image_checks() {
  local out info
  # 7B-07: the files of /srv/web are the ones the manifest lists, read as the image's default user (uid 10001, as wb-server does)
  out=$(wfile)
  # shellcheck disable=SC2016  # single quotes are intended: the text runs inside the container
  run_cap "$out" docker run --rm --name "wb-check-$pid-web-sum" --entrypoint bash "$image" -c '
    set -eu
    m=/usr/local/share/wb/web-dist.sha256
    cd /srv/web
    sha256sum -c --strict "$m" >/dev/null
    [ -f index.html ] && [ ! -L index.html ] || exit 1
    awk '\''$2 == "./index.html" { f = 1 } END { exit !f }'\'' "$m"
    n=$(find /srv/web -type f | wc -l)
    lines=$(wc -l <"$m")
    [ "$n" -eq "$lines" ] && [ "$n" -ge 2 ] || { echo "regular files under /srv/web: $n, manifest lines: $lines"; exit 1; }
    echo "files=$n du_kb=$(du -sk /srv/web | cut -f1)"'
  info=$(grep -o 'files=[0-9]* du_kb=[0-9]*' "$out" | tail -n 1 || true)
  if [ "$rc" -eq 0 ] && [ -n "$info" ]; then ok 7B-07 "$info"
  else bad 7B-07 "sha256sum -c --strict of the manifest, or the file count, failed in the image (exit $rc): $(oneline "$(cat "$out")")"; fi
  # 7B-08: no Node, npm, npx, corepack, node_modules directory or file named node; controls: wb-server is found by both ways
  out=$(wfile)
  # shellcheck disable=SC2016  # single quotes are intended: the text runs inside the container
  run_cap "$out" docker run --rm --name "wb-check-$pid-no-node" --user 0:0 --entrypoint bash "$image" -c '
    command -v wb-server >/dev/null || { echo "control: command -v does not find wb-server"; exit 1; }
    [ "$(find / -xdev -type f -name wb-server)" = /usr/local/bin/wb-server ] || { echo "control: find does not reach wb-server"; exit 1; }
    found=""
    for t in node npm npx corepack; do
      p=$(command -v "$t" || true)
      [ -z "$p" ] || found="$found $t=$p"
    done
    dirs=$(find / -xdev \( -type d -name node_modules -o -type f -name node \) -print 2>&1)
    [ -z "$found" ] && [ -z "$dirs" ] || { echo "found:$found $dirs"; exit 1; }'
  if [ "$rc" -eq 0 ]; then ok 7B-08; else bad 7B-08 "a Node tool or node_modules is in the image, a control failed, or the container did not run (exit $rc): $(oneline "$(cat "$out")")"; fi
  # 7B-09: owner, modes, links of /srv/web and the manifest (as root), then the default user cannot write there
  out=$(wfile)
  # shellcheck disable=SC2016  # single quotes are intended: the text runs inside the container
  run_cap "$out" docker run --rm --name "wb-check-$pid-web-perm" --user 0:0 --entrypoint bash "$image" -c '
    m=/usr/local/share/wb/web-dist.sha256
    [ "$(find /srv/web -type f -name index.html)" = /srv/web/index.html ] || { echo "control: find does not list /srv/web/index.html"; exit 1; }
    bad=$(find /srv/web "$m" \( ! -uid 0 -o ! -gid 0 -o -perm /022 -o -type l -o -perm /6000 -o \( -type f -links +1 \) \) -print 2>&1)
    [ -z "$bad" ] || { echo "not root-owned, writable by group or other, a symlink, hard-linked or setuid/setgid: $bad"; exit 1; }'
  if [ "$rc" -ne 0 ]; then
    bad 7B-09 "the owner, mode or link check failed (exit $rc): $(oneline "$(cat "$out")")"
  else
    out=$(wfile)
    # shellcheck disable=SC2016  # single quotes are intended: the text runs inside the container
    run_cap "$out" docker run --rm --name "wb-check-$pid-web-write" --entrypoint bash "$image" -c '
      [ "$(id -u)" = 10001 ] || { echo "control: the default user is not 10001"; exit 1; }
      cat /srv/web/index.html >/dev/null || { echo "control: the default user cannot read index.html"; exit 1; }
      ! touch /srv/web/x 2>/dev/null || { echo "the default user can write in /srv/web"; exit 1; }'
    if [ "$rc" -eq 0 ]; then ok 7B-09; else bad 7B-09 "as uid 10001 the read control or the refused write failed (exit $rc): $(oneline "$(cat "$out")")"; fi
  fi
}

# ---------------------------------------------------------------- stack: 4B-02, 4B-05 to 4B-19, 4B-21 to 4B-26, 8A-28, 8A-37, 9C-12

wait_healthy() {  # wait_healthy <service> <seconds>: 0 when the container reports healthy
  local cid st t=0
  while [ "$t" -lt "$2" ]; do
    cid=$(compose_p ps -a -q "$1" 2>/dev/null || true)
    cid=${cid%%$'\n'*}
    if [ -n "$cid" ]; then
      st=$(docker inspect -f '{{.State.Health.Status}}' "$cid" 2>/dev/null || true)
      [ "$st" != healthy ] || return 0
    fi
    sleep 2
    t=$((t + 2))
  done
  return 1
}
wait_healthy_all() {  # wait_healthy_all <seconds> <service>...: one deadline for all the services together
  local deadline=$((SECONDS + $1)) svc left
  shift
  for svc in "$@"; do
    left=$((deadline - SECONDS))
    [ "$left" -ge 1 ] || left=1  # one look even when the deadline has passed
    wait_healthy "$svc" "$left" || return 1
  done
}
service_cid() {  # service_cid <service>: the container id, empty when there is none
  local cid
  cid=$(compose_p ps -a -q "$1" 2>/dev/null || true)
  echo "${cid%%$'\n'*}"
}
http_code() {  # http_code <path> [curl args...]: status of a GET (or the method given) on the check port, 000 on a transport error
  local p=$1
  shift
  curl -sS --max-time 15 -o "$work/http.body" -w '%{http_code}' "$@" "http://127.0.0.1:$port$p" 2>/dev/null || true
}
psql_pg() {  # psql_pg <user> <db> <args...>: psql inside the postgres container over the socket
  local u=$1 db=$2
  shift 2
  compose_p exec -T postgres psql -X -v ON_ERROR_STOP=1 -U "$u" -d "$db" "$@"
}
# psql_tcp <user> <db> <secret name> <args...>: psql inside the postgres container over TCP (127.0.0.1), so pg_hba.conf
# decides. The password is read from /run/secrets/<secret name> by the shell inside the container and written to a
# mode-600 PGPASSFILE that is removed on exit: the value is in no argument list, no environment variable and no output
# (only user, db and the secret NAME are arguments). -w: never prompt. SSL off, so the message is the plain one.
psql_tcp() {
  local u=$1 db=$2 sec=$3
  shift 3
  # shellcheck disable=SC2016  # single quotes are intended: the text runs inside the container
  compose_p exec -T postgres bash -c '
    set -eu
    u=$1; db=$2; sec=$3; shift 3
    f=$(mktemp)
    trap '\''rm -f "$f"'\'' EXIT
    printf "127.0.0.1:5432:%s:%s:%s\n" "$db" "$u" "$(cat "/run/secrets/$sec")" >"$f"
    chmod 600 "$f"
    PGPASSFILE=$f PGSSLMODE=disable psql -X -w -v ON_ERROR_STOP=1 -h 127.0.0.1 -p 5432 -U "$u" -d "$db" "$@"
  ' _ "$u" "$db" "$sec" "$@"
}
capture_state() {  # capture_state <label>: logs and inspect output of the project, before containers are removed
  local ids
  compose_p logs --no-color >"$cap/$1.logs" 2>&1 || true
  ids=$(compose_p ps -a -q 2>/dev/null || true)
  # shellcheck disable=SC2086  # container ids are plain hex words
  [ -z "$ids" ] || docker inspect $ids >"$cap/$1.inspect" 2>&1 || true
}
login() {  # login: POST the login of the admin; sets login_code, headers in $scratch/login.hdr
  printf '{"email":"%s","password":"%s"}' "$admin_email" "$(cat "$work/seed.admin")" >"$work/login.json"
  chmod 600 "$work/login.json"
  login_code=$(curl -sS --max-time 20 -D "$work/login.hdr" -o "$work/login.body" -w '%{http_code}' -X POST \
    -H "Origin: http://127.0.0.1:$port" -H 'Content-Type: application/json' --data "@$work/login.json" \
    "http://127.0.0.1:$port/api/v1/auth/login" 2>/dev/null || true)
}

# 7B-10 to 7B-16 (WB-007 part B): the web build that the image carries, served by wb-server on the stack of 4B-05. They run
# after 4B-15 and before the 4B-17 `down`, while WB_PUBLIC_URL is still http://127.0.0.1:<port> (4B-09 changes it later). A SHA-256 is
# computed inside the container (the Mac has shasum, not sha256sum): the body goes to `exec -T wb-server sha256sum` on stdin and
# is compared with the manifest that the image holds (`exec -T wb-server cat`). The stdin of every exec is a file or /dev/null.
cookie3_ok=0
web_get() {  # web_get <path> <body file> <header file>: GET on the check port; prints the status (000 on a transport error)
  curl -sS --max-time 15 -D "$3" -o "$2" -w '%{http_code}' "http://127.0.0.1:$port$1" 2>/dev/null || true
}
web_sha() {  # web_sha <file>: the SHA-256 of the file, computed inside wb-server; empty when that fails
  { compose_p exec -T wb-server sha256sum <"$1" 2>/dev/null | awk '{ print $1; exit }'; } || true
}
web_asset_ok() {  # web_asset_ok <url> <manifest>: 200, the body has the manifest SHA-256, a hashed name is immutable; sets reason
  local u=$1 name want got code
  name=${u#/assets/}
  code=$(web_get "$u" "$work/web.asset" "$work/web.asset.hdr")
  [ "$code" = 200 ] || { reason="GET $u answered $code, expected 200"; return 1; }
  want=$(manifest_hash "$2" "./assets/$name")
  [ -n "$want" ] || { reason="the manifest of the image has no single entry for ./assets/$name"; return 1; }
  got=$(web_sha "$work/web.asset")
  [ -n "$got" ] || { reason="the SHA-256 of $u could not be computed inside wb-server"; return 1; }
  [ "$got" = "$want" ] || { reason="the body of $u has SHA-256 $got, the manifest says $want"; return 1; }
  if is_hashed_name "$name"; then
    hdr_is "$work/web.asset.hdr" Cache-Control 'public, max-age=31536000, immutable' || { reason="$u: $reason"; return 1; }
  fi
}
stack_web_checks() {  # stack_web_checks <exit status of the 4B-14 admin create>
  local adm=$1 code want got urls u n_url=0 n_js=0 n_css=0 fail="" p out man="$work/web.manifest" erofs_n
  # the manifest of the image, once (stdin is /dev/null)
  compose_p exec -T wb-server cat /usr/local/share/wb/web-dist.sha256 </dev/null >"$man" 2>/dev/null || : >"$man"
  # 7B-10
  code=$(web_get / "$work/web.index" "$work/web.index.hdr")
  want=$(manifest_hash "$man" ./index.html)
  got=$(web_sha "$work/web.index")
  if [ "$code" != 200 ]; then bad 7B-10 "GET / answered $code, expected 200"
  elif [ -z "$want" ]; then bad 7B-10 "the manifest of the image is empty or has no single ./index.html entry"
  elif [ -z "$got" ]; then bad 7B-10 "the SHA-256 of the page could not be computed inside wb-server"
  elif [ "$got" != "$want" ]; then bad 7B-10 "the body of GET / has SHA-256 $got, the manifest says $want for ./index.html"
  elif ! web_index_headers_ok "$work/web.index.hdr"; then bad 7B-10 "$reason"
  else ok 7B-10; fi
  # 7B-11
  urls=$(asset_urls "$work/web.index")
  for u in $urls; do
    n_url=$((n_url + 1))
    case "$u" in *.js) n_js=$((n_js + 1)) ;; *.css) n_css=$((n_css + 1)) ;; esac
    web_asset_ok "$u" "$man" || { fail=$reason; break; }
  done
  if [ -n "$fail" ]; then bad 7B-11 "$fail"
  elif [ "$n_js" -lt 1 ] || [ "$n_css" -lt 1 ]; then bad 7B-11 "control failed: the page lists $n_js .js and $n_css .css URL(s) in src and href attributes of /assets/, need at least one of each ($n_url URL(s))"
  else ok 7B-11; fi
  # 7B-12
  fail=""
  for p in /api /api/v1/does-not-exist; do
    code=$(web_get "$p" "$work/web.body" "$work/web.hdr")
    json_not_found "$code" "$work/web.hdr" "$work/web.body" || { fail="GET $p: $reason"; break; }
  done
  if [ -z "$fail" ]; then ok 7B-12; else bad 7B-12 "$fail"; fi
  # 7B-13: client-side routes answer the page, byte for byte; an unknown asset is a 404 JSON error
  fail=""
  for p in /login /organizations/00000000-0000-0000-0000-000000000000; do
    code=$(web_get "$p" "$work/web.body" "$work/web.hdr")
    if [ "$code" != 200 ]; then fail="GET $p answered $code, expected 200"; break; fi
    cmp -s "$work/web.body" "$work/web.index" || { fail="GET $p is not byte-equal to GET /"; break; }
  done
  if [ -z "$fail" ]; then
    code=$(web_get /assets/does-not-exist.js "$work/web.body" "$work/web.hdr")
    json_not_found "$code" "$work/web.hdr" "$work/web.body" || fail="GET /assets/does-not-exist.js: $reason"
  fi
  if [ -z "$fail" ]; then ok 7B-13; else bad 7B-13 "$fail"; fi
  # 7B-14: the probes are not shadowed by the page
  fail=""
  for p in /healthz /readyz; do
    code=$(web_get "$p" "$work/web.body" "$work/web.hdr")
    if [ "$code" != 200 ]; then fail="GET $p answered $code, expected 200"; break; fi
    if grep -qi '^content-type:.*text/html' "$work/web.hdr"; then fail="GET $p answered text/html"; break; fi
    jq -e '.status == "ok"' "$work/web.body" >/dev/null 2>&1 || { fail="the body of GET $p is not JSON with status ok"; break; }
    ! cmp -s "$work/web.body" "$work/web.index" || { fail="the body of GET $p equals the page"; break; }
  done
  if [ -z "$fail" ]; then ok 7B-14; else bad 7B-14 "$fail"; fi
  # 7B-15: sign in from the page's origin, then /api/v1/me with the cookie (in a mode-600 header file, never in an argument)
  if [ "$adm" -ne 0 ]; then
    bad 7B-15 "no admin (4B-14 failed)"
  else
    login
    if [ "$login_code" != 200 ]; then bad 7B-15 "login from the page origin answered $login_code, expected 200"
    elif ! cookie_ok "$work/login.hdr"; then bad 7B-15 "$reason"
    else
      cookie_value "$work/login.hdr" >"$work/seed.cookie3"
      chmod 600 "$work/seed.cookie3"
      cookie3_ok=1
      printf 'Cookie: wb_session=%s\n' "$(cat "$work/seed.cookie3")" >"$work/cookie3.hdr"
      chmod 600 "$work/cookie3.hdr"
      code=$(curl -sS --max-time 15 -o "$work/web.me" -w '%{http_code}' -H "@$work/cookie3.hdr" "http://127.0.0.1:$port/api/v1/me" 2>/dev/null || true)
      if [ "$code" != 200 ]; then bad 7B-15 "GET /api/v1/me with the cookie answered $code, expected 200"
      elif ! jq -e --arg e "$admin_email" '.email == $e' "$work/web.me" >/dev/null 2>&1; then bad 7B-15 "GET /api/v1/me did not return the email of the admin"
      else
        code=$(http_code /api/v1/me)
        if [ "$code" = 401 ]; then ok 7B-15; else bad 7B-15 "control failed: GET /api/v1/me without the cookie answered $code, expected 401"; fi
      fi
    fi
  fi
  # 7B-16: wb-server loaded /srv/web on a read-only root file system; no EROFS in the logs of wb-server and wb-migrate
  out=$(wfile)
  run_cap "$out" compose_p logs --no-color wb-server wb-migrate
  printf 'fixture line one: open /x failed: EROFS\nfixture line two: touch: Read-only file system\n' >"$work/web.erofs.fixture"
  erofs_n=$(grep -Eic "$web_erofs_re" "$work/web.erofs.fixture" || true)
  if [ "$rc" -ne 0 ] || [ ! -s "$out" ]; then bad 7B-16 "control failed: the logs of wb-server and wb-migrate could not be fetched or are empty (exit $rc)"
  elif [ "$erofs_n" != 2 ]; then bad 7B-16 "control failed: the search expression matched $erofs_n of the 2 fixture lines"
  elif grep -Eiq "$web_erofs_re" "$out"; then bad 7B-16 "EROFS or 'Read-only file system' in the logs: $(oneline "$(grep -Ei -m 3 "$web_erofs_re" "$out")")"
  else ok 7B-16; fi
}

cap=""
login_code=""
cmd_stack() {
  local out up_ok=0 cookie1_ok=0 cookie2_ok=0 req cid role n adm_rc old_migrate new_migrate code body s seed_hits seed_name want_ver bg_rc ctl_rc ctl c keyed bound inspect_names inspect_urls pid1_names pid1_urls
  engine_check
  gate_disk "$gate_image_gb" "$gate_image_gb"
  have curl || die "curl not found"
  have jq || die "jq not found"
  compose_detect
  scratch_make
  port=$(free_port) || die "no free host port in 18080..18999"
  node_port=$(free_port "$port") || die "no second free host port in 18080..18999"
  cap="$work/capture"  # seeds, captures and logins live in $work, never in the build context ($scratch)
  mkdir -m 700 "$cap"
  cp "$scratch/.env.example" "$scratch/.env"
  set_env WB_HOST_PORT "$port"
  set_env WB_PUBLIC_URL "http://127.0.0.1:$port"
  set_env WB_HOST_NODE_PORT "$node_port"
  set_env WB_NODE_GATEWAY_URL "https://127.0.0.1:$node_port"
  set_env WB_IMAGE_TAG "check-$pid"
  image_made=1
  out=$(wfile)
  run_cap "$out" "$scratch/scripts/gen-secrets.sh"
  [ "$rc" -eq 0 ] || { show_tail "$out"; die "scripts/gen-secrets.sh exited $rc"; }
  for n in $secret_names; do cp "$scratch/secrets/$n" "$work/seed.$n"; done
  chmod 600 "$work"/seed.*

  # 4B-05: up, then poll health of postgres and wb-server (no reliance on up --wait)
  project_started=1
  note "$project: up -d --build (host ports $port and $node_port)"
  out=$(wfile)
  run_cap "$out" compose_p up -d --build
  if [ "$rc" -ne 0 ]; then
    bad 4B-05 "compose up -d --build exited $rc"
    show_tail "$out"
  elif wait_healthy_all 120 postgres wb-server; then
    up_ok=1
    ok 4B-05
  else
    bad 4B-05 "postgres and wb-server are not both healthy within 120 seconds"
    capture_state failed-up
    show_tail "$cap/failed-up.logs"
  fi
  if [ "$up_ok" -ne 1 ]; then
    bad_all "the stack is not up (4B-05)" 4B-02 4B-06 4B-07 4B-08 4B-09 4B-10 4B-11:wb_owner 4B-11:wb_app 4B-12 4B-13 4B-14 4B-15 4B-16:healthz 4B-16:readyz 4B-17 4B-18 4B-21 4B-22 4B-23 4B-24 4B-25 4B-26 7B-10 7B-11 7B-12 7B-13 7B-14 7B-15 7B-16 8A-28 8A-37 9C-12:container
    stack_teardown_19 4B-19 0
    finish 34
    return
  fi

  # 4B-02: uid of PID 1 inside wb-server
  out=$(wfile)
  run_cap "$out" compose_p exec -T wb-server bash -c "grep '^Uid:' /proc/1/status; cat /proc/1/comm"
  s=$(awk '/^Uid:/ { print $2 }' "$out")
  if [ "$rc" -ne 0 ] || [ -z "$s" ]; then
    bad 4B-02 "cannot read /proc/1/status in wb-server (exit $rc)"
  elif ! grep -qx 'wb-server' "$out"; then
    bad 4B-02 "PID 1 is '$(tail -n 1 "$out")', not wb-server, so its uid says nothing about the server"
  elif [ "$s" = 0 ]; then
    bad 4B-02 "PID 1 runs as uid 0"
  else
    ok 4B-02
  fi
  # 4B-06, 4B-07, 4B-08
  code=$(http_code /healthz)
  if [ "$code" = 200 ]; then ok 4B-06; else bad 4B-06 "GET /healthz answered $code"; fi
  code=$(http_code /readyz)
  if [ "$code" = 200 ]; then ok 4B-07; else bad 4B-07 "GET /readyz answered $code"; fi
  code=$(http_code /readyz)
  if [ "$port" = 8080 ]; then bad 4B-08 "the check port is 8080, so this proves nothing about another port"
  elif [ "$code" = 200 ]; then ok 4B-08
  else bad 4B-08 "GET /readyz on port $port (Host 127.0.0.1:$port) answered $code"; fi
  # 4B-10: wb-migrate exited with code 0
  cid=$(service_cid wb-migrate)
  if [ -z "$cid" ]; then
    bad 4B-10 "no wb-migrate container"
  else
    s=$(docker inspect -f '{{.State.Status}} {{.State.ExitCode}}' "$cid" 2>/dev/null || true)
    if [ "$s" = "exited 0" ]; then ok 4B-10; else bad 4B-10 "wb-migrate state is '$s', expected 'exited 0'"; fi
  fi
  old_migrate=$cid
  # 4B-11: neither role is a superuser
  out=$(wfile)
  run_cap "$out" psql_pg postgres wb -tA -c "select rolname, rolsuper from pg_roles where rolname in ('wb_owner','wb_app') order by 1"
  for role in wb_owner wb_app; do
    if [ "$rc" -ne 0 ]; then bad 4B-11 "psql exited $rc" "$role"; show_tail "$out"
    elif grep -qx "$role|f" "$out"; then ok 4B-11 "$role"
    elif grep -qx "$role|t" "$out"; then bad 4B-11 "$role is a superuser" "$role"
    else bad 4B-11 "role $role not found in pg_roles" "$role"; fi
  done
  # 4B-12: no wb_owner session (and the superuser sees at least its own, so the view is readable)
  out=$(wfile)
  run_cap "$out" psql_pg postgres wb -tA -c "select count(*) filter (where usename = 'wb_owner'), count(*) filter (where usename = 'postgres') from pg_stat_activity"
  s=$(tr -d '\r ' <"$out" | tail -n 1)
  if [ "$rc" -ne 0 ]; then bad 4B-12 "psql exited $rc"; show_tail "$out"
  elif [ "${s%%|*}" != 0 ]; then bad 4B-12 "pg_stat_activity shows ${s%%|*} session(s) of wb_owner"
  elif [ "${s#*|}" -lt 1 ] 2>/dev/null; then bad 4B-12 "pg_stat_activity shows no session of the superuser itself, so the view proves nothing"
  else ok 4B-12; fi
  # 4B-13: wb_app cannot update audit_record: SQLSTATE 42501 (control: it connects as wb_app)
  out=$(wfile)
  run_cap "$out" psql_pg wb_app wb -tA -c "select current_user"
  if [ "$rc" -ne 0 ] || ! grep -qx wb_app "$out"; then
    bad 4B-13 "control failed: cannot connect as wb_app (exit $rc)"
    show_tail "$out"
  else
    out=$(wfile)
    run_cap "$out" psql_pg wb_app wb -v VERBOSITY=verbose -c "update audit_record set outcome = outcome"
    if [ "$rc" -eq 0 ]; then bad 4B-13 "the update as wb_app succeeded"
    elif grep -q '42501' "$out"; then ok 4B-13
    else bad 4B-13 "the update failed but not with SQLSTATE 42501"; show_tail "$out"; fi
  fi
  # 4B-26: pg_hba.conf (SEC M-2). Over TCP the superuser is refused (the rule `host all all all reject`), and the
  # control, wb_app to wb over TCP with its own password, succeeds, so the refusal is not a broken connection path.
  out=$(wfile)
  run_cap "$out" psql_tcp wb_app wb wb_app_password -tA -c "select 1"
  if [ "$rc" -ne 0 ] || [ "$(tr -d '\r ' <"$out" | tail -n 1)" != 1 ]; then
    bad 4B-26 "control failed: wb_app to wb over TCP did not return 1 (exit $rc): $(oneline "$(cat "$out")")"
  else
    out=$(wfile)
    run_cap "$out" psql_tcp postgres postgres wb_pg_superuser_password -tA -c "select 1"
    if [ "$rc" -eq 0 ]; then bad 4B-26 "the superuser postgres connected over TCP to the database postgres"
    elif grep -Eq 'no pg_hba\.conf entry|pg_hba\.conf rejects connection' "$out"; then ok 4B-26
    else bad 4B-26 "the TCP connection of postgres failed, but not with a pg_hba.conf message: $(oneline "$(cat "$out")")"; fi
  fi
  # 4B-21: schema_migration is at the highest version of crates/wb-store/migrations (2 since WB-009 C-01; read from the
  # files of the scratch copy, which is the tree that the image was built from, so the next migration needs no edit here)
  want_ver=$(latest_migration "$scratch/crates/wb-store/migrations") || want_ver=""
  out=$(wfile)
  run_cap "$out" psql_pg postgres wb -tA -c "select max(version) from schema_migration"
  if [ -z "$want_ver" ]; then bad 4B-21 "cannot tell the expected version: $reason"
  elif [ "$rc" -eq 0 ] && [ "$(tr -d '\r ' <"$out" | tail -n 1)" = "$want_ver" ]; then ok 4B-21
  else bad 4B-21 "max(version) is '$(oneline "$(cat "$out")")', expected $want_ver"; fi
  # 4B-23: the owner secret and the app password are not in wb-server (control: the database URL file is readable;
  # since WB-008 8A-37 it replaces the app password in this container)
  out=$(wfile)
  run_cap "$out" compose_p exec -T wb-server bash -c 'test -r /run/secrets/wb_database_url && test ! -e /run/secrets/wb_owner_password && test ! -e /run/secrets/wb_app_password'
  if [ "$rc" -eq 0 ]; then ok 4B-23; else bad 4B-23 "inside wb-server /run/secrets/wb_database_url is not readable, or /run/secrets/wb_owner_password or /run/secrets/wb_app_password exists (exit $rc)"; fi
  # 8A-28 (WB-008): the master key is mounted in wb-server only (control: readable there, 64 bytes), and the project
  # publishes exactly two ports, 8080 and 8443 of wb-server, both on 127.0.0.1, on the ports this run chose (so the
  # node port is in 18080..18999). Read from docker inspect, never from a connection; the key value is never read.
  cid=$(service_cid wb-server)
  s=$(compose_p exec -T wb-server bash -c 'test -r /run/secrets/wb_master_key && wc -c </run/secrets/wb_master_key' 2>/dev/null | tr -d '\r ' || true)
  if [ -z "$cid" ]; then
    bad 8A-28 "no wb-server container"
  elif [ "$s" != 64 ]; then
    bad 8A-28 "control failed: /run/secrets/wb_master_key is missing, unreadable or not 64 bytes inside wb-server"
  else
    keyed=""
    bound=""
    for c in $(compose_p ps -a -q 2>/dev/null || true); do
      if [[ "$(docker inspect -f '{{range .Mounts}}{{.Destination}} {{end}}' "$c" 2>/dev/null)" == *wb_master_key* ]]; then
        keyed="$keyed $(docker inspect -f '{{.Name}}' "$c" 2>/dev/null)"
      fi
      bound="$bound$(docker inspect -f '{{json .NetworkSettings.Ports}}' "$c" 2>/dev/null | jq -r 'to_entries[] | select(.value != null) | .key as $k | .value[] | "\($k) \(.HostIp):\(.HostPort)"' 2>/dev/null || true)"$'\n'
    done
    bound=$(printf '%s' "$bound" | sed '/^$/d' | sort | tr '\n' ',')
    if [[ "$keyed" != *wb-server* ]] || [ "$(wc -w <<<"$keyed" | tr -d ' ')" != 1 ]; then
      bad 8A-28 "the master key is mounted in:${keyed:- no container}; expected wb-server only"
    elif [ "$bound" != "8080/tcp 127.0.0.1:$port,8443/tcp 127.0.0.1:$node_port," ]; then
      bad 8A-28 "published ports are '${bound:-none}', expected exactly 8080/tcp on 127.0.0.1:$port and 8443/tcp on 127.0.0.1:$node_port"
    else
      ok 8A-28
    fi
  fi
  # 4B-24: WB_MIGRATION_DATABASE_URL is in none of: exec env, the environment of PID 1, docker inspect (control: PID 1 has WB_DATABASE_URL_FILE, since WB-008 8A-37)
  out=$(wfile)
  run_cap "$out" compose_p exec -T wb-server bash -c 'env | cut -d= -f1; echo ---; tr "\0" "\n" </proc/1/environ | cut -d= -f1'
  cid=$(service_cid wb-server)
  if [ "$rc" -ne 0 ]; then bad 4B-24 "cannot list the environment (exit $rc)"
  elif ! grep -qx 'WB_DATABASE_URL_FILE' <(sed -n '/^---$/,$p' "$out"); then bad 4B-24 "control failed: PID 1 has no WB_DATABASE_URL_FILE, so its environment was not read"
  elif grep -qx 'WB_MIGRATION_DATABASE_URL' "$out"; then bad 4B-24 "WB_MIGRATION_DATABASE_URL is in the environment of wb-server"
  elif [ -z "$cid" ] || grep -q 'WB_MIGRATION_DATABASE_URL' <<<"$(docker inspect -f '{{range .Config.Env}}{{println .}}{{end}}' "$cid" 2>/dev/null)"; then
    bad 4B-24 "WB_MIGRATION_DATABASE_URL is in docker inspect Config.Env (or the container is gone)"
  else ok 4B-24; fi
  # 8A-37 (WB-008, closes WB-004 R-3): the database URL is in no environment of wb-server. Read the variable names and the
  # count of values that look like a database URL, from PID 1 and from Config.Env of docker inspect. Whole names are compared
  # (grep -qx), because WB_DATABASE_URL is a prefix of WB_DATABASE_URL_FILE. Control: PID 1 has WB_DATABASE_URL_FILE. On
  # failure only names and counts are printed, never a value.
  out=$(wfile)
  run_cap "$out" compose_p exec -T wb-server bash -c 'tr "\0" "\n" </proc/1/environ | cut -d= -f1; echo ---; tr "\0" "\n" </proc/1/environ | grep -cE "postgres(ql)?://" || true'
  cid=$(service_cid wb-server)
  inspect_names=""
  inspect_urls=1
  if [ -n "$cid" ]; then
    inspect_names=$(docker inspect -f '{{range .Config.Env}}{{println .}}{{end}}' "$cid" 2>/dev/null | cut -d= -f1)
    inspect_urls=$(docker inspect -f '{{range .Config.Env}}{{println .}}{{end}}' "$cid" 2>/dev/null | grep -cE 'postgres(ql)?://' || true)
  fi
  pid1_names=$(sed -n '1,/^---$/p' "$out" | sed '/^---$/d')
  pid1_urls=$(sed -n '/^---$/,$p' "$out" | sed '/^---$/d' | tail -n 1 | tr -d '\r ')
  if [ "$rc" -ne 0 ] || [ -z "$cid" ] || [ -z "$inspect_names" ]; then bad 8A-37 "cannot read the environment of PID 1 or Config.Env of wb-server (exit $rc)"
  elif ! grep -qx 'WB_DATABASE_URL_FILE' <<<"$pid1_names"; then bad 8A-37 "control failed: PID 1 has no WB_DATABASE_URL_FILE, so its environment was not read"
  elif grep -qx 'WB_DATABASE_URL' <<<"$pid1_names"; then bad 8A-37 "the variable WB_DATABASE_URL is in the environment of PID 1 of wb-server"
  elif grep -qx 'WB_DATABASE_URL' <<<"$inspect_names"; then bad 8A-37 "the variable WB_DATABASE_URL is in Config.Env of wb-server (docker inspect)"
  elif [ "$pid1_urls" != 0 ]; then bad 8A-37 "$pid1_urls value(s) in the environment of PID 1 of wb-server contain postgres:// or postgresql:// (names not shown, values never printed)"
  elif [ "$inspect_urls" != 0 ]; then bad 8A-37 "$inspect_urls value(s) in Config.Env of wb-server contain postgres:// or postgresql:// (values never printed)"
  else ok 8A-37; fi
  # 4B-25: no setuid or setgid regular file in the image (SEC M-1). Run as root over the image, with the entrypoint
  # replaced, so that find can read every directory; the control is that the same find reaches wb-server. The
  # directories are left out (-type f): Debian makes /usr/local/* setgid on purpose.
  out=$(wfile)
  # shellcheck disable=SC2016  # single quotes are intended: the text runs inside the container
  run_cap "$out" docker run --rm --name "wb-check-$pid-setuid" --user 0:0 --entrypoint bash "$image" -c \
    'a=$(find / -xdev -type f -name wb-server) && b=$(find / -xdev -type f -perm /6000) && [ "$a" = /usr/local/bin/wb-server ] && [ -z "$b" ] || { echo "control=[$a] setuid-or-setgid=[$b]"; exit 1; }'
  if [ "$rc" -eq 0 ]; then ok 4B-25; else bad 4B-25 "the find found a setuid or setgid file, or did not reach wb-server, or failed (exit $rc): $(oneline "$(cat "$out")")"; fi

  # 4B-14: the documented admin command (deploy/README.md), password as one line on stdin without a terminal
  printf '%s\n' "$(hexval 12)" >"$work/admin-password"
  chmod 600 "$work/admin-password"
  tr -d '\n' <"$work/admin-password" >"$work/seed.admin"
  chmod 600 "$work/seed.admin"
  out=$(wfile)
  run_cap "$out" compose_p exec -T wb-server wb-entrypoint admin create --email "$admin_email" --display-name "$admin_name" <"$work/admin-password"
  adm_rc=$rc
  if [ "$adm_rc" -eq 0 ]; then ok 4B-14; else bad 4B-14 "admin create exited $adm_rc"; show_tail "$out"; fi
  # 4B-15: login from the host
  if [ "$adm_rc" -ne 0 ]; then
    bad 4B-15 "no admin (4B-14 failed)"
  else
    login
    if [ "$login_code" != 200 ]; then bad 4B-15 "login answered $login_code, expected 200"
    elif ! cookie_ok "$work/login.hdr"; then bad 4B-15 "$reason"
    else
      cookie_value "$work/login.hdr" >"$work/seed.cookie1"
      chmod 600 "$work/seed.cookie1"
      cookie1_ok=1
      ok 4B-15
    fi
  fi

  # 7B-10 to 7B-16: the web build served by this stack (helpers above cmd_stack)
  stack_web_checks "$adm_rc"

  # 4B-17, 4B-22: down (volumes kept) and up again; wb-migrate runs again and exits 0; the login still works
  capture_state pre-down
  note "$project: down (volumes kept), then up -d"
  run_cap "$(wfile)" compose_p down
  out=$(wfile)
  run_cap "$out" compose_p up -d
  if [ "$rc" -ne 0 ]; then
    bad 4B-17 "compose up -d after down exited $rc"
    bad 4B-22 "the stack did not come back (4B-17)"
    show_tail "$out"
  elif ! wait_healthy_all 120 postgres wb-server; then
    bad 4B-17 "postgres and wb-server are not healthy within 120 seconds after the restart"
    bad 4B-22 "the stack did not come back (4B-17)"
  else
    new_migrate=$(service_cid wb-migrate)
    s=$(docker inspect -f '{{.State.Status}} {{.State.ExitCode}}' "${new_migrate:-none}" 2>/dev/null || true)
    if [ -z "$new_migrate" ] || [ "$new_migrate" = "$old_migrate" ]; then bad 4B-17 "wb-migrate was not run again (same or no container)"
    elif [ "$s" != "exited 0" ]; then bad 4B-17 "wb-migrate state after the restart is '$s', expected 'exited 0'"
    else ok 4B-17; fi
    if [ "$adm_rc" -ne 0 ]; then
      bad 4B-22 "no admin (4B-14 failed)"
    else
      login
      if [ "$login_code" = 200 ] && cookie_ok "$work/login.hdr"; then
        cookie_value "$work/login.hdr" >"$work/seed.cookie2"
        chmod 600 "$work/seed.cookie2"
        cookie2_ok=1
        ok 4B-22
      else
        bad 4B-22 "login after the restart answered $login_code"
      fi
    fi
  fi

  # 9C-12 container (WB-009 C-03, T-8): `break-glass search` runs in a one-off wb-migrate container, the only place with the
  # owner secret besides postgres, and `serve` cannot run it. The value is a random 48-hex string that is stored nowhere,
  # given on stdin from a mode-600 file (never an argument or a variable); the run must exit 0 and its output must not hold
  # it. Control: the same command in the wb-server container fails at the entrypoint, naming the missing secret. It runs
  # after the restart of 4B-17 and uses the running stack: no new build, no new service.
  printf '%s\n' "$(hexval 24)" >"$work/seed.search"
  chmod 600 "$work/seed.search"
  out=$(wfile)
  run_cap "$out" compose_p run --rm --no-deps -T wb-migrate break-glass search <"$work/seed.search"
  bg_rc=$rc
  ctl=$(wfile)
  run_cap "$ctl" compose_p exec -T wb-server wb-entrypoint break-glass search <"$work/seed.search"
  ctl_rc=$rc
  if [ "$bg_rc" -ne 0 ]; then bad 9C-12 "break-glass search in the one-off wb-migrate container exited $bg_rc (output not shown: it may hold database text)" container
  elif grep -qF -f "$work/seed.search" "$out"; then bad 9C-12 "the output of break-glass search holds the searched value" container
  elif [ "$ctl_rc" -eq 0 ]; then bad 9C-12 "break-glass search ran inside wb-server, which must not have the owner secret" container
  elif ! grep -q 'wb_owner_password' "$ctl"; then bad 9C-12 "control failed: in wb-server the command failed, but not at the missing wb_owner_password secret" container
  elif grep -qF -f "$work/seed.search" "$ctl"; then bad 9C-12 "the error output holds the searched value" container
  else ok 9C-12 container; fi

  # 4B-16: with postgres stopped, /healthz answers 200 and /readyz answers 503 naming database
  run_cap "$(wfile)" compose_p stop postgres
  n=0
  code=""
  while [ "$n" -lt 60 ]; do
    code=$(http_code /readyz)
    [ "$code" != 503 ] || break
    sleep 2
    n=$((n + 2))
  done
  body=$(cat "$work/http.body" 2>/dev/null || true)
  if [ "$code" != 503 ]; then bad 4B-16 "GET /readyz answered $code with postgres stopped, expected 503" readyz
  elif ! grep -qF database <<<"$body"; then bad 4B-16 "the 503 body does not name database" readyz
  else ok 4B-16 readyz; fi
  code=$(http_code /healthz)
  if [ "$code" = 200 ]; then ok 4B-16 healthz; else bad 4B-16 "GET /healthz answered $code with postgres stopped, expected 200" healthz; fi
  run_cap "$(wfile)" compose_p start postgres
  wait_healthy postgres 120 || true
  wait_healthy wb-server 120 || true

  # 4B-09: hosted mode: https public URL; the probe sends its own Host, so wb-server still becomes healthy
  capture_state pre-hosted
  set_env WB_PUBLIC_URL "https://wb.example.test"
  note "$project: up -d with WB_PUBLIC_URL=https://wb.example.test"
  out=$(wfile)
  run_cap "$out" compose_p up -d
  if [ "$rc" -ne 0 ]; then bad 4B-09 "compose up -d with the https public URL exited $rc"; show_tail "$out"
  elif ! wait_healthy wb-server 120; then bad 4B-09 "wb-server is not healthy within 120 seconds with WB_PUBLIC_URL=https://wb.example.test"
  else
    # healthy proves nothing if the old container was kept: it must carry the https URL
    cid=$(service_cid wb-server)
    if [ -n "$cid" ] && grep -qxF 'WB_PUBLIC_URL=https://wb.example.test' <<<"$(docker inspect -f '{{range .Config.Env}}{{println .}}{{end}}' "$cid" 2>/dev/null)"; then
      ok 4B-09
    else
      bad 4B-09 "wb-server is healthy but its container does not carry WB_PUBLIC_URL=https://wb.example.test (it was not recreated)"
    fi
  fi

  # 4B-18: no seed in the logs or the inspect output of any container of the project (captured before each removal)
  capture_state final
  seed_hits=""
  : >"$work/cap-all"
  for s in "$cap"/*; do cat "$s" >>"$work/cap-all"; done
  if [ ! -s "$cap/pre-down.logs" ] || [ ! -s "$cap/final.logs" ] || [ ! -s "$cap/final.inspect" ] || [ ! -s "$cap/pre-down.inspect" ]; then
    bad 4B-18 "a captured log or inspect file is empty, so the search would be vacuous"
  elif ! grep -q 'database system is ready' "$work/cap-all"; then
    bad 4B-18 "control failed: the captured logs hold no postgres startup line"
  elif ! grep -qF "WB_HTTP_ADDR=0.0.0.0:8080" "$work/cap-all"; then
    bad 4B-18 "control failed: the captured inspect output holds no container environment"
  else
    req="wb_pg_superuser_password wb_owner_password wb_app_password wb_master_key wb_database_url admin search"
    [ "$cookie1_ok" -eq 0 ] || req="$req cookie1"
    [ "$cookie2_ok" -eq 0 ] || req="$req cookie2"
    [ "$cookie3_ok" -eq 0 ] || req="$req cookie3"
    for seed_name in $req; do
      if [ ! -s "$work/seed.$seed_name" ]; then
        seed_hits="${seed_hits:+$seed_hits, }EMPTY-SEED-$seed_name"
      elif grep -qF -f "$work/seed.$seed_name" "$work/cap-all"; then
        seed_hits="${seed_hits:+$seed_hits, }$seed_name"
      fi
    done
    case "$seed_hits" in
      '') ok 4B-18 ;;
      *EMPTY-SEED-*) bad 4B-18 "a seed is missing or empty, so it was not searched for: $seed_hits" ;;
      *) bad 4B-18 "seed(s) found in logs or inspect output: $seed_hits" ;;
    esac
  fi
  stack_teardown_19 4B-19 1
  finish 34
}

# 4B-19: down -v leaves no container, network or volume of the project. Strict mode (the stack came up): the three
# listings must find something before down -v, or the label filter would make an empty result prove nothing.
stack_teardown_19() {  # stack_teardown_19 <id> <strict 0|1>
  local id=$1 strict=$2 c v nw down_rc
  c=$(docker ps -a -q --filter "label=com.docker.compose.project=$project" 2>/dev/null || true)
  v=$(docker volume ls -q --filter "label=com.docker.compose.project=$project" 2>/dev/null || true)
  nw=$(docker network ls -q --filter "label=com.docker.compose.project=$project" 2>/dev/null || true)
  note "$project: down -v --remove-orphans"
  run_cap "$(wfile)" compose_p down -v --remove-orphans
  down_rc=$rc
  if [ "$strict" = 1 ] && { [ -z "$c" ] || [ -z "$v" ] || [ -z "$nw" ]; }; then
    bad "$id" "control failed: before down -v the label filter found containers='$(wc -w <<<"$c" | tr -d ' ')' volumes='$(wc -w <<<"$v" | tr -d ' ')' networks='$(wc -w <<<"$nw" | tr -d ' ')', so an empty result would prove nothing"
    return
  fi
  c=$(docker ps -a -q --filter "label=com.docker.compose.project=$project" 2>/dev/null) || { bad "$id" "docker ps failed after down -v"; return; }
  v=$(docker volume ls -q --filter "label=com.docker.compose.project=$project" 2>/dev/null) || { bad "$id" "docker volume ls failed after down -v"; return; }
  nw=$(docker network ls -q --filter "label=com.docker.compose.project=$project" 2>/dev/null) || { bad "$id" "docker network ls failed after down -v"; return; }
  if [ "$down_rc" -ne 0 ]; then bad "$id" "compose down -v exited $down_rc"
  elif [ -n "$c$v$nw" ]; then bad "$id" "left behind: containers='$c' volumes='$v' networks='$nw'"
  else ok "$id"; fi
}

# ---------------------------------------------------------------- linux: 4B-20

mk_summary() {  # mk_summary <file> <3A total> <with CI-11: yes|no> <tests of CI-07> <final line: yes|no>
  local g
  {
    printf '    %-6s %d/%d criteria with a passing test, 80 passing tests\n' 3A "$2" 36
    printf '    %-6s 27/27 criteria with a passing test, 60 passing tests\n' 3B
    printf '    %-6s 8/8 criteria with a passing test, 20 passing tests\n' 3C
    printf '    %-6s 11/11 criteria with a passing test, 30 passing tests\n' 5A
    for g in CI-01 CI-02 CI-03 CI-05 CI-06 CI-08 CI-10; do printf '    %-6s 2/2 criteria with a passing test, 3 passing tests\n' "$g"; done
    printf '    %-6s 2/2 criteria with a passing test, %d passing tests\n' CI-07 "$4"
    if [ "$3" = yes ]; then printf '    %-6s 2/2 criteria with a passing test, 3 passing tests\n' CI-11; fi
    if [ "$5" = yes ]; then echo "check.sh: all checks passed"; fi
  } >"$1"
}
cmd_linux() {
  local out inner g
  engine_check
  gate_disk "$gate_linux_gb" "$gate_linux_gb"
  # the summary parser proves itself first
  mkdir -p "$work/sum"
  mk_summary "$work/sum/good" 36 yes 3 yes
  mk_summary "$work/sum/short" 32 yes 3 yes
  mk_summary "$work/sum/missing" 36 no 3 yes
  mk_summary "$work/sum/zero" 36 yes 0 yes
  mk_summary "$work/sum/nofinal" 36 yes 3 no
  if ! summary_ok "$work/sum/good"; then
    bad 4B-20 "summary parser self-test: the good fixture is rejected ($reason)"
    finish 1
    return
  fi
  for g in short missing zero nofinal; do
    if summary_ok "$work/sum/$g"; then
      bad 4B-20 "summary parser self-test: the '$g' fixture is accepted"
      finish 1
      return
    fi
  done
  scratch_make
  out="$work/linux.out"
  # the Linux container installs the setup of ci-linux-setup.sh, then runs the check command of tasks 2.13
  # then the root cases of WB-008 B-04, as the step after Check in the linux job of ci.yml (this container runs as root)
  inner="mkdir -p /work && tar -x -C /work && cd /work && scripts/ci-linux-setup.sh && $linux_check_cmd && scripts/root-refusal-check.sh"
  linux_started=1
  note "docker run $linux_ctr ($rust_image): scripts/check.sh as user wb, then scripts/root-refusal-check.sh as root"
  set +e
  COPYFILE_DISABLE=1 tar -C "$scratch" -cf - . \
    | docker run -i --name "$linux_ctr" -e CARGO_PROFILE_DEV_DEBUG -e CARGO_PROFILE_TEST_DEBUG -e CARGO_BUILD_JOBS "$rust_image" bash -c "$inner" 2>&1 \
    | tee "$out" >&2
  rc=${PIPESTATUS[1]}
  set -e
  if [ "$rc" -ne 0 ]; then
    bad 4B-20 "the container run exited $rc"
  elif summary_ok "$out"; then
    ok 4B-20
  else
    bad 4B-20 "$reason"
  fi
  finish 1
}

# ---------------------------------------------------------------- main

finish() {  # finish <expected number of result lines>
  echo "stack-check: $n_pass/$n_total passed"
  if [ "$n_total" -ne "$1" ]; then
    echo "stack-check: internal error: $n_total result lines, expected $1" >&2
    exit 1
  fi
  [ "$n_pass" -eq "$n_total" ]
}

usage() {
  echo "usage: stack-check.sh preflight|image|stack|linux" >&2
  exit 2
}

main() {
  local w
  [ "$#" -eq 1 ] || usage
  case "$1" in
    preflight | image | stack | linux) ;;
    *) usage ;;
  esac
  export LC_ALL=C
  pid=$$
  project="wb-check-$pid"
  image="wb-server:check-$pid"
  linux_ctr="wb-check-linux-$pid"
  home_base=${HOME%/}
  [ -n "$home_base" ] || die "HOME is not set"
  trap cleanup EXIT
  trap 'exit 130' INT TERM
  if [ "$1" != preflight ]; then
    mkdir -p "$home_base/.wb-check"
    chmod 700 "$home_base/.wb-check"
    # work holds the seeds, the captures and the logins: mode 700, outside the build context, removed by the trap.
    # It is assigned only after a successful mkdir (which fails on an existing name), so the trap never removes a
    # directory that this run did not create (SEC L-5).
    w="$home_base/.wb-check/$pid.work"
    mkdir -m 700 "$w" || die "$w exists or cannot be created; remove it by hand if it is stale"
    work=$w
  fi
  case "$1" in
    preflight) cmd_preflight ;;
    image) cmd_image ;;
    stack) cmd_stack ;;
    linux) cmd_linux ;;
  esac
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  main "$@"
fi
