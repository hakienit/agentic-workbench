#!/usr/bin/env bash
# Part A checks of WB-004 (docs/specs/WB-004-tasks.md 2.14; criteria 4A-01 to 4A-33 of docs/specs/WB-004.md).
#
#   scripts/pipeline-check.sh static    4A-01..06, 4A-11..17, 4A-19..33, 7A-01..06, 7B-01..06, 9A-10 (units; WB-009); builds nothing
#   scripts/pipeline-check.sh msrv      4A-07 (check-extra.sh msrv), 4A-08
#   scripts/pipeline-check.sh release   4A-09, 4A-10 (check-extra.sh release)
#
# One line per criterion (per case where the criterion has cases): "PASS 4A-nn" or "FAIL 4A-nn: <reason>",
# then "pipeline-check: <passed>/<total> passed". Exit 0 if all pass, 1 otherwise, 2 for usage. Every criterion
# of the group runs even after a failure. It fails and never skips: a missing tool or file is a FAIL line that
# names it. 4A-18 is a discovery record, not a check.
#
# A check that cannot fail proves nothing (risk R-14), so:
#   - a pure text check first proves itself on fixtures: a good one it must accept, bad ones it must reject;
#     a check whose self-test fails reports FAIL, whatever the real file says;
#   - a negative case (4A-02, 4A-05, 4A-08, 4A-12, 4A-27) has a control that must pass first, so the bad case
#     fails for the stated reason and not because the tool or the config is broken.
# The working tree is never edited: mutations happen in a scratch copy (git ls-files, so uncommitted files are
# included; target/, secrets/ and .env are not) that an EXIT trap removes.
set -euo pipefail

# Disk gates in GiB of free space on $HOME before a cargo build: expected peak plus 3 GiB (tasks 1.1). The lean
# value applies when CARGO_PROFILE_DEV_DEBUG=0 is set, otherwise the default-debuginfo value applies, so
# declining lean builds cannot start an oversized build. The upper-case variable overrides (GATE_MSRV_GB,
# GATE_RELEASE_GB).
gate_msrv_gb=9
gate_release_gb=8
if [ "${CARGO_PROFILE_DEV_DEBUG:-}" != 0 ]; then
  gate_msrv_gb=15
fi
gate_msrv_gb=${GATE_MSRV_GB:-$gate_msrv_gb}
gate_release_gb=${GATE_RELEASE_GB:-$gate_release_gb}

usage() {
  echo "usage: pipeline-check.sh static|msrv|release" >&2
  exit 2
}
[ "$#" -eq 1 ] || usage
group=$1
case "$group" in
  static | msrv | release) ;;
  *) usage ;;
esac

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
cd "$root"
export LC_ALL=C

tmp_base=${TMPDIR:-/tmp}
tmp_base=${tmp_base%/}
tmp_dirs=""
secret_names="wb_pg_superuser_password wb_owner_password wb_app_password wb_master_key wb_database_url"

# ---------------------------------------------------------------- output, counters, cleanup

n_pass=0
n_total=0
reason=""

oneline() { printf '%s' "$1" | tr '\n\r' '  ' | cut -c1-500; }
ok() { n_pass=$((n_pass + 1)); n_total=$((n_total + 1)); echo "PASS $1${2:+ $2}"; }
bad() { n_total=$((n_total + 1)); echo "FAIL $1${3:+ $3}: $(oneline "$2")"; }
# bad_all <reason> <id|id:case>...
bad_all() {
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

new_tmp() {  # sets new_tmp_dir
  new_tmp_dir=$(mktemp -d "$tmp_base/wb-scratch.XXXXXX") || return 1
  tmp_dirs="$tmp_dirs$new_tmp_dir"$'\n'
}
cleanup() {
  local d
  while IFS= read -r d; do
    [ -n "$d" ] || continue
    case "$d" in
      "$tmp_base"/wb-scratch.*)
        chmod -R u+rwX "$d" 2>/dev/null || true
        rm -rf "$d"
        ;;
    esac
  done <<EOF
$tmp_dirs
EOF
}
trap cleanup EXIT
trap 'exit 130' INT TERM

have() { command -v "$1" >/dev/null 2>&1; }
path_mode() { stat -c '%a' "$1" 2>/dev/null || stat -f '%Lp' "$1"; }  # GNU stat, then BSD stat (as scripts/check.sh)

rc=0
run_cap() {  # run_cap <outfile> <cmd...>: output to the file, exit status in $rc (never aborts)
  local out=$1
  shift
  rc=0
  "$@" >"$out" 2>&1 || rc=$?
}

new_tmp || { echo "pipeline-check: cannot create a scratch directory under $tmp_base" >&2; exit 1; }
work=$new_tmp_dir
wfile() { mktemp "$work/out.XXXXXX"; }  # a fresh output file (a counter would be lost in $(...))

# ---------------------------------------------------------------- disk gate

gate() {  # gate <GiB needed> [path: default $HOME; the nearest existing ancestor is measured]
  local needed=$1 path=${2:-$HOME} free_kb free
  while [ ! -e "$path" ] && [ "$path" != / ] && [ "$path" != . ]; do
    path=$(dirname "$path")
  done
  echo "==> df -h $path"
  df -h "$path"
  free_kb=$(df -Pk "$path" | awk 'NR == 2 { print $4 }')
  case "$free_kb" in '' | *[!0-9]*) echo "pipeline-check: cannot read the free space of $path" >&2; exit 1 ;; esac
  free=$((free_kb / 1024 / 1024))
  if [ "$free" -lt "$needed" ]; then
    echo "pipeline-check: only $free GiB free on $path, this step needs $needed GiB; free space first (docs/specs/WB-004-tasks.md 1.1)" >&2
    exit 1
  fi
}

# ---------------------------------------------------------------- scratch copy of the tree

scratch_dir=""
scratch_reason=""
make_scratch() {  # sets scratch_dir; returns 1 (with scratch_reason) on failure
  [ -z "$scratch_dir" ] || return 0
  [ -z "$scratch_reason" ] || return 1
  if ! git -C "$root" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    scratch_reason="$root is not a git work tree (the scratch copy is made with git ls-files)"
    return 1
  fi
  new_tmp || { scratch_reason="cannot create a scratch directory under $tmp_base"; return 1; }
  local d=$new_tmp_dir f n=0
  while IFS= read -r -d '' f; do
    case "$f" in
      .env.example) ;;
      .env | .env.* | secrets | secrets/* | target | target/* | node_modules | */node_modules/*) continue ;;
    esac
    [ -f "$root/$f" ] || [ -L "$root/$f" ] || continue
    mkdir -p "$d/$(dirname "$f")"
    cp -pP "$root/$f" "$d/$f"
    n=$((n + 1))
  done < <(git -C "$root" ls-files -z --cached --others --exclude-standard)
  if [ "$n" -eq 0 ] || [ ! -f "$d/Cargo.toml" ]; then
    scratch_reason="the scratch copy is empty or has no Cargo.toml"
    return 1
  fi
  scratch_dir=$d
}
in_scratch() { ( cd "$scratch_dir" && "$@" ); }

mini_dir=""
mini_root() {  # a fixture root holding only scripts/gen-secrets.sh (the generator finds its root from its own path)
  new_tmp || return 1
  mini_dir=$new_tmp_dir
  mkdir "$mini_dir/scripts"
  cp -p "$scratch_dir/scripts/gen-secrets.sh" "$mini_dir/scripts/gen-secrets.sh"
}

# ---------------------------------------------------------------- self-test helpers

st_msg=""
st_reset() { st_msg=""; }
st_ok() { "$@" >/dev/null 2>&1 || st_msg="${st_msg:+$st_msg; }good fixture rejected: $*"; }
# A bad fixture that is not there would be "refused" for the wrong reason: a file of $fx/ that does not exist FAILS the
# self-test, unless its name says on purpose that it is missing (nosuch, no-such).
st_bad() {
  local a
  for a in "$@"; do
    case "$a" in
      *nosuch* | *no-such*) ;;
      "$fx"/*) [ -e "$a" ] || { st_msg="${st_msg:+$st_msg; }bad fixture missing: $a"; return 0; } ;;
    esac
  done
  if "$@" >/dev/null 2>&1; then st_msg="${st_msg:+$st_msg; }bad fixture accepted: $*"; fi
}
# crit <id> <case> <checker> <args...>: PASS only if the self-test held and the checker accepts the real input
crit() {
  local id=$1 cs=$2
  shift 2
  reason=""
  if [ -n "$st_msg" ]; then
    bad "$id" "checker self-test failed: $st_msg" "$cs"
  elif "$@"; then
    ok "$id" "$cs"
  else
    bad "$id" "$reason" "$cs"
  fi
}

# ---------------------------------------------------------------- pure checkers (each sets $reason, returns 1 on failure)

chk_file() { [ -f "$1" ] || { reason="$1 not found"; return 1; }; }

# 4A-19, Dockerfile half: every FROM that is not an earlier stage carries tag@sha256:<64 hex>
dockerfile_externals() {
  awk '
    toupper($1) == "FROM" {
      i = 2
      while ($i ~ /^--/) i++
      img = $i
      if (img != "scratch" && !(tolower(img) in stage)) print img
      if (toupper($(i + 1)) == "AS") stage[tolower($(i + 2))] = 1
    }' "$1"
}
image_pinned() {  # image_pinned <ref>
  grep -Eq ':[^@]+@sha256:[0-9a-f]{64}$' <<<"$1" && ! grep -Eq ':latest@' <<<"$1"
}
chk_images_dockerfile() {
  chk_file "$1" || return 1
  local img n=0 list
  list=$(dockerfile_externals "$1")
  while IFS= read -r img; do
    [ -n "$img" ] || continue
    n=$((n + 1))
    image_pinned "$img" || { reason="Dockerfile FROM $img has no version tag with a sha256 digest"; return 1; }
  done <<EOF
$list
EOF
  [ "$n" -ge 1 ] || { reason="no external FROM found in $1"; return 1; }
}
chk_images_compose() {  # a rendered compose JSON
  local img n=0 list
  list=$(jq -r '([.services[] | select(.build == null) | (.image // "")] - [.services[] | select(.build != null) | (.image // "")])[]' "$1" 2>/dev/null) \
    || { reason="cannot read services of $1"; return 1; }
  while IFS= read -r img; do
    [ -n "$img" ] || continue
    n=$((n + 1))
    image_pinned "$img" || { reason="compose image $img has no version tag with a sha256 digest"; return 1; }
  done <<EOF
$list
EOF
  [ "$n" -ge 1 ] || { reason="no external image found in the rendered compose file"; return 1; }
}

# 4A-20: the last USER of the last stage is a numeric uid other than 0
chk_user() {
  chk_file "$1" || return 1
  local u uid
  u=$(awk 'toupper($1) == "FROM" { last = "" } toupper($1) == "USER" { last = $2 } END { print last }' "$1")
  [ -n "$u" ] || { reason="the final stage of $1 has no USER (it would run as root)"; return 1; }
  grep -Eq '^[0-9]+(:[0-9]+)?$' <<<"$u" || { reason="last USER is '$u', not a numeric uid"; return 1; }
  uid=${u%%:*}
  [ $((10#$uid)) -ne 0 ] || { reason="last USER is root (uid 0)"; return 1; }
}

# 4A-21: the wb-server health check of a rendered compose JSON
chk_healthcheck() {
  local t host
  t=$(jq -r '.services["wb-server"].healthcheck.test // empty | join(" ")' "$1" 2>/dev/null) || { reason="cannot read $1"; return 1; }
  [ -n "$t" ] || { reason="service wb-server has no healthcheck"; return 1; }
  case "$t" in *' /readyz '*) ;; *) reason="health check does not request /readyz"; return 1 ;; esac
  case "$t" in */dev/tcp/127.0.0.1/8080*) ;; *) reason="health check does not connect to 127.0.0.1:8080"; return 1 ;; esac
  host=$(printf '%s' "$t" | sed -n 's/.*Host: \([^\\ ]*\).*/\1/p')
  [ "$host" = "127.0.0.1:8080" ] || { reason="health check Host is '$host', not 127.0.0.1:8080"; return 1; }
}

# 4A-22: .dockerignore, patterns evaluated in order, last match wins
di_excluded() {  # di_excluded <file> <path>: 0 if the path (or an ancestor directory) is excluded
  local line pat neg res=1 p=$2 cand rest
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in '' | '#'*) continue ;; esac
    neg=0
    pat=$line
    case "$pat" in '!'*) neg=1; pat=${pat#!} ;; esac
    pat=${pat#/}
    pat=${pat%/}
    cand=""
    rest=$p
    while :; do
      cand=${cand:+$cand/}${rest%%/*}
      # shellcheck disable=SC2254  # the pattern is meant to be a glob
      case "$cand" in
        $pat) res=$neg; break ;;
      esac
      case "$pat" in
        '**/'*)
          # shellcheck disable=SC2254
          case "$cand" in ${pat#'**/'}) res=$neg; break ;; esac
          ;;
      esac
      case "$rest" in */*) rest=${rest#*/} ;; *) break ;; esac
    done
  done <"$1"
  [ "$res" -eq 0 ]
}
# a re-include line (`!pattern`) can open a hole in an exclude above it; only the .env.example ones are allowed (security review L-3)
di_bang_ok() {  # di_bang_ok <file>: sets reason, returns 1 on any other `!` line
  local l
  l=$({ grep -E '^[[:space:]]*!' "$1" | grep -vxE '!(\*\*/)?\.env\.example' | head -n 1; } || true)
  [ -z "$l" ] || { reason=".dockerignore re-includes a path with '$l'; only !**/.env.example and !.env.example are allowed"; return 1; }
}
chk_dockerignore() {
  chk_file "$1" || return 1
  di_bang_ok "$1" || return 1
  local p
  for p in .git target secrets .env apps/web/.env.local apps/web/.env.production apps/web/secrets/wb_app_password; do
    di_excluded "$1" "$p" || { reason=".dockerignore does not exclude $p"; return 1; }
  done
  ! di_excluded "$1" .env.example || { reason=".dockerignore excludes .env.example"; return 1; }
}

# 4A-24: published ports of a rendered compose JSON (8A-28 adds the node port 8443 to the 8080 of WB-004)
chk_ports() {
  local got
  jq -e '.services | type == "object" and length > 0' "$1" >/dev/null 2>&1 || { reason="$1 has no services"; return 1; }
  got=$(jq -c '[.services | to_entries[] | .key as $s | (.value.ports // [])[] | {s: $s, ip: (.host_ip // ""), t: (.target | tostring)}] | sort_by(.t)' "$1") \
    || { reason="cannot read ports of $1"; return 1; }
  [ "$got" = '[{"s":"wb-server","ip":"127.0.0.1","t":"8080"},{"s":"wb-server","ip":"127.0.0.1","t":"8443"}]' ] \
    || { reason="published ports are $got; expected exactly containers 8080 (web and API) and 8443 (node channel, WB-008) of wb-server, both on 127.0.0.1"; return 1; }
  jq -e '[.services[] | select(.network_mode == "host")] | length == 0' "$1" >/dev/null 2>&1 \
    || { reason="a service uses network_mode: host"; return 1; }
}

# 4A-25: secret mounts of a rendered compose JSON
chk_secret_mounts() {
  jq -e '.services | type == "object" and length > 0' "$1" >/dev/null 2>&1 || { reason="$1 has no services"; return 1; }
  jq -e '([.secrets | keys[]] | sort) == ["wb_app_password","wb_database_url","wb_master_key","wb_owner_password","wb_pg_superuser_password"]' "$1" >/dev/null 2>&1 \
    || { reason="top-level secrets are not exactly the five (the three of contract 2.4, wb_master_key and wb_database_url of WB-008)"; return 1; }
  jq -e '[.services | to_entries[] | select((.value.secrets // []) | any(.source == "wb_owner_password")) | .key] | sort == ["postgres","wb-migrate"]' "$1" >/dev/null 2>&1 \
    || { reason="wb_owner_password is not mounted in exactly postgres and wb-migrate"; return 1; }
  jq -e '[.services["wb-server"].secrets[]?.source] | sort == ["wb_database_url","wb_master_key"]' "$1" >/dev/null 2>&1 \
    || { reason="wb-server does not mount exactly wb_database_url and wb_master_key"; return 1; }
  jq -e '[.services | to_entries[] | select((.value.secrets // []) | any(.source == "wb_database_url")) | .key] == ["wb-server"]' "$1" >/dev/null 2>&1 \
    || { reason="wb_database_url is not mounted in wb-server only"; return 1; }
  jq -e '[.services | to_entries[] | select((.value.secrets // []) | any(.source == "wb_app_password")) | .key] == ["postgres"]' "$1" >/dev/null 2>&1 \
    || { reason="wb_app_password is not mounted in postgres only (wb-server reads wb_database_url instead)"; return 1; }
  jq -e '.services["wb-server"].environment.WB_DATABASE_URL_FILE == "/run/secrets/wb_database_url"' "$1" >/dev/null 2>&1 \
    || { reason="wb-server does not get WB_DATABASE_URL_FILE=/run/secrets/wb_database_url"; return 1; }
  jq -e '[.services | to_entries[] | select((.value.secrets // []) | any(.source == "wb_master_key")) | .key] == ["wb-server"]' "$1" >/dev/null 2>&1 \
    || { reason="wb_master_key is not mounted in wb-server only"; return 1; }
  jq -e '[.services[] | (.environment // {}) | keys[] | select(test("DATABASE_URL$"))] | length == 0' "$1" >/dev/null 2>&1 \
    || { reason="a service has an environment key ending in DATABASE_URL"; return 1; }
  jq -e '[.services[] | (.environment // {}) | to_entries[] | select(.value | tostring | test("postgres(ql)?://"))] | length == 0' "$1" >/dev/null 2>&1 \
    || { reason="a service has a database URL in its environment"; return 1; }
}

# 4A-26: depends_on of wb-server
chk_depends() {
  jq -e '.services["wb-server"].depends_on as $d | $d["wb-migrate"].condition == "service_completed_successfully" and $d["postgres"].condition == "service_healthy"' "$1" >/dev/null 2>&1 \
    || { reason="wb-server must depend on wb-migrate (service_completed_successfully) and postgres (service_healthy)"; return 1; }
}

# 4A-33 (SEC M-1): wb-server and wb-migrate drop every capability, forbid new privileges and have a read-only root
chk_hardening() {
  local svc
  jq -e '.services | type == "object" and length > 0' "$1" >/dev/null 2>&1 || { reason="$1 has no services"; return 1; }
  for svc in wb-server wb-migrate; do
    jq -e --arg s "$svc" '.services[$s] as $v | $v != null
      and ((($v.security_opt // []) | index("no-new-privileges:true")) != null)
      and ((($v.cap_drop // []) | index("ALL")) != null)
      and (($v.cap_add // []) | length == 0)
      and (($v.privileged // false) == false)
      and ($v.read_only == true)' "$1" >/dev/null 2>&1 \
      || { reason="service $svc lacks security_opt no-new-privileges:true, cap_drop ALL or read_only: true (or adds capabilities or is privileged)"; return 1; }
  done
}

# 4A-13, 4A-32: the run: lines of one job of a workflow (block scalars included, comments dropped)
job_runs() {
  awk -v job="$2" '
    /^jobs:[[:space:]]*$/ { injobs = 1; next }
    injobs && /^[^[:space:]#]/ { injobs = 0 }
    !injobs { next }
    /^  [A-Za-z0-9_-]+:[[:space:]]*(#.*)?$/ { cur = $1; sub(/:$/, "", cur); inrun = 0; next }
    cur != job { next }
    {
      if (inrun) {
        match($0, /^ */)
        ind = RLENGTH
        if ($0 ~ /^[[:space:]]*$/ || ind > runind) {
          l = $0
          sub(/^ +/, "", l)
          if (l !~ /^#/) print l
          next
        }
        inrun = 0
      }
      if (match($0, /^ *(- +)?run:[ ]*/)) {
        pre = substr($0, 1, RLENGTH)
        rest = substr($0, RLENGTH + 1)
        k = pre
        sub(/run:[ ]*$/, "", k)
        runind = length(k)
        if (rest ~ /^[|>][-+0-9]*[ ]*(#.*)?$/) inrun = 1
        else if (rest !~ /^#/) print rest
      }
    }' "$1"
}
# The call of a script sits at the start of a command: the start of a line, after && || ; or ( , or as the first
# word of a quoted bash -c '...' string. `echo scripts/check.sh` is not a call.
cmd_start="(^|(&&|[|][|]|;|[(]) *|-c +['\"] *)"
chk_job_calls() {  # chk_job_calls <workflow> <job> <regex of the script path> [start]
  chk_file "$1" || return 1
  local lines before="(^|[^A-Za-z0-9_./-])"
  [ "${4:-}" != start ] || before=$cmd_start
  grep -Eq "^  $2:[[:space:]]*(#.*)?\$" "$1" || { reason="job $2 not found in $1"; return 1; }
  lines=$(job_runs "$1" "$2")
  [ -n "$lines" ] || { reason="job $2 has no run: lines"; return 1; }
  grep -Eq "$before$3([^A-Za-z0-9_.-]|\$)" <<<"$lines" \
    || { reason="no run: line of job $2 calls $3${4:+ at the start of a command}"; return 1; }
}
chk_job_calls_only() {  # as chk_job_calls, and the job copies no step of scripts/check.sh
  chk_job_calls "$1" "$2" "$3" start || return 1
  if grep -Eq 'cargo[[:space:]]+(fmt|clippy|test|check)([^A-Za-z-]|$)' <<<"$(job_runs "$1" "$2")"; then
    reason="job $2 runs a cargo gate itself instead of only calling $3"
    return 1
  fi
}

# WB-008 B-04 (design review of 2026-12-23): the linux job calls scripts/root-refusal-check.sh at the start of a command, in a
# run: line that comes after the call of scripts/check.sh, and that script holds no build tool call, credential, data store
# variable or privilege escalation (a word list; the script keeps its comments free of these words too)
chk_root_refusal() {  # chk_root_refusal <workflow> <script>
  chk_job_calls "$1" linux 'scripts/root-refusal-check\.sh' start || return 1
  local lines n_check n_root bad
  lines=$(job_runs "$1" linux)
  n_check=$(grep -nE "${cmd_start}scripts/check\.sh|bash -c .*scripts/check\.sh" <<<"$lines" | head -n 1 | cut -d: -f1 || true)
  n_root=$(grep -nE "${cmd_start}scripts/root-refusal-check\.sh" <<<"$lines" | head -n 1 | cut -d: -f1 || true)
  { [ -n "$n_check" ] && [ -n "$n_root" ] && [ "$n_root" -gt "$n_check" ]; } \
    || { reason="the call of scripts/root-refusal-check.sh does not come after the call of scripts/check.sh in job linux"; return 1; }
  [ -f "$2" ] || { reason="$2 not found"; return 1; }
  bad=$(grep -noiE 'cargo|rustc|secret|password|database|WB_TEST_|PGPASS|sudo|doas' "$2" | head -n 1 || true)
  [ -z "$bad" ] || { reason="$2 holds a word that the design review forbids (line:word $bad)"; return 1; }
}

# ---- WB-009 part A (docs/specs/WB-009-tasks.md 2.2, 2.3; criteria 9A-10 and the guard of the service jobs)

# job_block <workflow> <job>: the raw lines of one job
job_block() {
  awk -v job="$2" '
    /^jobs:[[:space:]]*$/ { injobs = 1; next }
    injobs && /^[^[:space:]#]/ { injobs = 0 }
    !injobs { next }
    /^  [A-Za-z0-9_-]+:[[:space:]]*(#.*)?$/ { cur = $1; sub(/:$/, "", cur); next }
    cur == job { print }' "$1"
}

# A service job calls only scripts/service-check.sh <os> (at the start of a command, no cargo gate of its own), on the
# hosted runner of its OS, without a container, with the guard variable in its own env, a 60 minute limit, no secret,
# and no sudo in its run: lines (sudo belongs to the script and the README)
chk_service_job() {  # chk_service_job <workflow> <job> <os> <runs-on>
  chk_hosted_job "$1" "$2" "scripts/service-check\\.sh +$3" "$4"
}
# The job sandbox-linux (WB-010 part C) is the same shape and calls scripts/sandbox-check.sh with no argument: the
# full run of the 21 keys, never one named test (that is a measurement and proves no key).
chk_sandbox_job() {  # chk_sandbox_job <workflow> <job>
  chk_hosted_job "$1" "$2" 'scripts/sandbox-check\.sh' ubuntu-24.04 || return 1
  grep -Eq '^scripts/sandbox-check\.sh[[:space:]]*$' <<<"$(job_runs "$1" "$2")" \
    || { reason="job $2 does not call scripts/sandbox-check.sh with no argument"; return 1; }
  # one more step, by its whole text, after the full run (12E-20, WB-012 3.4); chk_hosted_job above has refused any other call
  chk_proof_step "$1" "$2"
}
# The job sandbox-container (WB-010 part D, task D-08) is the same shape and calls scripts/container-check.sh with no argument.
chk_container_job() {  # chk_container_job <workflow> <job>
  chk_hosted_job "$1" "$2" 'scripts/container-check\.sh' ubuntu-24.04 || return 1
  grep -Eq '^scripts/container-check\.sh[[:space:]]*$' <<<"$(job_runs "$1" "$2")" \
    || { reason="job $2 does not call scripts/container-check.sh with no argument"; return 1; }
}
# The Debian digest of the worker image (deploy/worker-image/Containerfile) is the one of the Dockerfile (WB-010 part D 1.7):
# one digest in the Dockerfile (both of its FROM lines), the same in the recipe. Bumped together (deploy/README.md, "Pin bumps").
chk_debian_digest() {  # chk_debian_digest <Dockerfile> <Containerfile>
  chk_file "$1" || return 1
  chk_file "$2" || return 1
  local a b
  a=$(grep -oE '^FROM debian:trixie-slim@sha256:[0-9a-f]{64}' "$1" | sed 's/.*@//' | sort -u)
  b=$(grep -oE '^FROM debian:trixie-slim@sha256:[0-9a-f]{64}' "$2" | sed 's/.*@//' | sort -u)
  [ -n "$a" ] && [ "$(wc -l <<<"$a" | tr -d ' ')" -eq 1 ] || { reason="$1 does not have exactly one Debian digest"; return 1; }
  [ -n "$b" ] && [ "$(wc -l <<<"$b" | tr -d ' ')" -eq 1 ] || { reason="$2 does not have exactly one Debian digest"; return 1; }
  [ "$a" = "$b" ] || { reason="the Debian digest of $2 ($b) is not the one of $1 ($a)"; return 1; }
}
chk_hosted_job() {  # chk_hosted_job <workflow> <job> <regex of the call> <runs-on>
  chk_job_calls_only "$1" "$2" "$3" || return 1
  local blk
  blk=$(job_block "$1" "$2")
  grep -Eq "^    runs-on: $4[[:space:]]*(#.*)?\$" <<<"$blk" || { reason="job $2 does not run on $4"; return 1; }
  grep -Eq '^    timeout-minutes: 60[[:space:]]*(#.*)?$' <<<"$blk" || { reason="job $2 has no timeout-minutes: 60"; return 1; }
  grep -Eq '^      WB_SERVICE_TESTS: "1"[[:space:]]*(#.*)?$' <<<"$blk" || { reason="job $2 does not set WB_SERVICE_TESTS: \"1\" in its env"; return 1; }
  ! grep -Eq '^    (container|services|permissions):' <<<"$blk" || { reason="job $2 has a container, services or permissions"; return 1; }
  ! grep -Eq 'secrets\.' <<<"$blk" || { reason="job $2 uses a secret"; return 1; }
  ! grep -Eq '(^|[^A-Za-z0-9_-])sudo([^A-Za-z0-9_-]|$)' <<<"$(job_runs "$1" "$2")" || { reason="job $2 runs sudo itself; only the script it calls does"; return 1; }
}

# WB_SERVICE_TESTS occurs (outside comments) only in the env of the two service jobs and of sandbox-linux (WB-010 part C), in
# no other job, no top-level env and no other workflow.
chk_service_var() {  # chk_service_var <workflow>
  chk_file "$1" || return 1
  local hits
  hits=$(awk '
    /^jobs:[[:space:]]*$/ { injobs = 1; next }
    injobs && /^[^[:space:]#]/ { injobs = 0; cur = "" }
    injobs && /^  [A-Za-z0-9_-]+:[[:space:]]*(#.*)?$/ { cur = $1; sub(/:$/, "", cur); next }
    /^[[:space:]]*#/ { next }
    /WB_SERVICE_TESTS/ {
      ok = injobs && (cur == "service-linux" || cur == "service-macos" || cur == "sandbox-linux" || cur == "sandbox-container")
      if (!ok) print NR ":" (injobs ? cur : "top level")
    }' "$1")
  [ -z "$hits" ] || { reason="WB_SERVICE_TESTS outside the two service jobs of $1 (line:job $(tr '\n' ' ' <<<"$hits"))"; return 1; }
}

# The guard of service-check.sh is the first statement after `set -euo pipefail`, and one `if` line holds all three
# conditions, the last of which no variable can fake (the user is runner); the statement ends in `exit 1`.
# sandbox-check.sh and container-check.sh have chk_guard_exact below.
chk_guard() {  # chk_guard <script>
  chk_file "$1" || return 1
  local first stmt c
  first=$(awk 'f && !/^[[:space:]]*(#|$)/ { print; exit } /^set -euo pipefail[[:space:]]*$/ { f = 1 }' "$1")
  [ -n "$first" ] || { reason="$1 has no statement after set -euo pipefail"; return 1; }
  grep -q '^if ' <<<"$first" || { reason="the first statement of $1 is not the guard (an if): $first"; return 1; }
  # shellcheck disable=SC2016  # text of the guard, not expansions
  for c in '"${WB_SERVICE_TESTS:-}" != 1' '"${RUNNER_ENVIRONMENT:-}" != github-hosted' '"$(id -un)" != runner'; do
    grep -qF -- "$c" <<<"$first" || { reason="the guard of $1 lacks the condition $c"; return 1; }
  done
  if ! grep -q ' || ' <<<"$first" || grep -q ' && ' <<<"$first"; then
    reason="the conditions of the guard of $1 are not joined by ||"
    return 1
  fi
  stmt=$(awk 'f && /^if / { p = 1 } p { print } p && /^fi$/ { exit } /^set -euo pipefail[[:space:]]*$/ { f = 1 }' "$1")
  grep -qx '  exit 1' <<<"$stmt" || { reason="the guard of $1 does not end in exit 1"; return 1; }
}

# WB-012 T13a (docs/specs/WB-012-tasks-2.md 3.4): the guard of sandbox-check.sh and container-check.sh is ONE exact line:
# the hosted condition, then (&&) the option, Linux and not root. The whole line is compared, not parts of it. It is still
# the first statement after `set -euo pipefail`, and its statement ends in `exit 1` as the last line before `fi`.
# shellcheck disable=SC2016  # text of the guard, not expansions
guard_exact='if { [ "${WB_SERVICE_TESTS:-}" != 1 ] || [ "${RUNNER_ENVIRONMENT:-}" != github-hosted ] || [ "$(id -un)" != runner ]; } && { [ "${WB_SANDBOX_CHECK_MACHINE:-}" != this-machine-may-be-changed ] || [ "$(uname -s)" != Linux ] || ! [ "$(id -u)" -gt 0 ]; }; then'
chk_guard_exact() {  # chk_guard_exact <script>
  chk_file "$1" || return 1
  local first stmt last
  first=$(awk 'f && !/^[[:space:]]*(#|$)/ { print; exit } /^set -euo pipefail[[:space:]]*$/ { f = 1 }' "$1")
  [ -n "$first" ] || { reason="$1 has no statement after set -euo pipefail"; return 1; }
  [ "$first" = "$guard_exact" ] || { reason="the first statement of $1 is not the exact guard line of WB-012 3.4: $first"; return 1; }
  stmt=$(awk 'f && /^if / { p = 1 } p { print } p && /^fi$/ { exit } /^set -euo pipefail[[:space:]]*$/ { f = 1 }' "$1")
  last=$(tail -n 2 <<<"$stmt" | head -n 1)
  [ "$last" = '  exit 1' ] && [ "$(tail -n 1 <<<"$stmt")" = 'fi' ] || { reason="the guard of $1 does not end in exit 1"; return 1; }
}

# The function that asks for the unit wb-daemon is the same text in both scripts (a fix in one must not miss the other).
unit_function() {  # unit_function <script>: the lines of wb_daemon_refusals
  awk '/^wb_daemon_refusals\(\) \{/ { p = 1 } p { print } p && /^}/ { exit }' "$1"
}
chk_unit_function() {  # chk_unit_function <sandbox-check.sh> <container-check.sh>
  chk_file "$1" || return 1
  chk_file "$2" || return 1
  local a b
  a=$(unit_function "$1")
  b=$(unit_function "$2")
  [ -n "$a" ] || { reason="$1 has no function wb_daemon_refusals"; return 1; }
  [ "$a" = "$b" ] || { reason="wb_daemon_refusals differs between $1 and $2"; return 1; }
  # shellcheck disable=SC2016  # text of the function, not expansions
  grep -qF 'systemctl "$scope" show -p LoadState,ActiveState,UnitFileState wb-daemon' <<<"$a" || { reason="wb_daemon_refusals does not ask for the three properties"; return 1; }
  grep -qF -- '--global is-enabled wb-daemon' <<<"$a" || { reason="wb_daemon_refusals does not ask --global is-enabled"; return 1; }
}

# WB-012 T15 (docs/specs/WB-012-tasks-2.md): a key list of a hosted job. The whole line of the list is compared (a key left in a
# comment does not count), a fragment that counts or uses the list must stand in the script, and every key has exactly one
# test in the test file (a key without a test is refused, a test without a key is not this check's task).
key_tests() {  # key_tests <tests file> <prefix>: how many functions of the file start with the prefix
  awk -v p="$2" '/^(async )?fn / { n = $0; sub(/^(async )?fn /, "", n); sub(/\(.*/, "", n); if (index(n, p) == 1) c++ } END { print c + 0 }' "$1"
}
chk_key_list() {  # chk_key_list <script> <tests file> <list line> <fragment> <prefix>...
  chk_file "$1" || return 1
  chk_file "$2" || return 1
  local script=$1 tests=$2 line=$3 frag=$4 k f code
  shift 4
  [ "$(grep -cxF -- "$line" "$script" || true)" -eq 1 ] || { reason="$script lacks the exact line: $line"; return 1; }
  # the fragment is one text or several lines; every line must stand in the script
  # (a line that starts with # is a comment: a fragment found only there does not count)
  code=$(grep -v '^[[:space:]]*#' "$script" || true)
  while IFS= read -r f; do
    grep -qF -- "$f" <<<"$code" || { reason="$script lacks: $f"; return 1; }
  done <<<"$frag"
  for k in "$@"; do
    [ "$(key_tests "$tests" "$k")" -eq 1 ] || { reason="$tests has not exactly 1 test that starts with $k"; return 1; }
  done
}
# WB-012 T19: the key of part C in check.sh (group 12C). The entry stands on a line of its own and is no comment, the awk pattern
# that collects the names reads the letter c, the summary prints 12C-52 as partial and the rest of part C as NOT RUN, and the
# test file has at least as many tests as the minimum of the entry.
chk_check_sh_12c() {  # chk_check_sh_12c <check.sh> <tests file> <prefix> <minimum>
  chk_file "$1" || return 1
  chk_file "$2" || return 1
  local code n
  code=$(grep -v '^[[:space:]]*#' "$1" || true)
  [ "$(grep -cxF -- "expected+=(\"12C-52a-event-part=$3:$4\")" <<<"$code" || true)" -eq 1 ] || { reason="$1 lacks the line expected+=(\"12C-52a-event-part=$3:$4\")"; return 1; }
  # the key is counted once: no second entry (in any form, e.g. without a minimum) may count the same tests as a criterion
  [ "$(grep -v '^[[:space:]]*print ' <<<"$code" | grep -cF -- "$3" || true)" -eq 1 ] || { reason="$1 names $3 in more than one line outside the printed lines"; return 1; }
  grep -qF -- 'match(n, /^t1[12][abce][0-9][0-9][a-z]?_/)' <<<"$code" || { reason="$1: the awk pattern does not read the letter c of t12c..."; return 1; }
  grep -qF -- 'print "    12C-52: PARTIAL: only its event half (a)' <<<"$code" || { reason="$1 does not print 12C-52 as partial"; return 1; }
  grep -qF -- 'print "    12C-01 to 12C-51 and 11E-21: NOT RUN:' <<<"$code" || { reason="$1 does not print the rest of part C as NOT RUN"; return 1; }
  n=$(key_tests "$2" "$3")
  [ "$n" -ge "$4" ] || { reason="$2 has $n tests that start with $3, the minimum is $4"; return 1; }
}

# The ONE hosted proof step of 12E-20 (3.4), by its whole text, as it stands in ci.yml (6 spaces of indent). It is the last step of
# sandbox-linux, after the full run. Only here (and in no other file below .github/) the variable of the option is named. The
# step has no `sudo` and no cargo gate (chk_hosted_job refuses both).
proof_step_text() {
  cat <<'STEP'
      - name: Prove the option of the sandbox scripts (12E-20)
        run: |
          # RUNNER_ENVIRONMENT is removed in every call, so only the option can admit a script. Without it, and with a wrong
          # value, both scripts must refuse with exit 1 and install nothing. With it, one named test of sandbox-check.sh passes
          # and the trap leaves neither program in /usr/local/bin.
          sum() { cksum /usr/local/bin/wb-daemon /usr/local/bin/wb-worker 2>&1; }
          refused() {
            local rc=0 out
            out=$("$@" 2>&1) || rc=$?
            printf '%s\n' "$out"
            [ "$rc" -eq 1 ] && grep -q 'refusing to run' <<<"$out"
          }
          before=$(sum)
          for s in sandbox-check container-check; do
            refused env -u RUNNER_ENVIRONMENT "scripts/$s.sh" || { echo "$s did not refuse without the option"; exit 1; }
            refused env -u RUNNER_ENVIRONMENT WB_SANDBOX_CHECK_MACHINE=this-machine-may-be-changed-too "scripts/$s.sh" \
              || { echo "$s did not refuse a wrong value"; exit 1; }
          done
          [ "$(sum)" = "$before" ] || { echo "a refused script changed /usr/local/bin"; exit 1; }
          env -u RUNNER_ENVIRONMENT WB_SANDBOX_CHECK_MACHINE=this-machine-may-be-changed scripts/sandbox-check.sh proc_visibility
          if [ -e /usr/local/bin/wb-daemon ] || [ -e /usr/local/bin/wb-worker ]; then
            echo "a program of the test build is still in /usr/local/bin"
            exit 1
          fi
STEP
}
machine_var=WB_SANDBOX_CHECK_MACHINE
# chk_proof_step <workflow> <job>: the step is the last one of the job, once, by its whole text, right after the call of the full run.
chk_proof_step() {
  chk_file "$1" || return 1
  local want got k name prev
  want=$(proof_step_text)
  k=$(wc -l <<<"$want" | tr -d ' ')
  name=$(head -n 1 <<<"$want")
  # blank lines and comments of the job level (indent 3 or less) are left out; the comments inside the step stay
  got=$(job_block "$1" "$2" | awk '!/^[[:space:]]*$/ && !/^ {0,3}#/')
  [ "$(grep -cxF -- "$name" <<<"$got")" -eq 1 ] || { reason="job $2 does not hold the proof step of 12E-20 exactly once"; return 1; }
  [ "$(tail -n "$k" <<<"$got")" = "$want" ] || { reason="the proof step of 12E-20 in job $2 is not the last step, or differs from its text"; return 1; }
  prev=$(tail -n "$((k + 1))" <<<"$got" | head -n 1)
  grep -Eq 'run: scripts/sandbox-check\.sh[[:space:]]*$' <<<"$prev" || { reason="the proof step of 12E-20 does not follow the call of the full run in job $2"; return 1; }
}
# chk_machine_var <the workflow with the proof step> [other files below .github/]: the name of the variable stands in the
# proof step and nowhere else, in no comment either; every other file names it zero times.
chk_machine_var() {
  chk_file "$1" || return 1
  local n_step n_file f
  n_step=$(proof_step_text | grep -cF -- "$machine_var" || true)
  n_file=$(grep -cF -- "$machine_var" "$1" || true)
  [ "$n_file" -eq "$n_step" ] || { reason="$1 names $machine_var on $n_file lines, the proof step has $n_step"; return 1; }
  shift
  for f in "$@"; do
    [ -f "$f" ] || continue
    if grep -qF -- "$machine_var" "$f"; then reason="$f names $machine_var"; return 1; fi
  done
}
chk_machine_var_tree() {  # chk_machine_var_tree <workflow with the proof step>: every other file below .github/
  local f others=()
  while IFS= read -r f; do others+=("$f"); done < <(find "$root/.github" -type f ! -path "$1" | sort)
  chk_machine_var "$1" ${others[@]+"${others[@]}"}
}
# mutate_guard <script> <out> <from> <to>: copy of the script with the first literal <from> of the guard line replaced.
mutate_guard() {
  awk -v from="$3" -v to="$4" '!d && index($0, "if { ") == 1 { i = index($0, from); if (i) { $0 = substr($0, 1, i - 1) to substr($0, i + length(from)); d = 1 } } { print }' "$1" >"$2"
}

# The three scripts that search or compare test-only texts read the one list of scripts/switch-texts.sh (WB-010 part C),
# and use both of its functions: the texts that must be absent and the controls that must be found.
chk_switch_texts() {  # chk_switch_texts <script>
  chk_file "$1" || return 1
  grep -qE '^[[:space:]]*\. scripts/switch-texts\.sh$' "$1" || { reason="$1 does not source scripts/switch-texts.sh"; return 1; }
  grep -q 'switch_texts ' "$1" || { reason="$1 does not use switch_texts"; return 1; }
  if [ "$(basename "$1")" != sandbox-check.sh ]; then
    grep -q 'switch_controls ' "$1" || { reason="$1 does not use switch_controls (a search with no control proves nothing)"; return 1; }
  fi
}

# scripts/check.sh splits the tests of wb-worker (WB-010 part C): the plain workspace run leaves wb-worker out and runs its
# unit tests and tests/version.rs; the tests that start the worker run once with the feature failpoints; the feature is
# never switched on for the workspace; and the count of "no test lost" stays.
chk_worker_split() {  # chk_worker_split <check.sh>
  chk_file "$1" || return 1
  local need
  for need in 'cargo test --workspace --exclude wb-worker --no-fail-fast' \
    "cargo test -p wb-worker --features failpoints --no-fail-fast --test '*'" \
    'cargo test -p wb-worker --no-fail-fast --bins --test version' 'no test of wb-worker lost'; do
    grep -qF -- "$need" "$1" || { reason="$1 lacks: $need"; return 1; }
  done
  ! grep -Eq 'cargo (test|build|clippy)[^|#]*--workspace[^|#]*--features' "$1" || { reason="$1 switches a feature on for the whole workspace"; return 1; }
}

# 5A-64 (WB-005): check-web.sh, the web half of check.sh, scans the e2e output after the run also when the run failed,
# and a failed run or scan stays a failure. The block from the rm before the e2e run to its closing fi is compared with
# these exact lines (comments and empty lines ignored): a change to it is made here too.
e2e_scan_expected() {
  cat <<'EOF'
rm -f target/e2e/{seeds.txt,db.sql,report.json}
e2e_rc=0
npm run test:e2e || e2e_rc=$?
case "$e2e_rc" in 130 | 143) exit "$e2e_rc" ;; esac
step "e2e output scan (5A-64)"
missing=""
for f in seeds.txt db.sql report.json; do [ -s "target/e2e/$f" ] || missing="$missing $f"; done
scan_rc=0
WB_E2E_DIR="$PWD/target/e2e" cargo test -q -p wb-acceptance --test w_e2e_scan -- --ignored || scan_rc=$?
if [ "$e2e_rc" -ne 0 ] || [ "$scan_rc" -ne 0 ]; then
  if [ -n "$missing" ]; then verdict="INCOMPLETE, NOT a pass (missing:$missing; cargo test exit $scan_rc)"
    [ "$scan_rc" -eq 0 ] || verdict="$verdict, a leak may be listed above"
  elif [ "$scan_rc" -ne 0 ]; then verdict="FAILED or incomplete (cargo test exit $scan_rc, see above)"
  else verdict="no recorded seed found; NOT a 5A-64 pass, because a failed run records only part"
  fi
  echo "check-web.sh: web summary (5A-10) NOT RUN" >&2
  echo "check-web.sh: e2e run: exit $e2e_rc" >&2
  echo "check-web.sh: e2e output scan (5A-64): $verdict" >&2
  [ "$scan_rc" -eq 0 ] || exit "$scan_rc"
  exit "$e2e_rc"
fi
EOF
}
chk_e2e_scan() {  # chk_e2e_scan <check-web.sh>
  chk_file "$1" || return 1
  local d
  d=$(diff <(e2e_scan_expected) <(awk '/^rm -f target\/e2e\// { on = 1 } on && !/^[[:space:]]*(#|$)/ { print } on && /^fi$/ { exit }' "$1")) && return 0
  reason="$1: the e2e run and scan block differs from the expected lines (< expected, > found): $(head -n 4 <<<"$d" | tr '\n' ';')"
  return 1
}
# 9A-10: a systemd unit of deploy/service/, compared with the exact set of its lines, as the plist is. Every line that
# is not a comment or empty, with its section, must be in the set, and every line of the set must be there: so a new
# directive of any kind (hardening, an environment, a secret, OOMScoreAdjust, ...) fails, and so does a missing or
# changed one. Only the text of Description= is free. The order of the lines is free.
unit_lines() {  # unit_lines <file>: "[Section]|line" for every setting, sorted
  awk '/^[[:space:]]*(#|$)/ { next } /^\[/ { sec = $0; next } { l = $0; if (l ~ /^Description=/) l = "Description=*"; print sec "|" l }' "$1" | LC_ALL=C sort
}
unit_expected() {  # unit_expected user|system: the lines that the unit must have and no others
  # shellcheck disable=SC2016  # $MAINPID is text for systemd
  {
    printf '%s\n' '[Unit]|Description=*' '[Unit]|StartLimitIntervalSec=0'
    printf '%s\n' '[Service]|Type=exec' '[Service]|Restart=on-failure' '[Service]|RestartSec=10' '[Service]|RestartPreventExitStatus=3 4' \
      '[Service]|UMask=0077' '[Service]|Delegate=yes' '[Service]|KillMode=mixed' '[Service]|TimeoutStopSec=75' \
      '[Service]|ExecReload=/bin/kill -HUP $MAINPID' '[Service]|LimitNOFILE=16384' '[Service]|TasksMax=65536' '[Service]|OOMPolicy=continue'
    if [ "$1" = user ]; then
      printf '%s\n' '[Service]|ExecStart=/usr/local/bin/wb-daemon run' '[Install]|WantedBy=default.target'
    else
      printf '%s\n' '[Service]|User=wb-daemon' '[Service]|Group=wb-daemon' \
        '[Service]|ExecStart=/usr/local/bin/wb-daemon run --data-dir /var/lib/wb-daemon' '[Install]|WantedBy=multi-user.target'
    fi
  } | LC_ALL=C sort
}
chk_unit() {  # chk_unit <file> <user|system>
  chk_file "$1" || return 1
  local got want extra missing
  got=$(unit_lines "$1")
  want=$(unit_expected "$2")
  [ "$got" = "$want" ] && return 0
  extra=$(LC_ALL=C comm -23 <(printf '%s\n' "$got") <(printf '%s\n' "$want") | head -n 3 | tr '\n' ';')
  missing=$(LC_ALL=C comm -13 <(printf '%s\n' "$got") <(printf '%s\n' "$want") | head -n 3 | tr '\n' ';')
  reason="$1 is not the $2 unit of deploy/service (lines not allowed: ${extra:-none} lines missing: ${missing:-none})"
  return 1
}

# 9A-10: the LaunchAgent, as a whole dictionary (no other key, no environment)
chk_plist() {  # chk_plist <file>
  chk_file "$1" || return 1
  have python3 || { reason="python3 not found (it reads the plist)"; return 1; }
  python3 -I - "$1" <<'PY' >/dev/null 2>&1 || { reason="$1 is not exactly the LaunchAgent of deploy/service (label, three arguments, RunAtLoad, KeepAlive SuccessfulExit false, ThrottleInterval 10, Umask 63, ExitTimeOut 75, 16384 open files, one log file in a Logs directory)"; return 1; }
import json, plistlib, sys
d = plistlib.load(open(sys.argv[1], "rb"))
log = "@HOME@/Library/Logs/wb-daemon/wb-daemon.log"
want = {"Label": "wb-daemon", "ProgramArguments": ["/usr/local/bin/wb-daemon", "run", "--launchd"], "RunAtLoad": True,
        "KeepAlive": {"SuccessfulExit": False}, "ThrottleInterval": 10, "Umask": 63,
        "ExitTimeOut": 75, "SoftResourceLimits": {"NumberOfFiles": 16384},
        "StandardErrorPath": log, "StandardOutPath": log}
sys.exit(0 if json.dumps(d, sort_keys=True) == json.dumps(want, sort_keys=True) else 1)
PY
}

# The install commands of the script and the README are the same lines, word for word; the README also holds the start
# commands of the table and the rules of the written steps.
# shellcheck disable=SC2016  # single quotes are intended: these are lines of text, not expansions
service_sync_lines=(
  'sudo install -m 0755 -o root -g root "$WB_DAEMON_BIN" /usr/local/bin/wb-daemon'
  'sudo install -m 0755 -o root -g root "$WB_WORKER_BIN" /usr/local/bin/wb-worker'
  'sudo install -m 0644 -o root -g root deploy/service/wb-daemon.apparmor /etc/apparmor.d/wb-daemon'
  'sudo apparmor_parser -r /etc/apparmor.d/wb-daemon'
  'sudo useradd --system --user-group --home-dir /var/lib/wb-daemon --no-create-home --shell /usr/sbin/nologin wb-daemon'
  'sudo install -d -m 0700 -o wb-daemon -g wb-daemon /var/lib/wb-daemon'
  'sudo install -m 0644 -o root -g root deploy/service/wb-daemon.system.service /etc/systemd/system/wb-daemon.service'
  'sudo systemctl daemon-reload'
  'install -d -m 0755 ~/.config/systemd/user'
  'install -m 0644 deploy/service/wb-daemon.user.service ~/.config/systemd/user/wb-daemon.service'
  'sudo install -d -m 0755 /usr/local/bin'
  'sudo install -m 0755 -o root -g wheel "$WB_DAEMON_BIN" /usr/local/bin/wb-daemon'
  'sudo install -m 0755 -o root -g wheel "$WB_WORKER_BIN" /usr/local/bin/wb-worker'
  'install -d -m 0700 ~/Library/Logs/wb-daemon'
  'install -d -m 0755 ~/Library/LaunchAgents'
  'sed "s|@HOME@|$HOME|g" deploy/service/wb-daemon.plist > ~/Library/LaunchAgents/wb-daemon.plist'
  'chmod 0600 ~/Library/LaunchAgents/wb-daemon.plist'
)
# shellcheck disable=SC2016  # single quotes are intended: these are lines of text, not expansions
service_readme_words=(
  'systemctl --user enable --now wb-daemon' 'systemctl --user restart wb-daemon' 'journalctl --user -u wb-daemon'
  'sudo systemctl enable --now wb-daemon' 'sudo systemctl restart wb-daemon' 'sudo journalctl -u wb-daemon'
  'launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/wb-daemon.plist' 'launchctl kickstart gui/$(id -u)/wb-daemon'
  'sudo -u wb-daemon /usr/local/bin/wb-daemon enroll --data-dir /var/lib/wb-daemon' 'systemctl --user daemon-reload'
  'sudo apparmor_parser -R /etc/apparmor.d/wb-daemon' 'sudo rm /etc/apparmor.d/wb-daemon' 'aa-exec' 'measured' 'ip_nonlocal_bind=1' 'allowPrivateRanges'
  'systemctl --user reload wb-daemon' 'sudo systemctl reload wb-daemon' 'launchctl kill HUP' 'TimeoutStopSec=75' 'LimitNOFILE' 'TasksMax=65536'
  'Create enrollment token' 'rm ~/wb-token' 'writable by root only' 'First disable the node' '--token-file' 'loginctl enable-linger' 'enroll --force' 'XDG_STATE_HOME' 'Library/Logs/wb-daemon/wb-daemon.log' 'Nothing rotates'
)
chk_service_sync() {  # chk_service_sync <script> <README>
  chk_file "$1" || return 1
  chk_file "$2" || return 1
  local line w
  for line in "${service_sync_lines[@]}"; do
    grep -qxF -- "$line" "$2" || { reason="the README lacks the line: $line"; return 1; }
    [ "$(sed 's/^[[:space:]]*//' "$1" | grep -cxF -- "$line")" = 1 ] || { reason="the script does not hold the README line exactly once: $line"; return 1; }
  done
  for w in "${service_readme_words[@]}"; do
    grep -qF -- "$w" "$2" || { reason="the README does not mention: $w"; return 1; }
  done
}

# The install lines of scripts/sandbox-check.sh are lines of the README too, word for word, and appear once in the script
# (WB-010 part C: the written administrator step is the one that the job runs)
# shellcheck disable=SC2016  # single quotes are intended: these are lines of text, not expansions
sandbox_sync_lines=(
  'sudo install -m 0755 -o root -g root "$WB_DAEMON_BIN" /usr/local/bin/wb-daemon'
  'sudo install -m 0755 -o root -g root "$WB_WORKER_BIN" /usr/local/bin/wb-worker'
  'sudo install -m 0644 -o root -g root deploy/service/wb-daemon.apparmor /etc/apparmor.d/wb-daemon'
  'sudo apparmor_parser -r /etc/apparmor.d/wb-daemon'
)
chk_sandbox_sync() {  # chk_sandbox_sync <script> <README>
  chk_file "$1" || return 1
  chk_file "$2" || return 1
  local line
  for line in "${sandbox_sync_lines[@]}"; do
    grep -qxF -- "$line" "$2" || { reason="the README lacks the line: $line"; return 1; }
    [ "$(sed 's/^[[:space:]]*//' "$1" | grep -cxF -- "$line")" = 1 ] || { reason="the script does not hold the README line exactly once: $line"; return 1; }
  done
}

# 4A-14: every uses: is owner/repo@<40 hex> with an optional comment
chk_uses() {
  chk_file "$1" || return 1
  local v n=0 list
  list=$(grep -E '^[[:space:]]*(-[[:space:]]+)?uses:' "$1" | sed -E 's/^[[:space:]]*(-[[:space:]]+)?uses:[[:space:]]*//; s/^"(.*)"/\1/' || true)
  while IFS= read -r v; do
    [ -n "$v" ] || continue
    n=$((n + 1))
    grep -Eq '^[^@]+@[0-9a-f]{40}( +#.*)?$' <<<"$v" || { reason="uses: $v is not pinned to a 40-hex commit SHA"; return 1; }
  done <<EOF
$list
EOF
  [ "$n" -ge 1 ] || { reason="no uses: line in $1"; return 1; }
}

# 4A-15: top-level permissions are exactly contents: read, no job has permissions
chk_permissions() {
  chk_file "$1" || return 1
  local top jobperm
  jobperm=$(grep -nE '^[[:space:]]+permissions:' "$1" || true)
  [ -z "$jobperm" ] || { reason="a job or step sets permissions ($jobperm)"; return 1; }
  top=$(awk '
    /^permissions:/ { if ($0 !~ /^permissions:[[:space:]]*(#.*)?$/) { print "INLINE " $0; exit } inb = 1; next }
    inb && /^[^[:space:]#]/ { inb = 0 }
    inb && /^[[:space:]]*#/ { next }
    inb && NF { sub(/^[[:space:]]+/, ""); sub(/[[:space:]]*#.*/, ""); print }' "$1")
  [ "$top" = "contents: read" ] || { reason="top-level permissions are not exactly 'contents: read' (found: ${top:-none})"; return 1; }
}

# 4A-16: a pattern must be absent
chk_absent() {  # chk_absent <file> <fixed string>...: none of the strings may appear (any letter case)
  chk_file "$1" || return 1
  local f=$1 t
  shift
  for t in "$@"; do
    ! grep -niF -- "$t" "$f" >/dev/null || { reason="$f contains '$t'"; return 1; }
  done
}

# 4A-30: no carriage return
chk_no_cr() {
  chk_file "$1" || return 1
  ! grep -q $'\r' "$1" || { reason="$1 has a carriage return"; return 1; }
}

# 4A-10: a snapshot of the working tree state that a build must not change. QA9: the snapshot is of the real tree, so an
# edit under crates/ or of a Cargo.* file (another ticket, WB-005, for instance) made while `release` runs is reported
# as a change by the build: a false FAIL of 4A-10. Run `release` while nothing else edits the tree.
snapshot() {  # snapshot <dir>
  git -C "$1" status --porcelain
  ( cd "$1" && shasum -a 256 Cargo.lock Cargo.toml 2>/dev/null ) || true
}

# ---------------------------------------------------------------- fixtures for the self-tests

fx=""
h64=$(printf '%064d' 0)
sha40=$(printf '%040d' 0)
make_fixtures() {
  fx="$work/fx"
  mkdir -p "$fx"
  # Dockerfiles
  printf 'FROM rust:1.99.0-slim-trixie@sha256:%s AS build\nRUN true\n\nFROM debian:trixie-slim@sha256:%s\nUSER 10001:10001\n' "$h64" "$h64" >"$fx/df-good"
  printf 'FROM debian:trixie-slim@sha256:%s AS a\nUSER root\nFROM a\nUSER 10001\n' "$h64" >"$fx/df-stage"
  printf 'FROM rust:1.99.0-slim-trixie AS build\nFROM debian:trixie-slim@sha256:%s\nUSER 10001\n' "$h64" >"$fx/df-nodigest"
  printf 'FROM rust:1.99.0-slim-trixie@sha256:%s AS build\nFROM debian:trixie-slim\nUSER 10001\n' "$h64" >"$fx/df-nodigest2"
  printf 'FROM debian:latest@sha256:%s\nUSER 10001\n' "$h64" >"$fx/df-latest"
  printf 'FROM debian@sha256:%s\nUSER 10001\n' "$h64" >"$fx/df-notag"
  printf 'FROM debian:trixie-slim@sha256:%s\nUSER 0\n' "$h64" >"$fx/df-user0"
  printf 'FROM debian:trixie-slim@sha256:%s\nUSER wb\n' "$h64" >"$fx/df-username"
  printf 'FROM debian:trixie-slim@sha256:%s\nUSER 0:0\n' "$h64" >"$fx/df-user00"
  printf 'FROM debian:trixie-slim@sha256:%s\nUSER 10001\nUSER root\n' "$h64" >"$fx/df-lastroot"
  printf 'FROM debian:trixie-slim@sha256:%s AS a\nUSER 10001\nFROM debian:trixie-slim@sha256:%s\nRUN true\n' "$h64" "$h64" >"$fx/df-nofinaluser"
  : >"$fx/df-empty"
  # .dockerignore
  printf '.git\ntarget\n**/secrets\n**/.env\n**/.env.*\n!**/.env.example\n**/node_modules\n' >"$fx/di-good"
  printf '.git\ntarget\nsecrets\n.env\n.env.*\n!.env.example\n**/node_modules\n' >"$fx/di-rootonly"
  printf '.git\n**/secrets\n**/.env\n**/.env.*\n!**/.env.example\n' >"$fx/di-notarget"
  printf '.git\ntarget\n**/.env\n**/.env.*\n!**/.env.example\n' >"$fx/di-nosecrets"
  printf '.git\ntarget\n**/secrets\n**/.env.*\n!**/.env.example\n' >"$fx/di-noenv"
  printf '.git\ntarget\n**/secrets\n**/.env\n!**/.env.example\n**/.env.*\n' >"$fx/di-order"
  printf '.git\ntarget\n**/secrets\n**/.env\n**/.env.*\n' >"$fx/di-noexample"
  printf '.git\ntarget\n**/secrets\n**/.env\n**/.env.*\n!**/.env.example\n!secrets\n' >"$fx/di-reinclude"
  printf '.git\ntarget\n**/secrets\n**/.env\n**/.env.*\n!**/.env.example\n!**/secrets/keep\n' >"$fx/di-bang"
  # workflows
  cat >"$fx/wf-good.yml" <<EOF
name: t
on: push
permissions:
  contents: read
jobs:
  linux:
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@$sha40 # v7.0.1
      - name: check
        run: |
          # scripts/check.sh is not called by this comment
          scripts/check.sh
  macos:
    runs-on: macos-26
    steps:
      - run: scripts/check.sh
  msrv:
    runs-on: ubuntu-24.04
    steps:
      - run: scripts/check-extra.sh msrv
  deny:
    runs-on: ubuntu-24.04
    steps:
      - name: Dependency policy
        run: scripts/check-extra.sh deny
  release:
    runs-on: ubuntu-24.04
    steps:
      - run: scripts/check-extra.sh release
  workflow-lint:
    runs-on: ubuntu-24.04
    steps:
      - run: scripts/check-extra.sh workflow-lint # a trailing comment
EOF
  # the form of the real linux job: the call sits after && inside bash -c '...'
  cat >"$fx/wf-bashc.yml" <<EOF
name: t
on: push
jobs:
  linux:
    runs-on: ubuntu-24.04
    steps:
      - run: runuser -u wb -- env HOME=/home/wb bash -c 'scripts/pg-test-cluster.sh start && scripts/check.sh'
  macos:
    runs-on: macos-26
    steps:
      - run: bash -c 'scripts/check.sh'
EOF
  cat >"$fx/wf-echo.yml" <<EOF
name: t
on: push
jobs:
  linux:
    runs-on: ubuntu-24.04
    steps:
      - run: echo scripts/check.sh
  macos:
    runs-on: macos-26
    steps:
      - run: echo "scripts/check.sh"
EOF
  cat >"$fx/wf-swapped.yml" <<EOF
name: t
on: push
jobs:
  msrv:
    runs-on: ubuntu-24.04
    steps:
      - run: scripts/check-extra.sh deny
  deny:
    runs-on: ubuntu-24.04
    steps:
      - run: scripts/check-extra.sh
  release:
    runs-on: ubuntu-24.04
    steps:
      - run: echo scripts/check-extra.sh release
  workflow-lint:
    runs-on: ubuntu-24.04
    steps:
      - run: scripts/check-extra.sh workflow-lint-x
EOF
  cat >"$fx/wf-copied.yml" <<EOF
name: t
on: push
permissions:
  contents: read
jobs:
  linux:
    runs-on: ubuntu-24.04
    steps:
      - run: cargo test --workspace
      - run: scripts/check.sh
  macos:
    runs-on: macos-26
    steps:
      - run: |
          # scripts/check.sh
          echo hi
  msrv:
    runs-on: ubuntu-24.04
    steps:
      - run: scripts/check.sh
EOF
  printf 'on: push\njobs:\n  a:\n    steps:\n      - uses: actions/checkout@v4\n' >"$fx/wf-tag.yml"
  printf 'on: push\njobs:\n  a:\n    steps:\n      - uses: actions/checkout@%s\n      - uses: actions/setup@abc123\n' "$sha40" >"$fx/wf-short.yml"
  printf 'on: push\njobs:\n  a:\n    steps:\n      - uses: actions/checkout\n' >"$fx/wf-nover.yml"
  printf 'on: push\njobs:\n  a:\n    steps:\n      - run: true\n' >"$fx/wf-nouses.yml"
  printf 'on: push\npermissions:\n  contents: read\njobs:\n  a:\n    permissions:\n      contents: write\n    steps:\n      - run: true\n' >"$fx/wf-jobperm.yml"
  printf 'on: push\npermissions: write-all\njobs:\n  a:\n    steps:\n      - run: true\n' >"$fx/wf-writeall.yml"
  printf 'on: push\npermissions:\n  contents: read\n  packages: write\njobs:\n  a:\n    steps:\n      - run: true\n' >"$fx/wf-extraperm.yml"
  printf 'on: push\njobs:\n  a:\n    steps:\n      - run: true\n' >"$fx/wf-noperm.yml"
  printf 'on:\n  pull_request_target:\njobs:\n  a:\n    steps:\n      - run: true\n' >"$fx/wf-prt.yml"
  # shellcheck disable=SC2016  # the expression text is the fixture
  printf 'on: push\njobs:\n  a:\n    steps:\n      - run: echo ${{ secrets.TOKEN }}\n' >"$fx/wf-secret.yml"
  # shellcheck disable=SC2016
  printf 'on: push\njobs:\n  a:\n    steps:\n      - run: echo ${{ secrets['"'"'TOKEN'"'"'] }}\n' >"$fx/wf-secret-index.yml"
  # shellcheck disable=SC2016
  printf 'on: push\njobs:\n  a:\n    steps:\n      - run: echo ${{ toJSON(secrets) }}\n' >"$fx/wf-secret-json.yml"
  printf 'plain\ntext\n' >"$fx/lf.txt"
  printf 'crlf\r\ntext\r\n' >"$fx/crlf.txt"
  # deny.toml (4A-01, 4A-03, 4A-04): a minimal good file, and bad ones that differ in one rule
  mkdir -p "$fx/dp"
  cat >"$fx/dp/good.toml" <<EOF
[licenses]
allow = [
  "MIT", # a comment
  "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause",
  "ISC", "Zlib", "Unicode-3.0", "CC0-1.0",
]
exceptions = []
[advisories]
yanked = "deny"
[bans]
deny = [
  { crate = "openssl" },
  { crate = "openssl-sys" },
  { crate = "native-tls" },
]
[sources]
unknown-registry = "deny"
unknown-git = "deny"
EOF
  sed 's/"CC0-1.0",/"CC0-1.0", "GPL-3.0-only",/' "$fx/dp/good.toml" >"$fx/dp/allow-extra.toml"
  sed 's/"MIT", #/#/' "$fx/dp/good.toml" >"$fx/dp/allow-missing.toml"
  sed 's/^exceptions = \[\]/exceptions = [{ crate = "foo", allow = ["MPL-2.0"] }]/' "$fx/dp/good.toml" >"$fx/dp/exc-nocomment.toml"
  sed 's/^yanked = "deny"/yanked = "warn"/' "$fx/dp/good.toml" >"$fx/dp/yanked-warn.toml"
  sed 's/^yanked = "deny"/# yanked = "deny"/' "$fx/dp/good.toml" >"$fx/dp/yanked-comment.toml"
  sed 's/^unknown-registry = "deny"/unknown-registry = "warn"/' "$fx/dp/good.toml" >"$fx/dp/registry-warn.toml"
  sed 's/^unknown-git = "deny"/unknown-git = "allow"/' "$fx/dp/good.toml" >"$fx/dp/git-warn.toml"
  # the two source keys sit in [advisories], not in [sources]
  sed '/^unknown-/d; s/^yanked = "deny"/yanked = "deny"\nunknown-registry = "deny"\nunknown-git = "deny"/' "$fx/dp/good.toml" >"$fx/dp/sources-in-advisories.toml"
  grep -v 'native-tls' "$fx/dp/good.toml" >"$fx/dp/ban-missing.toml"
  # the ban text of native-tls survives in another table (QA2) and in a comment
  sed 's/^  { crate = "native-tls" },//; s/^exceptions = \[\]/exceptions = [{ crate = "native-tls", allow = ["MIT"] }] # WB-004 PM-7 exception: native-tls MIT/' "$fx/dp/good.toml" >"$fx/dp/ban-decoy.toml"
  sed 's/^  { crate = "native-tls" },/  # { crate = "native-tls" },/' "$fx/dp/good.toml" >"$fx/dp/ban-comment.toml"
  : >"$fx/dp/empty.toml"
  # the data-licence notice (4A-06)
  printf '%s\n' "${notice_strings[@]}" >"$fx/notice-good.md"
  for i in "${!notice_strings[@]}"; do  # one bad fixture per string: the notice without that line
    grep -vxF -- "${notice_strings[$i]}" "$fx/notice-good.md" >"$fx/notice-miss-$i.md" || true
  done
  : >"$fx/notice-empty.md"
  if have jq; then make_fixtures_jq; fi
}

make_fixtures_jq() {
  # compose JSON, derived from one good rendering
  cat >"$fx/good.json" <<EOF
{"services":{
 "postgres":{"image":"postgres:17.12-trixie@sha256:$h64","secrets":[{"source":"wb_pg_superuser_password"},{"source":"wb_owner_password"},{"source":"wb_app_password"}],"environment":{"POSTGRES_PASSWORD_FILE":"/run/secrets/wb_pg_superuser_password"}},
 "wb-migrate":{"image":"wb-server:dev","security_opt":["no-new-privileges:true"],"cap_drop":["ALL"],"read_only":true,"secrets":[{"source":"wb_owner_password"}],"depends_on":{"postgres":{"condition":"service_healthy"}}},
 "wb-server":{"image":"wb-server:dev","build":{"context":"."},"security_opt":["no-new-privileges:true"],"cap_drop":["ALL"],"read_only":true,"ports":[{"mode":"ingress","host_ip":"127.0.0.1","target":8080,"published":"8080","protocol":"tcp"},{"mode":"ingress","host_ip":"127.0.0.1","target":8443,"published":"8443","protocol":"tcp"}],
  "secrets":[{"source":"wb_database_url"},{"source":"wb_master_key"}],"environment":{"WB_PUBLIC_URL":"http://127.0.0.1:8080","WB_DATABASE_URL_FILE":"/run/secrets/wb_database_url"},
  "depends_on":{"postgres":{"condition":"service_healthy"},"wb-migrate":{"condition":"service_completed_successfully"}},
  "healthcheck":{"test":["CMD","bash","-c","exec 3<>/dev/tcp/127.0.0.1/8080 && printf 'GET /readyz HTTP/1.1\\\\r\\\\nHost: 127.0.0.1:8080\\\\r\\\\n' >&3"]}}},
 "secrets":{"wb_pg_superuser_password":{},"wb_owner_password":{},"wb_app_password":{},"wb_master_key":{},"wb_database_url":{}}}
EOF
  jq -e . "$fx/good.json" >/dev/null || { echo "pipeline-check: internal error: good.json fixture is not JSON" >&2; exit 1; }
  jq '.services["wb-server"].ports[0].host_ip = "0.0.0.0"' "$fx/good.json" >"$fx/ports-any.json"
  jq '.services.postgres.ports = [{"host_ip":"127.0.0.1","target":5432,"published":"5432","protocol":"tcp"}]' "$fx/good.json" >"$fx/ports-pg.json"
  jq '.services["wb-server"].ports += [{"host_ip":"127.0.0.1","target":9090,"published":"9090","protocol":"tcp"}]' "$fx/good.json" >"$fx/ports-two.json"  # a third port (before WB-008: the node port, now part of the good shape)
  jq '.services["wb-server"].ports[1].host_ip = "0.0.0.0"' "$fx/good.json" >"$fx/ports-node-any.json"
  jq '.services["wb-server"].ports = [.services["wb-server"].ports[0]]' "$fx/good.json" >"$fx/ports-node-missing.json"
  jq '.services["wb-migrate"].ports = [{"host_ip":"127.0.0.1","target":8443,"published":"8444","protocol":"tcp"}]' "$fx/good.json" >"$fx/ports-node-extra.json"
  jq '.services["wb-server"].network_mode = "host"' "$fx/good.json" >"$fx/ports-host.json"
  jq '.services["wb-server"].secrets += [{"source":"wb_owner_password"}]' "$fx/good.json" >"$fx/sec-owner-on-server.json"
  jq 'del(.services["wb-migrate"].secrets)' "$fx/good.json" >"$fx/sec-owner-missing.json"
  jq '.services["wb-migrate"].secrets += [{"source":"wb_master_key"}]' "$fx/good.json" >"$fx/sec-key-on-migrate.json"
  jq '.services.postgres.secrets += [{"source":"wb_master_key"}]' "$fx/good.json" >"$fx/sec-key-on-postgres.json"
  jq '.services["wb-server"].secrets = [{"source":"wb_database_url"}]' "$fx/good.json" >"$fx/sec-key-missing.json"
  jq '.services["wb-server"].secrets += [{"source":"wb_app_password"}]' "$fx/good.json" >"$fx/sec-app-on-server.json"
  jq '.services["wb-migrate"].secrets += [{"source":"wb_database_url"}]' "$fx/good.json" >"$fx/sec-url-on-migrate.json"
  jq '.services.postgres.secrets += [{"source":"wb_database_url"}]' "$fx/good.json" >"$fx/sec-url-on-postgres.json"
  jq '.services["wb-server"].secrets = [{"source":"wb_master_key"}]' "$fx/good.json" >"$fx/sec-url-missing.json"
  jq 'del(.secrets.wb_database_url)' "$fx/good.json" >"$fx/sec-url-undefined.json"
  jq '.secrets.wb_extra = {}' "$fx/good.json" >"$fx/sec-six.json"
  jq 'del(.services["wb-server"].environment.WB_DATABASE_URL_FILE)' "$fx/good.json" >"$fx/sec-url-env-missing.json"
  jq '.services["wb-server"].environment.WB_DATABASE_URL_FILE = "/run/secrets/wb_app_password"' "$fx/good.json" >"$fx/sec-url-env-wrong.json"
  jq '.services.postgres.secrets |= map(select(.source != "wb_app_password"))' "$fx/good.json" >"$fx/sec-app-off-postgres.json"
  jq 'del(.secrets.wb_master_key)' "$fx/good.json" >"$fx/sec-key-undefined.json"
  jq '.services["wb-server"].environment.WB_MIGRATION_DATABASE_URL = "x"' "$fx/good.json" >"$fx/sec-env-url.json"
  jq '.services["wb-server"].environment.WB_DATABASE_URL = "postgres://u:p@postgres/wb"' "$fx/good.json" >"$fx/sec-env-url2.json"
  jq '.services.postgres.secrets += [{"source":"wb_owner_password"}] | .services["wb-server"].secrets = [{"source":"wb_owner_password"}]' "$fx/good.json" >"$fx/sec-swapped.json"
  jq '.services["wb-server"].depends_on["wb-migrate"].condition = "service_started"' "$fx/good.json" >"$fx/dep-started.json"
  jq 'del(.services["wb-server"].depends_on["wb-migrate"])' "$fx/good.json" >"$fx/dep-missing.json"
  jq '.services["wb-server"].depends_on.postgres.condition = "service_started"' "$fx/good.json" >"$fx/dep-pg.json"
  jq 'del(.services["wb-server"].healthcheck)' "$fx/good.json" >"$fx/hc-none.json"
  jq '.services["wb-server"].healthcheck.test[3] |= sub("/readyz"; "/healthz")' "$fx/good.json" >"$fx/hc-path.json"
  jq '.services["wb-server"].healthcheck.test[3] |= sub("Host: 127.0.0.1:8080"; "Host: wb.example.test")' "$fx/good.json" >"$fx/hc-host.json"
  jq '.services["wb-server"].healthcheck.test[3] |= sub("/dev/tcp/127.0.0.1/8080"; "/dev/tcp/127.0.0.1/9090")' "$fx/good.json" >"$fx/hc-port.json"
  jq '.services.postgres.image = "postgres:17.12-trixie"' "$fx/good.json" >"$fx/img-nodigest.json"
  jq '.services.postgres.image = "postgres@sha256:'"$h64"'"' "$fx/good.json" >"$fx/img-notag.json"
  jq '.services.postgres.image = "postgres:latest@sha256:'"$h64"'"' "$fx/good.json" >"$fx/img-latest.json"
  jq '.services.extra = {"image":"redis:7"}' "$fx/good.json" >"$fx/img-extra.json"
  echo '{"services":{}}' >"$fx/empty.json"
  jq 'del(.services["wb-server"].security_opt)' "$fx/good.json" >"$fx/hard-nonewpriv.json"
  jq '.services["wb-migrate"].security_opt = ["seccomp=unconfined"]' "$fx/good.json" >"$fx/hard-nonewpriv2.json"
  jq 'del(.services["wb-migrate"].cap_drop)' "$fx/good.json" >"$fx/hard-capdrop.json"
  jq '.services["wb-server"].cap_drop = ["NET_RAW"]' "$fx/good.json" >"$fx/hard-capdrop2.json"
  jq '.services["wb-server"].read_only = false' "$fx/good.json" >"$fx/hard-rw.json"
  jq 'del(.services["wb-migrate"].read_only)' "$fx/good.json" >"$fx/hard-rw2.json"
  jq '.services["wb-server"].cap_add = ["NET_ADMIN"]' "$fx/good.json" >"$fx/hard-capadd.json"
  jq '.services["wb-migrate"].privileged = true' "$fx/good.json" >"$fx/hard-priv.json"
}

# ---------------------------------------------------------------- 4A-01, 4A-03, 4A-04, 4A-06

# toml_section <file> <table name>: the lines of one table, comments cut (QA2: a ban or a key counts only inside its table)
toml_section() {
  awk -v t="[$2]" '
    /^[[:space:]]*\[/ { line = $0; sub(/[[:space:]]*#.*/, "", line); sub(/^[[:space:]]+/, "", line); insec = (line == t); next }
    insec { line = $0; sub(/#.*/, "", line); print line }' "$1"
}
# deny_policy_eval <deny.toml>: sets d_01, d_03, d_04 (empty = the content holds)
d_01=""
d_03=""
d_04=""
deny_policy_eval() {
  local f=$1 allow exc c sec_adv sec_src sec_ban
  d_01=""
  d_03=""
  d_04=""
  allow=$(awk '
    /^\[/ { sec = $0; inallow = 0 }
    sec ~ /^\[licenses\]/ && /^[[:space:]]*allow[[:space:]]*=/ { inallow = 1 }
    inallow { line = $0; sub(/#.*/, "", line)
      while (match(line, /"[^"]+"/)) { print substr(line, RSTART + 1, RLENGTH - 2); line = substr(line, RSTART + RLENGTH) }
      if (line ~ /\]/) inallow = 0 }' "$f" | sort | tr '\n' ' ')
  [ "$allow" = "Apache-2.0 BSD-2-Clause BSD-3-Clause CC0-1.0 ISC MIT Unicode-3.0 Zlib " ] \
    || d_01="deny.toml licence allow list is not exactly the PM-7 (a) list (found: ${allow:-none})"
  exc=$(awk '
    /^\[/ { sec = $0 }
    sec ~ /^\[licenses\]/ { line = $0; sub(/#.*/, "", line)
      while (match(line, /crate[[:space:]]*=[[:space:]]*"[^"]+"/)) { s = substr(line, RSTART, RLENGTH); sub(/^[^"]*"/, "", s); sub(/"$/, "", s); print s; line = substr(line, RSTART + RLENGTH) } }' "$f")
  for c in $exc; do
    grep -qF "WB-004 PM-7 exception: $c " "$f" || d_01="${d_01:+$d_01; }exception for $c has no 'WB-004 PM-7 exception: $c <licence>' comment"
  done
  sec_adv=$(toml_section "$f" advisories)
  sec_src=$(toml_section "$f" sources)
  sec_ban=$(toml_section "$f" bans)
  grep -Eq '^[[:space:]]*yanked[[:space:]]*=[[:space:]]*"deny"' <<<"$sec_adv" || d_03="deny.toml does not set yanked = \"deny\" in [advisories]"
  grep -Eq '^[[:space:]]*unknown-registry[[:space:]]*=[[:space:]]*"deny"' <<<"$sec_src" || d_04="deny.toml does not set unknown-registry = \"deny\" in [sources]"
  grep -Eq '^[[:space:]]*unknown-git[[:space:]]*=[[:space:]]*"deny"' <<<"$sec_src" || d_04="${d_04:+$d_04; }deny.toml does not set unknown-git = \"deny\" in [sources]"
  for c in openssl openssl-sys native-tls; do
    grep -Eq "crate[[:space:]]*=[[:space:]]*\"$c\"" <<<"$sec_ban" || d_04="${d_04:+$d_04; }deny.toml does not ban $c in [bans]"
  done
  return 0
}
dp_pass() {  # dp_pass <file> <01|03|04>: the content holds for that criterion
  deny_policy_eval "$1"
  case "$2" in
    01) [ -z "$d_01" ] ;;
    03) [ -z "$d_03" ] ;;
    *) [ -z "$d_04" ] ;;
  esac
}
dp_st=""
deny_policy_checks() {  # content checks of deny.toml that stop the three cargo deny runs passing vacuously
  local f d
  if [ ! -f "$root/deny.toml" ]; then
    bad_all "deny.toml not found (cargo deny would run on its defaults)" 4A-01 4A-03 4A-04
    return 1
  fi
  # the checker proves itself on fixtures first (QA3); the decoys hold the text of a rule in a comment or in another table
  st_reset
  f="$fx/dp"
  for d in 01 03 04; do st_ok dp_pass "$f/good.toml" $d; done
  st_bad dp_pass "$f/allow-extra.toml" 01
  st_bad dp_pass "$f/allow-missing.toml" 01
  st_bad dp_pass "$f/exc-nocomment.toml" 01
  st_bad dp_pass "$f/yanked-warn.toml" 03
  st_bad dp_pass "$f/yanked-comment.toml" 03
  st_bad dp_pass "$f/registry-warn.toml" 04
  st_bad dp_pass "$f/git-warn.toml" 04
  st_bad dp_pass "$f/sources-in-advisories.toml" 04
  st_bad dp_pass "$f/ban-missing.toml" 04
  st_bad dp_pass "$f/ban-decoy.toml" 04
  st_bad dp_pass "$f/ban-comment.toml" 04
  st_bad dp_pass "$f/empty.toml" 01
  st_bad dp_pass "$f/empty.toml" 03
  st_bad dp_pass "$f/empty.toml" 04
  dp_st=$st_msg
  deny_policy_eval "$root/deny.toml"
  if [ -n "$dp_st" ]; then
    d_01="checker self-test failed: $dp_st"
    d_03=$d_01
    d_04=$d_01
  fi
  return 0
}

extra_out=""
extra_rc=0
run_extra() {  # run_extra <subcommand>
  extra_out=$(wfile)
  if [ ! -f "$root/scripts/check-extra.sh" ]; then
    echo "scripts/check-extra.sh not found" >"$extra_out"
    extra_rc=127
  elif [ ! -x "$root/scripts/check-extra.sh" ]; then
    echo "scripts/check-extra.sh is not executable" >"$extra_out"
    extra_rc=126
  else
    run_cap "$extra_out" "$root/scripts/check-extra.sh" "$1"
    extra_rc=$rc
  fi
}
# map_steps <label-of-last-step-regex:id>... : after a failed check-extra run, steps before the failing one pass
map_steps() {
  local last pair re id idx=0 failidx=-1 i
  last=$(grep '^==> ' "$extra_out" | tail -n 1 || true)
  i=0
  for pair in "$@"; do
    re=${pair%%:*}
    if grep -Eq "$re" <<<"$last"; then failidx=$i; fi
    i=$((i + 1))
  done
  for pair in "$@"; do
    re=${pair%%:*}
    id=${pair#*:}
    if [ "$failidx" -lt 0 ]; then
      bad "$id" "check-extra.sh exited $extra_rc before any step ran (last step line: '${last:-none}'); see output below"
    elif [ "$idx" -lt "$failidx" ]; then
      ok "$id"
    elif [ "$idx" -eq "$failidx" ]; then
      bad "$id" "check-extra.sh exited $extra_rc at '$last'"
    else
      bad "$id" "not reached: check-extra.sh stopped earlier at '$last'"
    fi
    idx=$((idx + 1))
  done
  show_tail "$extra_out"
}

s_deny() {
  if ! have cargo-deny; then bad_all "cargo-deny not found" 4A-01 4A-03 4A-04; return; fi
  deny_policy_checks || return 0
  run_extra deny
  if [ "$extra_rc" -eq 0 ]; then
    if [ -n "$d_01" ]; then bad 4A-01 "$d_01"; else ok 4A-01; fi
    if [ -n "$d_03" ]; then bad 4A-03 "$d_03"; else ok 4A-03; fi
    if [ -n "$d_04" ]; then bad 4A-04 "$d_04"; else ok 4A-04; fi
  else
    map_steps 'check licenses:4A-01' 'check advisories:4A-03' 'check bans:4A-04'
  fi
}

notice_strings=('crates/wb-server/src/api/auth/common-passwords.txt' 'SecLists' 'c205c36a445bff37f8e58a9ec829105cd4975c58' 'Mark Burnett' 'public domain' 'MIT' 'PM-10')
chk_notice() {  # chk_notice <file>: the data-licence notice holds every string of the contract
  local s miss=""
  chk_file "$1" || return 1
  for s in "${notice_strings[@]}"; do
    grep -qF -- "$s" "$1" || miss="${miss:+$miss, }'$s'"
  done
  [ -z "$miss" ] || { reason="$1 does not hold: $miss"; return 1; }
}
s_data_notice() {  # 4A-06
  local s
  st_reset
  st_ok chk_notice "$fx/notice-good.md"
  for s in "${!notice_strings[@]}"; do st_bad chk_notice "$fx/notice-miss-$s.md"; done
  st_bad chk_notice "$fx/notice-empty.md"
  st_bad chk_notice "$fx/no-such-file"
  crit 4A-06 "" chk_notice "$root/deploy/data-licences.md"
}

# ---------------------------------------------------------------- 4A-02, 4A-05 (scratch copy, cargo deny, no build)

probe_restore() {
  [ -n "$scratch_dir" ] || return 0
  cp -p "$work/orig/Cargo.lock" "$scratch_dir/Cargo.lock"
  cp -p "$work/orig/wb-server.Cargo.toml" "$scratch_dir/crates/wb-server/Cargo.toml"
  rm -rf "$scratch_dir/crates/zz-licence-probe" "$scratch_dir/.cargo"
}
probe_save() {
  mkdir -p "$work/orig"
  cp -p "$scratch_dir/Cargo.lock" "$work/orig/Cargo.lock"
  cp -p "$scratch_dir/crates/wb-server/Cargo.toml" "$work/orig/wb-server.Cargo.toml"
}
add_dep_line() {  # add_dep_line <line>: a dependency line under [dependencies] of wb-server in the scratch tree
  local f="$scratch_dir/crates/wb-server/Cargo.toml"
  awk -v l="$1" '{ print } /^\[dependencies\]/ && !d { print l; d = 1 }' "$f" >"$f.new" && mv "$f.new" "$f"
  grep -qF -- "$1" "$f"
}
licence_probe_crate() {  # licence_probe_crate <licence or ''>: a publishable crate (no publish key) as a path dependency
  local d="$scratch_dir/crates/zz-licence-probe"
  mkdir -p "$d/src"
  : >"$d/src/lib.rs"
  {
    printf '[package]\nname = "zz-licence-probe"\nversion = "0.1.0"\nedition = "2024"\n'
    [ -z "$1" ] || printf 'license = "%s"\n' "$1"
  } >"$d/Cargo.toml"
  add_dep_line 'zz-licence-probe = { path = "../zz-licence-probe" }'
}

# cargo deny runs in the scratch tree with a CARGO_HOME of its own (SEC L-4): the git fixture, the file:// registry
# fixture and the crates that cargo downloads land under $work, which the EXIT trap removes; nothing under ~/.cargo is
# written. The home is shared by every probe case of the run, so the dependency tree is fetched once.
probe_cargo_home=""
deny_cmd() {  # deny_cmd <check>
  in_scratch env CARGO_HOME="$probe_cargo_home" cargo deny check "$1"
}
# deny_reason <rc> <output file> <check> <crate> <diagnostic code regex>: empty when cargo deny failed with that
# diagnostic code about that crate, else the reason (CR1: a generic word in the output is not evidence; the
# diagnostic code of cargo-deny is)
deny_reason() {
  if [ "$1" -eq 0 ]; then
    echo "cargo deny check $3 exited 0 on the bad probe"
  elif ! grep -qF -- "$4" "$2"; then
    echo "cargo deny check $3 failed but its output does not name $4"
  elif ! grep -Eq "error\\[($5)\\]" "$2"; then
    echo "cargo deny check $3 failed but its output has no error[$5] diagnostic"
  fi
}
deny_st=""
# a broken fixture must not pass as a finding (QA1): a dependency with a missing path, and a git repository that does
# not exist, fail for another reason than the policy and must be refused by deny_reason
deny_selftest() {
  local out
  deny_st=""
  add_dep_line 'zz-licence-probe = { path = "../zz-does-not-exist" }'
  out=$(wfile)
  run_cap "$out" deny_cmd licenses
  [ -n "$(deny_reason "$rc" "$out" licenses zz-licence-probe 'unlicensed|rejected')" ] \
    || deny_st="a licence probe with a missing path was accepted as a licence finding"
  probe_restore
  add_dep_line 'zz-git-probe = { git = "file:///zz-does-not-exist" }'
  out=$(wfile)
  run_cap "$out" deny_cmd sources
  [ -n "$(deny_reason "$rc" "$out" sources zz-git-probe 'source-not-allowed')" ] \
    || deny_st="${deny_st:+$deny_st; }a git probe with a missing repository was accepted as a source finding"
  probe_restore
}

deny_case() {  # deny_case <id> <case> <check> <crate that must be in the output> <diagnostic code regex>
  local out r
  out=$(wfile)
  run_cap "$out" deny_cmd "$3"
  r=$(deny_reason "$rc" "$out" "$3" "$4" "$5")
  if [ -n "$deny_st" ]; then
    bad "$1" "checker self-test failed: $deny_st" "$2"
  elif [ -n "$r" ]; then
    bad "$1" "$r" "$2"
    show_tail "$out"
  else
    ok "$1" "$2"
  fi
}

s_probes() {
  local cs lic out all_licence="GPL-3.0-only AGPL-3.0-only missing" ctl_ok=1
  if ! have cargo-deny || ! have cargo; then
    bad_all "cargo-deny or cargo not found" 4A-02:GPL-3.0-only 4A-02:AGPL-3.0-only 4A-02:missing 4A-05:git 4A-05:registry
    return
  fi
  if [ ! -f "$root/deny.toml" ]; then
    bad_all "deny.toml not found" 4A-02:GPL-3.0-only 4A-02:AGPL-3.0-only 4A-02:missing 4A-05:git 4A-05:registry
    return
  fi
  if ! make_scratch; then
    bad_all "$scratch_reason" 4A-02:GPL-3.0-only 4A-02:AGPL-3.0-only 4A-02:missing 4A-05:git 4A-05:registry
    return
  fi
  probe_save
  probe_cargo_home="$work/cargo-home"
  mkdir -m 700 "$probe_cargo_home"
  deny_selftest

  # 4A-02: control first (an MIT probe passes), then the three bad licences
  licence_probe_crate "MIT"
  out=$(wfile)
  run_cap "$out" deny_cmd licenses
  if [ "$rc" -ne 0 ]; then
    ctl_ok=0
    bad_all "control failed: cargo deny check licenses exits $rc with an MIT probe crate; the bad cases would prove nothing" 4A-02:GPL-3.0-only 4A-02:AGPL-3.0-only 4A-02:missing
    show_tail "$out"
  fi
  probe_restore
  if [ "$ctl_ok" -eq 1 ]; then
    for cs in $all_licence; do
      lic=$cs
      [ "$cs" != missing ] || lic=""
      licence_probe_crate "$lic"
      deny_case 4A-02 "$cs" licenses zz-licence-probe 'unlicensed|rejected'
      probe_restore
    done
  fi

  # 4A-05: control (the unmodified scratch passes check sources), then a git source and a registry source
  out=$(wfile)
  run_cap "$out" deny_cmd sources
  if [ "$rc" -ne 0 ]; then
    bad_all "control failed: cargo deny check sources exits $rc on the unmodified scratch tree" 4A-05:git 4A-05:registry
    show_tail "$out"
    return
  fi
  probe_source_cases
}

probe_source_cases() {
  local gd reg ck
  # git source: a local repository with one crate (cargo writes a clone under $probe_cargo_home/git)
  new_tmp
  gd=$(cd "$new_tmp_dir" && pwd -P)
  mkdir -p "$gd/src"
  : >"$gd/src/lib.rs"
  printf '[package]\nname = "zz-git-probe"\nversion = "0.1.0"\nedition = "2021"\nlicense = "MIT"\n' >"$gd/Cargo.toml"
  if have git \
    && git -C "$gd" init -q \
    && git -C "$gd" add -A \
    && git -C "$gd" -c user.name=wb-check -c user.email=wb-check@example.invalid -c commit.gpgsign=false commit -q -m probe; then
    add_dep_line "zz-git-probe = { git = \"file://$gd\" }"
    deny_case 4A-05 git sources zz-git-probe source-not-allowed
  else
    bad 4A-05 "cannot build the git fixture (git missing or failing)" git
  fi
  probe_restore

  # registry source: a local git-index registry (file://), declared in the scratch .cargo/config.toml
  new_tmp
  reg=$(cd "$new_tmp_dir" && pwd -P)
  mkdir -p "$reg/index" "$reg/dl" "$reg/src/zz-reg-probe-0.1.0/src"
  : >"$reg/src/zz-reg-probe-0.1.0/src/lib.rs"
  printf '[package]\nname = "zz-reg-probe"\nversion = "0.1.0"\nedition = "2021"\nlicense = "MIT"\n' >"$reg/src/zz-reg-probe-0.1.0/Cargo.toml"
  if ( cd "$reg/src" && COPYFILE_DISABLE=1 tar -czf "$reg/dl/zz-reg-probe-0.1.0.crate" zz-reg-probe-0.1.0 ) \
    && ck=$(shasum -a 256 "$reg/dl/zz-reg-probe-0.1.0.crate" | cut -d' ' -f1) \
    && printf '{"dl":"file://%s/dl/{crate}-{version}.crate","api":"file://%s/api"}\n' "$reg" "$reg" >"$reg/index/config.json" \
    && mkdir -p "$reg/index/zz/-r" \
    && printf '{"name":"zz-reg-probe","vers":"0.1.0","deps":[],"cksum":"%s","features":{},"yanked":false}\n' "$ck" >"$reg/index/zz/-r/zz-reg-probe" \
    && git -C "$reg/index" init -q -b master \
    && git -C "$reg/index" add -A \
    && git -C "$reg/index" -c user.name=wb-check -c user.email=wb-check@example.invalid -c commit.gpgsign=false commit -q -m probe; then
    mkdir -p "$scratch_dir/.cargo"
    printf '[registries.zzprobe]\nindex = "file://%s/index"\n' "$reg" >"$scratch_dir/.cargo/config.toml"
    add_dep_line 'zz-reg-probe = { version = "0.1", registry = "zzprobe" }'
    deny_case 4A-05 registry sources zz-reg-probe source-not-allowed
  else
    bad 4A-05 "cannot build the registry fixture (tar, git or shasum failing)" registry
  fi
  probe_restore
}

# ---------------------------------------------------------------- 4A-11, 4A-12, 4A-17

lint_in_wf() { ( cd "$work/wf" && actionlint "$1" ); }  # actionlint prints paths relative to the cwd

s_lint() {
  local f shell_missing="" out id
  # 4A-11 and 4A-17 through the second script
  if ! have actionlint || ! have shellcheck; then
    bad_all "actionlint or shellcheck not found (scripts/check-extra.sh workflow-lint needs both)" 4A-11 4A-17
  elif [ ! -f "$root/.github/workflows/ci.yml" ]; then
    bad_all ".github/workflows/ci.yml not found" 4A-11 4A-17
  else
    for f in scripts/gen-secrets.sh scripts/ci-linux-setup.sh scripts/check-extra.sh scripts/pipeline-check.sh scripts/stack-check.sh scripts/check.sh scripts/pg-test-cluster.sh scripts/root-refusal-check.sh scripts/service-check.sh deploy/wb-entrypoint.sh deploy/postgres-init/10-wb-roles.sh; do
      [ -f "$root/$f" ] || shell_missing="${shell_missing:+$shell_missing, }$f"
    done
    run_extra workflow-lint
    if [ -n "$shell_missing" ]; then
      # the missing scripts only break 4A-17; actionlint ran first, so its verdict stands on its own evidence
      if [ "$extra_rc" -eq 0 ] || grep -q '^==> shellcheck' "$extra_out"; then
        ok 4A-11
      else
        bad 4A-11 "check-extra.sh workflow-lint exited $extra_rc at or before actionlint"
        show_tail "$extra_out"
      fi
      bad 4A-17 "shell scripts of the ticket not found: $shell_missing (shellcheck would not see them)"
    elif [ "$extra_rc" -eq 0 ]; then
      ok 4A-11
      ok 4A-17
    else
      map_steps 'actionlint:4A-11' 'shellcheck:4A-17'
    fi
  fi
  # 4A-12: control (a valid workflow passes), then two bad ones
  if ! have actionlint; then
    bad_all "actionlint not found" 4A-12:unknown-job-key 4A-12:bad-expression
  else
    mkdir -p "$work/wf"
    printf 'name: good\non: push\njobs:\n  j:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: echo hi\n' >"$work/wf/good.yml"
    printf 'name: bad\non: push\njobs:\n  j:\n    runs-on: ubuntu-24.04\n    bogus-key: 1\n    steps:\n      - run: echo hi\n' >"$work/wf/bad-key.yml"
    # shellcheck disable=SC2016  # the expression text is the fixture
    printf 'name: bad\non: push\njobs:\n  j:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: echo ${{ github.event. }}\n' >"$work/wf/bad-expr.yml"
    out=$(wfile)
    run_cap "$out" lint_in_wf good.yml
    if [ "$rc" -ne 0 ]; then
      bad_all "control failed: actionlint exits $rc on a valid workflow" 4A-12:unknown-job-key 4A-12:bad-expression
      show_tail "$out"
    else
      for id in unknown-job-key:bad-key bad-expression:bad-expr; do
        out=$(wfile)
        run_cap "$out" lint_in_wf "${id#*:}.yml"
        if [ "$rc" -eq 0 ]; then
          bad 4A-12 "actionlint exited 0 on the bad workflow" "${id%%:*}"
        elif ! grep -qF "${id#*:}.yml" "$out"; then
          bad 4A-12 "actionlint failed but its output does not name the file" "${id%%:*}"
        else
          ok 4A-12 "${id%%:*}"
        fi
      done
    fi
  fi
}

# ---------------------------------------------------------------- 4A-13 to 4A-16, 4A-32

s_workflow() {
  local ci=".github/workflows/ci.yml" f wfs="" job
  make_fixtures_once
  for f in "$root"/.github/workflows/*.yml "$root"/.github/workflows/*.yaml; do
    [ -f "$f" ] && wfs="$wfs$f"$'\n'
  done
  # 4A-13: linux and macos call scripts/check.sh at the start of a command (not inside echo) and copy no cargo gate
  for job in linux macos; do
    st_reset
    st_ok chk_job_calls_only "$fx/wf-good.yml" "$job" 'scripts/check\.sh'
    st_ok chk_job_calls_only "$fx/wf-bashc.yml" "$job" 'scripts/check\.sh'
    st_bad chk_job_calls_only "$fx/wf-copied.yml" "$job" 'scripts/check\.sh'
    st_bad chk_job_calls_only "$fx/wf-echo.yml" "$job" 'scripts/check\.sh'
    st_bad chk_job_calls_only "$fx/wf-good.yml" nosuchjob 'scripts/check\.sh'
    crit 4A-13 "$job" chk_job_calls_only "$root/$ci" "$job" 'scripts/check\.sh'
  done
  # 4A-13, WB-008 B-04: the root step after Check, and the script itself
  st_reset
  printf 'on: push\njobs:\n  linux:\n    steps:\n      - run: scripts/check.sh\n      - run: scripts/root-refusal-check.sh\n' >"$fx/wf-root-good.yml"
  printf 'on: push\njobs:\n  linux:\n    steps:\n      - run: scripts/root-refusal-check.sh\n      - run: scripts/check.sh\n' >"$fx/wf-root-order.yml"
  printf 'on: push\njobs:\n  linux:\n    steps:\n      - run: scripts/check.sh\n      - run: echo scripts/root-refusal-check.sh\n' >"$fx/wf-root-echo.yml"
  printf '#!/usr/bin/env bash\nset -e\nid -u\n' >"$fx/root-good.sh"
  printf '#!/usr/bin/env bash\n%s build\n' cargo >"$fx/root-bad-build.sh"
  printf '#!/usr/bin/env bash\n%s -n true\n' sudo >"$fx/root-bad-sudo.sh"
  printf '#!/usr/bin/env bash\necho WB_TEST_%s\n' OWNER_URL >"$fx/root-bad-var.sh"
  printf '#!/usr/bin/env bash\n# reads the %s\n' password >"$fx/root-bad-comment.sh"
  st_ok chk_root_refusal "$fx/wf-root-good.yml" "$fx/root-good.sh"
  st_bad chk_root_refusal "$fx/wf-good.yml" "$fx/root-good.sh"
  st_bad chk_root_refusal "$fx/wf-root-order.yml" "$fx/root-good.sh"
  st_bad chk_root_refusal "$fx/wf-root-echo.yml" "$fx/root-good.sh"
  st_bad chk_root_refusal "$fx/wf-root-good.yml" "$fx/root-bad-build.sh"
  st_bad chk_root_refusal "$fx/wf-root-good.yml" "$fx/root-bad-sudo.sh"
  st_bad chk_root_refusal "$fx/wf-root-good.yml" "$fx/root-bad-var.sh"
  st_bad chk_root_refusal "$fx/wf-root-good.yml" "$fx/root-bad-comment.sh"
  st_bad chk_root_refusal "$fx/wf-root-good.yml" "$fx/no-such-script.sh"
  crit 4A-13 root-refusal chk_root_refusal "$root/$ci" "$root/scripts/root-refusal-check.sh"
  # 4A-32: each of the four jobs calls the second script with its own subcommand (check-extra.sh <job>)
  for job in msrv deny release workflow-lint; do
    st_reset
    st_ok chk_job_calls "$fx/wf-good.yml" "$job" "scripts/check-extra\\.sh +$job" start
    st_bad chk_job_calls "$fx/wf-copied.yml" "$job" "scripts/check-extra\\.sh +$job" start
    st_bad chk_job_calls "$fx/wf-swapped.yml" "$job" "scripts/check-extra\\.sh +$job" start
    st_bad chk_job_calls "$fx/wf-good.yml" nosuchjob "scripts/check-extra\\.sh +$job" start
    crit 4A-32 "$job" chk_job_calls "$root/$ci" "$job" "scripts/check-extra\\.sh +$job" start
  done
  # 4A-14, 4A-15 over every workflow file (at least one must exist)
  st_reset
  st_ok chk_uses "$fx/wf-good.yml"
  st_bad chk_uses "$fx/wf-tag.yml"
  st_bad chk_uses "$fx/wf-short.yml"
  st_bad chk_uses "$fx/wf-nover.yml"
  st_bad chk_uses "$fx/wf-nouses.yml"
  crit 4A-14 "" all_workflows chk_uses "$wfs"
  st_reset
  st_ok chk_permissions "$fx/wf-good.yml"
  st_bad chk_permissions "$fx/wf-jobperm.yml"
  st_bad chk_permissions "$fx/wf-writeall.yml"
  st_bad chk_permissions "$fx/wf-extraperm.yml"
  st_bad chk_permissions "$fx/wf-noperm.yml"
  crit 4A-15 "" all_workflows chk_permissions "$wfs"
  # 4A-16
  st_reset
  st_ok chk_absent "$fx/wf-good.yml" pull_request_target
  st_bad chk_absent "$fx/wf-prt.yml" pull_request_target
  crit 4A-16 pull_request_target all_workflows chk_absent "$wfs" pull_request_target
  st_reset
  st_ok chk_absent "$fx/wf-good.yml" 'secrets.' 'secrets[' 'toJSON(secrets'
  st_bad chk_absent "$fx/wf-secret.yml" 'secrets.' 'secrets[' 'toJSON(secrets'
  st_bad chk_absent "$fx/wf-secret-index.yml" 'secrets.' 'secrets[' 'toJSON(secrets'
  st_bad chk_absent "$fx/wf-secret-json.yml" 'secrets.' 'secrets[' 'toJSON(secrets'
  crit 4A-16 'secrets.' all_workflows chk_absent "$wfs" 'secrets.' 'secrets[' 'toJSON(secrets'
}

fixtures_made=0
make_fixtures_once() {
  [ "$fixtures_made" -eq 1 ] || { make_fixtures; fixtures_made=1; }
}

all_workflows() {  # all_workflows <checker> <newline-separated files> [args...]
  local fn=$1 files=$2 f n=0
  shift 2
  while IFS= read -r f; do
    [ -n "$f" ] || continue
    n=$((n + 1))
    "$fn" "$f" "$@" || return 1
  done <<EOF
$files
EOF
  [ "$n" -ge 1 ] || { reason="no workflow file found under .github/workflows/"; return 1; }
}

# ---------------------------------------------------------------- 4A-27, 4A-28 (generator), 4A-31

gen_reason=""
# ---------------------------------------------------------------- WB-009 part A: units, README, script, jobs

s_service() {
  local ci=".github/workflows/ci.yml" us sy pl sc rd j gs wfs=""
  us="$root/deploy/service/wb-daemon.user.service"
  sy="$root/deploy/service/wb-daemon.system.service"
  pl="$root/deploy/service/wb-daemon.plist"
  sc="$root/scripts/service-check.sh"
  rd="$root/deploy/service/README.md"
  make_fixtures_once
  for j in "$root"/.github/workflows/*.yml "$root"/.github/workflows/*.yaml; do
    [ -f "$j" ] && wfs="$wfs$j"$'\n'
  done
  # fixtures: workflows
  printf 'on: push\njobs:\n  service-linux:\n    runs-on: ubuntu-24.04\n    timeout-minutes: 60\n    env:\n      WB_SERVICE_TESTS: "1"\n    steps:\n      - run: df -h /\n      - run: scripts/service-check.sh linux\n  service-macos:\n    runs-on: macos-26\n    timeout-minutes: 60\n    env:\n      WB_SERVICE_TESTS: "1"\n    steps:\n      - run: scripts/service-check.sh macos\n  other:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: scripts/check.sh\n' >"$fx/svc-good.yml"
  sed 's|scripts/service-check.sh linux|echo scripts/service-check.sh linux|' "$fx/svc-good.yml" >"$fx/svc-echo.yml"
  sed 's|scripts/service-check.sh linux|scripts/service-check.sh macos|' "$fx/svc-good.yml" >"$fx/svc-wrongos.yml"
  sed 's|scripts/service-check.sh linux|sudo systemctl start x\n      - run: scripts/service-check.sh linux|' "$fx/svc-good.yml" >"$fx/svc-sudo.yml"
  sed 's|scripts/service-check.sh linux|cargo test -p x\n      - run: scripts/service-check.sh linux|' "$fx/svc-good.yml" >"$fx/svc-cargo.yml"
  awk '!d && /^    timeout-minutes: 60/ { d = 1; next } { print }' "$fx/svc-good.yml" >"$fx/svc-notimeout.yml"
  awk '!d && /^      WB_SERVICE_TESTS: "1"/ { d = 1; next } { print }' "$fx/svc-good.yml" >"$fx/svc-novar.yml"
  sed 's|scripts/service-check.sh macos|scripts/service-check.sh linux|' "$fx/svc-good.yml" >"$fx/svc-wrongos-mac.yml"
  sed 's|    runs-on: ubuntu-24.04|    runs-on: ubuntu-24.04\n    container:\n      image: x|' "$fx/svc-good.yml" >"$fx/svc-container.yml"
  sed 's|    runs-on: macos-26|    runs-on: self-hosted|' "$fx/svc-good.yml" >"$fx/svc-selfhosted.yml"
  sed 's|^  other:|  other:\n    env:\n      WB_SERVICE_TESTS: "1"|' "$fx/svc-good.yml" >"$fx/svc-var-other.yml"
  { printf 'env:\n  WB_SERVICE_TESTS: "1"\n'; cat "$fx/svc-good.yml"; } >"$fx/svc-var-top.yml"
  printf 'on: push\njobs:\n  sandbox:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: WB_SERVICE_TESTS=1 scripts/service-check.sh linux\n' >"$fx/svc-var-run.yml"
  # fixtures: the guard
  # shellcheck disable=SC2016  # patterns of sed, not expansions
  {
  sed 's/ || \[ "\$(id -un)" != runner \]//' "$sc" >"$fx/guard-nouser.sh"
  sed 's/ || \[ "\${RUNNER_ENVIRONMENT:-}" != github-hosted \]//' "$sc" >"$fx/guard-noenv.sh"
  sed 's/ || \[ "\$(id -un)" != runner \]/ \&\& [ "$(id -un)" != runner ]/' "$sc" >"$fx/guard-and.sh"
  }
  awk '/^set -euo pipefail/ { print; print "true"; next } { print }' "$sc" >"$fx/guard-notfirst.sh"
  awk '/^  exit 1$/ && !d { d = 1; print "  :"; next } { print }' "$sc" >"$fx/guard-noexit.sh"
  # fixtures: the job sandbox-linux (WB-010 part C, and the proof step of 12E-20)
  printf 'on: push\njobs:\n  sandbox-linux:\n    runs-on: ubuntu-24.04\n    timeout-minutes: 60\n    env:\n      WB_SERVICE_TESTS: "1"\n    steps:\n      - run: df -h /\n      - run: scripts/sandbox-check.sh\n  other:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: scripts/check.sh\n' >"$fx/sbx-base.yml"
  local full='^      - run: scripts/sandbox-check\.sh$'
  { sed "\#$full#q" "$fx/sbx-base.yml"; proof_step_text; sed "1,\#$full#d" "$fx/sbx-base.yml"; } >"$fx/sbx-good.yml"
  sed "s|$full|      - run: scripts/sandbox-check.sh proc_visibility|" "$fx/sbx-good.yml" >"$fx/sbx-arg.yml"
  sed "s|$full|      - run: echo scripts/sandbox-check.sh|" "$fx/sbx-good.yml" >"$fx/sbx-echo.yml"
  sed "s|$full|      - run: sudo apparmor_parser -r x\n      - run: scripts/sandbox-check.sh|" "$fx/sbx-good.yml" >"$fx/sbx-sudo.yml"
  sed "s|$full|      - run: cargo test -p x\n      - run: scripts/sandbox-check.sh|" "$fx/sbx-good.yml" >"$fx/sbx-cargo.yml"
  awk '!d && /^    timeout-minutes: 60/ { d = 1; next } { print }' "$fx/sbx-good.yml" >"$fx/sbx-notimeout.yml"
  awk '!d && /^      WB_SERVICE_TESTS: "1"/ { d = 1; next } { print }' "$fx/sbx-good.yml" >"$fx/sbx-novar.yml"
  sed 's|    runs-on: ubuntu-24.04|    runs-on: macos-26|' "$fx/sbx-good.yml" >"$fx/sbx-wrongos.yml"
  sed 's|    runs-on: ubuntu-24.04|    runs-on: ubuntu-24.04\n    container:\n      image: x|' "$fx/sbx-good.yml" >"$fx/sbx-container.yml"
  # the proof step: missing, changed (one line each), doubled, before the full run, not last, in another job
  cp "$fx/sbx-base.yml" "$fx/sbx-nostep.yml"
  sed 's|a refused script changed|a refused script did not change|' "$fx/sbx-good.yml" >"$fx/sbx-step-text.yml"
  sed 's|for s in sandbox-check container-check; do|for s in sandbox-check; do|' "$fx/sbx-good.yml" >"$fx/sbx-step-one-script.yml"
  sed 's|WB_SANDBOX_CHECK_MACHINE=this-machine-may-be-changed-too|WB_SANDBOX_CHECK_MACHINE=this-machine-may-be-changed|' "$fx/sbx-good.yml" >"$fx/sbx-step-value.yml"
  # shellcheck disable=SC2016  # patterns of sed, not expansions
  sed 's|^          before=\$(sum)$|          before=x|' "$fx/sbx-good.yml" >"$fx/sbx-step-before.yml"
  { sed "\#$full#q" "$fx/sbx-base.yml"; proof_step_text; proof_step_text; sed "1,\#$full#d" "$fx/sbx-base.yml"; } >"$fx/sbx-step-twice.yml"
  { sed "/^      - run: df -h \/\$/q" "$fx/sbx-base.yml"; proof_step_text; sed "1,/^      - run: df -h \/\$/d" "$fx/sbx-base.yml"; } >"$fx/sbx-step-first.yml"
  { sed "\#$full#q" "$fx/sbx-base.yml"; proof_step_text; printf '      - run: df -h /\n'; sed "1,\#$full#d" "$fx/sbx-base.yml"; } >"$fx/sbx-step-notlast.yml"
  { cat "$fx/sbx-base.yml"; proof_step_text; } >"$fx/sbx-step-other-job.yml"
  # fixtures: units, derived from the real files so that each bad one differs in one line
  sed 's/^UMask=0077$/UMask=0022/' "$us" >"$fx/unit-umask.service"
  sed 's/^RestartPreventExitStatus=3 4$/RestartPreventExitStatus=3/' "$us" >"$fx/unit-prevent.service"
  sed 's/^RestartSec=10$/RestartSec=1/' "$us" >"$fx/unit-delay.service"
  sed 's/^StartLimitIntervalSec=0$//' "$us" >"$fx/unit-nolimit.service"
  sed 's/^ExecStart=\/usr\/local\/bin\/wb-daemon run$/ExecStart=wb-daemon run/' "$us" >"$fx/unit-relpath.service"
  sed 's/^\[Install\]$/Environment=WB_TOKEN=x\n[Install]/' "$us" >"$fx/unit-env.service"
  sed 's/^\[Install\]$/ProtectSystem=strict\n[Install]/' "$us" >"$fx/unit-sandbox.service"
  sed 's/^\[Service\]$/[Service]\nUser=root/' "$us" >"$fx/unit-user-user.service"
  sed 's/^User=wb-daemon$/User=root/' "$sy" >"$fx/unit-sys-root.service"
  sed 's/ --data-dir \/var\/lib\/wb-daemon$//' "$sy" >"$fx/unit-sys-nodir.service"
  # WB-010 part C: each new setting missing, changed, doubled, in the wrong section, and the directives that must stay out
  for j in Delegate=yes KillMode=mixed TimeoutStopSec=75 ExecReload LimitNOFILE=16384 TasksMax=65536; do
    grep -v "^$j" "$us" >"$fx/unit-no-${j%%=*}.service"
  done
  sed 's/^KillMode=mixed$/KillMode=control-group/' "$us" >"$fx/unit-killmode.service"
  sed 's/^TimeoutStopSec=75$/TimeoutStopSec=90/' "$us" >"$fx/unit-stop.service"
  sed 's/^LimitNOFILE=16384$/LimitNOFILE=1024/' "$us" >"$fx/unit-nofile.service"
  sed 's/^TasksMax=65536$/TasksMax=256/' "$us" >"$fx/unit-tasks.service"
  sed 's/^Delegate=yes$/Delegate=no/' "$us" >"$fx/unit-delegate.service"
  sed "s/^ExecReload=.*\$/ExecReload=\\/bin\\/kill -TERM \$MAINPID/" "$us" >"$fx/unit-reload.service"
  sed 's/^TasksMax=65536$/TasksMax=65536\nTasksMax=infinity/' "$us" >"$fx/unit-twice.service"
  sed 's/^\[Install\]$/NoNewPrivileges=yes\n[Install]/' "$us" >"$fx/unit-nnp.service"
  sed 's/^\[Install\]$/RestrictNamespaces=yes\n[Install]/' "$us" >"$fx/unit-restrictns.service"
  sed 's/^\[Install\]$/ProtectProc=invisible\n[Install]/' "$us" >"$fx/unit-protectproc.service"
  sed 's/^\[Install\]$/ProcSubset=pid\n[Install]/' "$us" >"$fx/unit-procsubset.service"
  sed 's/^\[Install\]$/OOMScoreAdjust=-500\n[Install]/' "$us" >"$fx/unit-oom.service"
  sed 's/^\[Install\]$/ProtectHome=yes\n[Install]/' "$us" >"$fx/unit-protecthome.service"
  # Delegate in the [Unit] section instead of [Service]
  { grep -v '^Delegate=yes$' "$us" | sed 's/^StartLimitIntervalSec=0$/StartLimitIntervalSec=0\nDelegate=yes/'; } >"$fx/unit-section.service"
  # fixtures: plists
  sed 's|<false/>|<true/>|' "$pl" >"$fx/plist-keepalive.plist"
  sed 's|<integer>63</integer>|<integer>18</integer>|' "$pl" >"$fx/plist-umask.plist"
  sed 's|<integer>10</integer>|<integer>1</integer>|' "$pl" >"$fx/plist-throttle.plist"
  sed 's|<string>--launchd</string>||' "$pl" >"$fx/plist-nolaunchd.plist"
  sed 's|@HOME@/Library/Logs/wb-daemon|/tmp/wb-daemon|' "$pl" >"$fx/plist-tmp.plist"
  sed 's|<key>RunAtLoad</key>|<key>EnvironmentVariables</key><dict><key>X</key><string>y</string></dict><key>RunAtLoad</key>|' "$pl" >"$fx/plist-env.plist"
  printf 'not a plist\n' >"$fx/plist-garbage.plist"
  sed 's|<integer>75</integer>|<integer>20</integer>|' "$pl" >"$fx/plist-exit.plist"
  sed 's|<integer>16384</integer>|<integer>256</integer>|' "$pl" >"$fx/plist-files.plist"
  awk '/<key>ExitTimeOut<\/key>/ { getline; next } { print }' "$pl" >"$fx/plist-noexit.plist"
  sed 's|<key>SoftResourceLimits</key>|<key>HardResourceLimits</key>|' "$pl" >"$fx/plist-hard.plist"
  # fixtures: script and README
  grep -vxF -- '  sudo systemctl daemon-reload' "$sc" >"$fx/svc-script-short.sh" || true
  sed 's/-m 0644 -o root -g root deploy\/service\/wb-daemon.system.service/-m 0666 -o root -g root deploy\/service\/wb-daemon.system.service/' "$rd" >"$fx/svc-readme-mode.md"
  grep -vF -- 'launchctl kickstart' "$rd" >"$fx/svc-readme-nokick.md" || true
  grep -vxF -- '  sudo apparmor_parser -r /etc/apparmor.d/wb-daemon' "$sc" >"$fx/svc-script-noaa.sh" || true
  grep -vxF -- "${sandbox_sync_lines[1]}" "$rd" >"$fx/svc-readme-noworker.md" || true
  grep -vF -- 'aa-exec' "$rd" >"$fx/svc-readme-noaaexec.md" || true
  grep -vF -- 'ip_nonlocal_bind=1' "$rd" >"$fx/svc-readme-nononlocal.md" || true
  grep -vF -- "${sandbox_sync_lines[1]}" "$root/scripts/sandbox-check.sh" >"$fx/sbx-script-noworker.sh" || true
  sed 's|0644 -o root -g root deploy/service/wb-daemon.apparmor|0666 -o root -g root deploy/service/wb-daemon.apparmor|' "$root/scripts/sandbox-check.sh" >"$fx/sbx-script-mode.sh"

  # 4A-13: the two service jobs call only the script, on their runner, with the guard variable
  st_reset
  st_ok chk_service_job "$fx/svc-good.yml" service-linux linux ubuntu-24.04
  st_ok chk_service_job "$fx/svc-good.yml" service-macos macos macos-26
  for j in echo wrongos sudo cargo notimeout novar container; do st_bad chk_service_job "$fx/svc-$j.yml" service-linux linux ubuntu-24.04; done
  st_bad chk_service_job "$fx/svc-selfhosted.yml" service-macos macos macos-26
  st_bad chk_service_job "$fx/svc-good.yml" nosuchjob linux ubuntu-24.04
  crit 4A-13 service-linux chk_service_job "$root/$ci" service-linux linux ubuntu-24.04
  st_reset
  st_ok chk_service_job "$fx/svc-good.yml" service-macos macos macos-26
  st_bad chk_service_job "$fx/svc-selfhosted.yml" service-macos macos macos-26
  st_bad chk_service_job "$fx/svc-wrongos-mac.yml" service-macos macos macos-26
  crit 4A-13 service-macos chk_service_job "$root/$ci" service-macos macos macos-26
  # the job sandbox-linux (WB-010 part C): the same shape, calls scripts/sandbox-check.sh with no argument
  st_reset
  st_ok chk_sandbox_job "$fx/sbx-good.yml" sandbox-linux
  for j in arg echo sudo cargo notimeout novar wrongos container nostep step-text step-one-script step-value step-before step-twice step-first step-notlast step-other-job; do
    st_bad chk_sandbox_job "$fx/sbx-$j.yml" sandbox-linux
  done
  st_bad chk_sandbox_job "$fx/sbx-good.yml" nosuchjob
  st_bad chk_sandbox_job "$fx/svc-good.yml" service-linux
  crit 4A-13 sandbox-linux chk_sandbox_job "$root/$ci" sandbox-linux
  # the job sandbox-container (WB-010 part D): the same shape, calls scripts/container-check.sh with no argument
  st_reset
  sed 's/sandbox-linux/sandbox-container/; s|scripts/sandbox-check.sh|scripts/container-check.sh|' "$fx/sbx-base.yml" >"$fx/ctr-good.yml"
  sed 's|scripts/container-check.sh|scripts/container-check.sh x|' "$fx/ctr-good.yml" >"$fx/ctr-arg.yml"
  sed 's|scripts/container-check.sh|echo scripts/container-check.sh|' "$fx/ctr-good.yml" >"$fx/ctr-echo.yml"
  sed 's|scripts/container-check.sh|sudo systemctl restart docker\n      - run: scripts/container-check.sh|' "$fx/ctr-good.yml" >"$fx/ctr-sudo.yml"
  sed 's|scripts/container-check.sh|cargo test -p x\n      - run: scripts/container-check.sh|' "$fx/ctr-good.yml" >"$fx/ctr-cargo.yml"
  awk '!d && /^    timeout-minutes: 60/ { d = 1; next } { print }' "$fx/ctr-good.yml" >"$fx/ctr-notimeout.yml"
  awk '!d && /^      WB_SERVICE_TESTS: "1"/ { d = 1; next } { print }' "$fx/ctr-good.yml" >"$fx/ctr-novar.yml"
  sed 's|    runs-on: ubuntu-24.04|    runs-on: macos-26|' "$fx/ctr-good.yml" >"$fx/ctr-wrongos.yml"
  sed 's|    runs-on: ubuntu-24.04|    runs-on: ubuntu-24.04\n    container: debian|' "$fx/ctr-good.yml" >"$fx/ctr-container.yml"
  st_ok chk_container_job "$fx/ctr-good.yml" sandbox-container
  for j in arg echo sudo cargo notimeout novar wrongos container; do st_bad chk_container_job "$fx/ctr-$j.yml" sandbox-container; done
  st_bad chk_container_job "$fx/ctr-good.yml" nosuchjob
  st_bad chk_container_job "$fx/sbx-good.yml" sandbox-linux
  crit 4A-13 sandbox-container chk_container_job "$root/$ci" sandbox-container
  # the Debian digest of the worker image is the one of the Dockerfile
  st_reset
  st_ok chk_debian_digest "$root/Dockerfile" "$root/deploy/worker-image/Containerfile"
  sed 's/\(^FROM debian:trixie-slim@sha256:\)[0-9a-f]/\1f/' "$root/deploy/worker-image/Containerfile" >"$fx/cf-other-digest"
  grep -v '^FROM debian' "$root/deploy/worker-image/Containerfile" >"$fx/cf-no-from" || true
  sed 's/^FROM debian:trixie-slim@sha256:[0-9a-f]*/FROM debian:trixie-slim/' "$root/deploy/worker-image/Containerfile" >"$fx/cf-no-digest"
  st_bad chk_debian_digest "$root/Dockerfile" "$fx/cf-other-digest"
  st_bad chk_debian_digest "$root/Dockerfile" "$fx/cf-no-from"
  st_bad chk_debian_digest "$root/Dockerfile" "$fx/cf-no-digest"
  st_bad chk_debian_digest "$root/Dockerfile" "$fx/nosuchfile"
  crit 4A-13 debian-digest-worker-image chk_debian_digest "$root/Dockerfile" "$root/deploy/worker-image/Containerfile"
  # the split of the wb-worker tests in check.sh
  st_reset
  st_ok chk_worker_split "$root/scripts/check.sh"
  grep -vF -- '--exclude wb-worker' "$root/scripts/check.sh" >"$fx/split-noexclude.sh" || true
  grep -vF -- 'no test of wb-worker lost' "$root/scripts/check.sh" >"$fx/split-nocount.sh" || true
  sed "s/--features failpoints --no-fail-fast --test '\*'/--no-fail-fast --test '*'/" "$root/scripts/check.sh" >"$fx/split-nofeature.sh"
  sed 's/cargo test --workspace --exclude wb-worker --no-fail-fast/cargo test --workspace --features failpoints --no-fail-fast/' "$root/scripts/check.sh" >"$fx/split-workspace.sh"
  for k in noexclude nocount nofeature workspace; do st_bad chk_worker_split "$fx/split-$k.sh"; done
  crit 4A-13 worker-split chk_worker_split "$root/scripts/check.sh"
  # the seed scan of check-web.sh also runs after a failed e2e run
  local web="$root/scripts/check-web.sh"
  st_reset
  st_ok chk_e2e_scan "$web"
  # shellcheck disable=SC2016 # the text of the script is matched, not expanded
  {
    sed 's/^npm run test:e2e || e2e_rc=\$?$/npm run test:e2e/' "$web" >"$fx/scan-nocapture.sh"
    awk 'NR == FNR { if (/--test w_e2e_scan .*scan_rc/) s = $0; next } /--test w_e2e_scan .*scan_rc/ { next } /^npm run test:e2e/ { print s } { print }' "$web" "$web" >"$fx/scan-before.sh"
    grep -vF -- '--test w_e2e_scan' "$web" >"$fx/scan-none.sh" || true
    grep -vF -- 'exit "$e2e_rc"' "$web" >"$fx/scan-green.sh" || true
    awk '/--test w_e2e_scan .*scan_rc/ { print "if [ \"$e2e_rc\" -eq 0 ]; then"; print; print "fi"; next } { print }' "$web" >"$fx/scan-skipped.sh"
    awk '/^step "e2e output scan/ { print "[ \"$e2e_rc\" -eq 0 ] || exit \"$e2e_rc\"" } { print }' "$web" >"$fx/scan-early.sh"
    sed 's/^WB_E2E_DIR=[^ ]* cargo test /echo cargo test /' "$web" >"$fx/scan-echo.sh"
    grep -vF -- '|| exit "$scan_rc"' "$web" >"$fx/scan-leakgreen.sh" || true
  }
  for k in nocapture before none green skipped early echo leakgreen; do
    ! cmp -s "$web" "$fx/scan-$k.sh" || st_msg="${st_msg:+$st_msg; }bad fixture equals the original: scan-$k.sh"
    st_bad chk_e2e_scan "$fx/scan-$k.sh"
  done
  st_bad chk_e2e_scan "$fx/nosuchfile"
  crit 4A-13 e2e-scan-after-failure chk_e2e_scan "$web"
  # the one list of test-only texts, used by the three scripts that need it
  for j in check check-extra sandbox-check container-check; do
    st_reset
    st_ok chk_switch_texts "$root/scripts/$j.sh"
    grep -v 'switch-texts.sh$' "$root/scripts/$j.sh" >"$fx/st-nosource-$j.sh" || true
    st_bad chk_switch_texts "$fx/st-nosource-$j.sh"
    grep -v 'switch_controls ' "$root/scripts/$j.sh" >"$fx/st-nocontrol-$j.sh" || true
    [ "$j" = sandbox-check ] || st_bad chk_switch_texts "$fx/st-nocontrol-$j.sh"
    crit 4A-13 "switch-texts-$j" chk_switch_texts "$root/scripts/$j.sh"
  done
  # 4A-16: the guard of service-check.sh (old check), and of the two scripts of WB-012 T13a (the whole line)
  st_reset
  st_ok chk_guard "$root/scripts/service-check.sh"
  for k in nouser noenv and notfirst noexit; do st_bad chk_guard "$fx/guard-$k.sh"; done
  crit 4A-16 guard-service-check chk_guard "$root/scripts/service-check.sh"
  # shellcheck disable=SC2016  # literal pieces of the guard line, not expansions
  local g_opt='[ "${WB_SANDBOX_CHECK_MACHINE:-}" != this-machine-may-be-changed ]' g_linux='[ "$(uname -s)" != Linux ]' g_root='! [ "$(id -u)" -gt 0 ]'
  # shellcheck disable=SC2016
  local g_env='[ "${RUNNER_ENVIRONMENT:-}" != github-hosted ]' g_user='[ "$(id -un)" != runner ]'
  for j in sandbox container; do
    gs="$root/scripts/$j-check.sh"
    st_reset
    st_ok chk_guard_exact "$gs"
    # the old mutations, now on this script itself
    mutate_guard "$gs" "$fx/ge-$j-nouser.sh" " || $g_user" ""
    mutate_guard "$gs" "$fx/ge-$j-noenv.sh" " || $g_env" ""
    mutate_guard "$gs" "$fx/ge-$j-and.sh" " || $g_user" " && $g_user"
    awk '/^set -euo pipefail/ { print; print "true"; next } { print }' "$gs" >"$fx/ge-$j-notfirst.sh"
    awk '/^  exit 1$/ && !d { d = 1; print "  :"; next } { print }' "$gs" >"$fx/ge-$j-noexit.sh"
    awk '/^  exit 1$/ && !d { d = 1; print "  exit 0"; next } { print }' "$gs" >"$fx/ge-$j-exit0.sh"
    # the new conditions
    mutate_guard "$gs" "$fx/ge-$j-anyvalue.sh" "$g_opt || " ""
    mutate_guard "$gs" "$fx/ge-$j-nolinux.sh" " || $g_linux" ""
    mutate_guard "$gs" "$fx/ge-$j-noroot.sh" " || $g_root" ""
    mutate_guard "$gs" "$fx/ge-$j-exchanged.sh" "; } && {" "; } || {"
    mutate_guard "$gs" "$fx/ge-$j-equal.sh" 'MACHINE:-}" != this' 'MACHINE:-}" = this'
    # shellcheck disable=SC2016  # text of the guard, not expansions
    mutate_guard "$gs" "$fx/ge-$j-prefix.sh" "$g_opt" '[[ "${WB_SANDBOX_CHECK_MACHINE:-}" != this-machine-may-be-changed* ]]'
    mutate_guard "$gs" "$fx/ge-$j-inchain.sh" "$g_user; } && { $g_opt || " "$g_user || $g_opt; } && { "
    mutate_guard "$gs" "$fx/ge-$j-trailing.sh" "; then" "; then "
    mutate_guard "$gs" "$fx/ge-$j-otherval.sh" "this-machine-may-be-changed ]" "this-machine-may-be-changed-too ]"
    mutate_guard "$gs" "$fx/ge-$j-uid.sh" "-gt 0" "-ge 0"
    for k in nouser noenv and notfirst noexit exit0 anyvalue nolinux noroot exchanged equal prefix inchain trailing otherval uid; do
      st_bad chk_guard_exact "$fx/ge-$j-$k.sh"
    done
    st_bad chk_guard_exact "$root/scripts/service-check.sh"
    crit 4A-16 "guard-exact-$j-check" chk_guard_exact "$gs"
  done
  st_reset
  st_ok chk_unit_function "$root/scripts/sandbox-check.sh" "$root/scripts/container-check.sh"
  sed 's/inactive | failed/inactive/' "$root/scripts/container-check.sh" >"$fx/unitfn-other.sh"
  grep -vF -- '--global is-enabled' "$root/scripts/sandbox-check.sh" >"$fx/unitfn-noglobal.sh" || true
  st_bad chk_unit_function "$root/scripts/sandbox-check.sh" "$fx/unitfn-other.sh"
  st_bad chk_unit_function "$fx/unitfn-noglobal.sh" "$fx/unitfn-noglobal.sh"
  crit 4A-16 unit-function-same chk_unit_function "$root/scripts/sandbox-check.sh" "$root/scripts/container-check.sh"
  # WB-012 T15: the key lists of sandbox-check.sh (8 keys of T11, own count) and of service-check.sh (3 names, linux only)
  local e_line='e_prefixes=(t12e01p_ t12e02p_ t12e03p_ t12e04p_ t12e05p_ t12e06p_ t12e07p_ t12e22p_)'
  # shellcheck disable=SC2016  # text of the script, not an expansion
  local e_frag='[ "$e_pass" -ne 8 ]' s_line='wb012_keys=(s_wb012_e08_ s_wb012_e09_ s_wb012_e10_)'
  # shellcheck disable=SC2016
  local s_frag='-- --include-ignored --exact "${found[0]}" --test-threads=1'$'\n''grep -qE '"'"'^test result: ok\. 1 passed; 0 failed;'"'"' "$log"'
  local e_keys="t12e01p_ t12e02p_ t12e03p_ t12e04p_ t12e05p_ t12e06p_ t12e07p_ t12e22p_" s_keys="s_wb012_e08_ s_wb012_e09_ s_wb012_e10_"
  local sbx_t="$root/crates/wb-acceptance/tests/d_sandbox.rs" svc_t="$root/crates/wb-acceptance/tests/s_service.rs"
  st_reset
  # shellcheck disable=SC2086  # the key lists are words on purpose
  {
    st_ok chk_key_list "$root/scripts/sandbox-check.sh" "$sbx_t" "$e_line" "$e_frag" $e_keys
    for k in $e_keys; do
      sed "/^e_prefixes=/s/\([( ]\)$k\([ )]\)/\1\2/" "$root/scripts/sandbox-check.sh" >"$fx/kl-sbx-drop-$k.sh"
      st_bad chk_key_list "$fx/kl-sbx-drop-$k.sh" "$sbx_t" "$e_line" "$e_frag" $e_keys
      # the key only in a comment: the list line is gone
      { printf '# %s\n' "$k"; sed "/^e_prefixes=/s/\([( ]\)$k\([ )]\)/\1\2/" "$root/scripts/sandbox-check.sh"; } >"$fx/kl-sbx-comment-$k.sh"
      st_bad chk_key_list "$fx/kl-sbx-comment-$k.sh" "$sbx_t" "$e_line" "$e_frag" $e_keys
      sed "s/fn $k/fn renamed_$k/" "$sbx_t" >"$fx/kl-sbx-notest-$k.rs"
      st_bad chk_key_list "$root/scripts/sandbox-check.sh" "$fx/kl-sbx-notest-$k.rs" "$e_line" "$e_frag" $e_keys
    done
    # shellcheck disable=SC2016  # text of the script, not an expansion
    sed 's/"\$e_pass" -ne 8 \]/"$e_pass" -ne 7 ]/' "$root/scripts/sandbox-check.sh" >"$fx/kl-sbx-count.sh"
    st_bad chk_key_list "$fx/kl-sbx-count.sh" "$sbx_t" "$e_line" "$e_frag" $e_keys
    # the counting fragment only in a comment line (the comment is skipped in the search)
    # shellcheck disable=SC2016  # text of the script, not an expansion
    sed 's/^\(.*"\$e_pass" -ne 8 \]\)/# \1/' "$root/scripts/sandbox-check.sh" >"$fx/kl-sbx-count-comment.sh"
    st_bad chk_key_list "$fx/kl-sbx-count-comment.sh" "$sbx_t" "$e_line" "$e_frag" $e_keys
    st_bad chk_key_list "$root/scripts/sandbox-check.sh" "$fx/nosuchfile" "$e_line" "$e_frag" $e_keys
  }
  # shellcheck disable=SC2086
  crit 4A-16 key-list-sandbox-check chk_key_list "$root/scripts/sandbox-check.sh" "$sbx_t" "$e_line" "$e_frag" $e_keys
  st_reset
  # shellcheck disable=SC2086
  {
    st_ok chk_key_list "$root/scripts/service-check.sh" "$svc_t" "$s_line" "$s_frag" $s_keys
    for k in $s_keys; do
      sed "/^wb012_keys=/s/\([( ]\)$k\([ )]\)/\1\2/" "$root/scripts/service-check.sh" >"$fx/kl-svc-drop-$k.sh"
      st_bad chk_key_list "$fx/kl-svc-drop-$k.sh" "$svc_t" "$s_line" "$s_frag" $s_keys
      sed "s/fn $k/fn renamed_$k/" "$svc_t" >"$fx/kl-svc-notest-$k.rs"
      st_bad chk_key_list "$root/scripts/service-check.sh" "$fx/kl-svc-notest-$k.rs" "$s_line" "$s_frag" $s_keys
    done
    # shellcheck disable=SC2016  # text of the script, not an expansion
    # the call of one test by its exact name, and the check of its result line, each taken out
    grep -vF -- '--include-ignored --exact' "$root/scripts/service-check.sh" >"$fx/kl-svc-nocall.sh" || true
    st_bad chk_key_list "$fx/kl-svc-nocall.sh" "$svc_t" "$s_line" "$s_frag" $s_keys
    grep -vF -- 'test result: ok' "$root/scripts/service-check.sh" >"$fx/kl-svc-noresult.sh" || true
    st_bad chk_key_list "$fx/kl-svc-noresult.sh" "$svc_t" "$s_line" "$s_frag" $s_keys
    # the same two fragments only in a comment line: a commented-out call or check does not count
    sed '/--include-ignored --exact/s/^/# /' "$root/scripts/service-check.sh" >"$fx/kl-svc-callcomment.sh"
    st_bad chk_key_list "$fx/kl-svc-callcomment.sh" "$svc_t" "$s_line" "$s_frag" $s_keys
    sed "/grep -qE '\\^test result: ok/s/^/# /" "$root/scripts/service-check.sh" >"$fx/kl-svc-resultcomment.sh"
    st_bad chk_key_list "$fx/kl-svc-resultcomment.sh" "$svc_t" "$s_line" "$s_frag" $s_keys
  }
  # shellcheck disable=SC2086
  crit 4A-16 key-list-service-check chk_key_list "$root/scripts/service-check.sh" "$svc_t" "$s_line" "$s_frag" $s_keys
  # WB-010 part D: container-check.sh counts 16 tests, and t10d06b_ is a key of its own (the loop `^t10d0${i}_` never matches it)
  local c_line='  for i in t12a02k t12a10c t10d06b t12e07k t12e10k; do'
  # shellcheck disable=SC2016  # text of the script, not an expansion
  local c_frag='[ "${#test_names[@]}" -eq 16 ]'$'\n''[ "$all" -eq 16 ]'$'\n''grep -cE '"'"'^(async )?fn (t10[di]|t12a02k_|t12a10c_|t12e07k_|t12e10k_)'"'"
  local c_keys="t10d01_ t10d02_ t10d03_ t10d04_ t10d05_ t10d06_ t10d06b_ t10d07_ t10d08_ t10i01_ t10i03c_ t12a02k_ t12a10c_ t12e07k_ t12e10k_"
  local ctr_t="$root/crates/wb-acceptance/tests/d_container.rs"
  st_reset
  # shellcheck disable=SC2086  # the key list is words on purpose
  {
    st_ok chk_key_list "$root/scripts/container-check.sh" "$ctr_t" "$c_line" "$c_frag" $c_keys
    for k in t12a02k t12a10c t10d06b t12e07k t12e10k; do
      # the key taken out of the loop of the exact-1 check
      sed "/^  for i in t12a02k/s/ $k//" "$root/scripts/container-check.sh" >"$fx/kl-ctr-drop-$k.sh"
      st_bad chk_key_list "$fx/kl-ctr-drop-$k.sh" "$ctr_t" "$c_line" "$c_frag" $c_keys
      # the test of the key renamed: the test file has no test of that name
      sed "s/fn ${k}_/fn renamed_${k}_/" "$ctr_t" >"$fx/kl-ctr-notest-$k.rs"
      st_bad chk_key_list "$root/scripts/container-check.sh" "$fx/kl-ctr-notest-$k.rs" "$c_line" "$c_frag" $c_keys
    done
    # a count that is one too small, and the new count only in a comment line
    sed 's/-eq 16 \]/-eq 15 ]/g' "$root/scripts/container-check.sh" >"$fx/kl-ctr-count.sh"
    st_bad chk_key_list "$fx/kl-ctr-count.sh" "$ctr_t" "$c_line" "$c_frag" $c_keys
    # shellcheck disable=SC2016  # text of the script, not an expansion
    sed '/"\$all" -eq 16/s/^/# /' "$root/scripts/container-check.sh" >"$fx/kl-ctr-count-comment.sh"
    st_bad chk_key_list "$fx/kl-ctr-count-comment.sh" "$ctr_t" "$c_line" "$c_frag" $c_keys
  }
  # shellcheck disable=SC2086
  crit 4A-16 key-list-container-check chk_key_list "$root/scripts/container-check.sh" "$ctr_t" "$c_line" "$c_frag" $c_keys
  # WB-012 T19: the key 12C-52a-event-part=t12c52a_ of check.sh
  local rr_t="$root/crates/wb-acceptance/tests/d_result_reference.rs"
  st_reset
  st_ok chk_check_sh_12c "$root/scripts/check.sh" "$rr_t" t12c52a_ 3
  grep -vF -- '"12C-52a-event-part=t12c52a_:3"' "$root/scripts/check.sh" >"$fx/c12-nokey.sh" || true
  sed 's/^expected+=("12C-52a-event-part=t12c52a_:3")/# &/' "$root/scripts/check.sh" >"$fx/c12-comment.sh"
  sed 's/\[abce\]\[0-9\]/[abe][0-9]/' "$root/scripts/check.sh" >"$fx/c12-nopattern.sh"
  grep -vF -- '12C-52: PARTIAL' "$root/scripts/check.sh" >"$fx/c12-nopartial.sh" || true
  grep -vF -- '12C-01 to 12C-51 and 11E-21: NOT RUN' "$root/scripts/check.sh" >"$fx/c12-nonotrun.sh" || true
  sed 's/fn t12c52a_the_daemon/fn renamed_the_daemon/' "$rr_t" >"$fx/c12-fewtests.rs"
  sed '/12C-52: PARTIAL/s/^/# /' "$root/scripts/check.sh" >"$fx/c12-partialcomment.sh"
  for k in nokey comment nopattern nopartial nonotrun partialcomment; do st_bad chk_check_sh_12c "$fx/c12-$k.sh" "$rr_t" t12c52a_ 3; done
  # a second entry for the same tests, here without a minimum (it would count them as a criterion of its own)
  sed 's/^expected+=("12C-52a-event-part=t12c52a_:3")/&\nexpected+=("12C=t12c52a_")/' "$root/scripts/check.sh" >"$fx/c12-second.sh"
  st_bad chk_check_sh_12c "$fx/c12-second.sh" "$rr_t" t12c52a_ 3
  st_bad chk_check_sh_12c "$root/scripts/check.sh" "$fx/c12-fewtests.rs" t12c52a_ 3
  st_bad chk_check_sh_12c "$root/scripts/check.sh" "$fx/nosuchfile" t12c52a_ 3
  crit 4A-16 check-sh-key-12c chk_check_sh_12c "$root/scripts/check.sh" "$rr_t" t12c52a_ 3
  # 4A-16: the variable of the option is named in the proof step and in no other file below .github/
  st_reset
  st_ok chk_machine_var "$fx/sbx-good.yml" "$fx/svc-good.yml"
  st_bad chk_machine_var "$fx/sbx-nostep.yml"
  printf 'on: push\n# WB_SANDBOX_CHECK_MACHINE=x\njobs: {}\n' >"$fx/other-wf-comment.yml"
  printf 'on: push\njobs:\n  a:\n    runs-on: ubuntu-24.04\n    env:\n      WB_SANDBOX_CHECK_MACHINE: this-machine-may-be-changed\n    steps:\n      - run: true\n' >"$fx/other-wf-env.yml"
  printf 'WB_SANDBOX_CHECK_MACHINE\n' >"$fx/other-file.md"
  st_bad chk_machine_var "$fx/sbx-good.yml" "$fx/other-wf-comment.yml"
  st_bad chk_machine_var "$fx/sbx-good.yml" "$fx/other-wf-env.yml"
  st_bad chk_machine_var "$fx/sbx-good.yml" "$fx/other-file.md"
  { cat "$fx/sbx-good.yml"; printf '# WB_SANDBOX_CHECK_MACHINE\n'; } >"$fx/sbx-var-comment.yml"
  st_bad chk_machine_var "$fx/sbx-var-comment.yml"
  sed 's|^  other:|  other:\n    env:\n      WB_SANDBOX_CHECK_MACHINE: x|' "$fx/sbx-good.yml" >"$fx/sbx-var-job.yml"
  st_bad chk_machine_var "$fx/sbx-var-job.yml"
  crit 4A-16 machine-variable chk_machine_var_tree "$root/$ci"
  # 4A-16: WB_SERVICE_TESTS is in no other job, no top-level env and no other workflow
  st_reset
  st_ok chk_service_var "$fx/svc-good.yml"
  st_ok chk_service_var "$fx/sbx-good.yml"
  for j in var-other var-top var-run; do st_bad chk_service_var "$fx/svc-$j.yml"; done
  # sandbox-linux is the only new name: the same variable in a job that has another name is refused
  sed 's/^  sandbox-linux:/  sandbox-other:/' "$fx/sbx-good.yml" >"$fx/sbx-var-name.yml"
  st_bad chk_service_var "$fx/sbx-var-name.yml"
  crit 4A-16 WB_SERVICE_TESTS all_workflows chk_service_var "$wfs"
  # 9A-10: units, plist, and the script and README in step
  st_reset
  st_ok chk_unit "$us" user
  sed 's/^Description=.*/Description=Another text/' "$us" >"$fx/unit-desc.service"
  st_ok chk_unit "$fx/unit-desc.service" user
  grep -v '^OOMPolicy=' "$us" >"$fx/unit-no-oompolicy.service"
  sed 's/^OOMPolicy=continue$/OOMPolicy=stop/' "$us" >"$fx/unit-oompolicy.service"
  sed 's/^\[Install\]$/PrivateTmp=yes\n[Install]/' "$us" >"$fx/unit-privatetmp.service"
  sed 's/^\[Install\]$/MemoryMax=1G\n[Install]/' "$us" >"$fx/unit-memorymax.service"
  for j in umask prevent delay nolimit relpath env sandbox user-user; do st_bad chk_unit "$fx/unit-$j.service" user; done
  for j in no-oompolicy oompolicy privatetmp memorymax no-Delegate no-KillMode no-TimeoutStopSec no-ExecReload no-LimitNOFILE no-TasksMax killmode stop nofile tasks delegate reload twice \
    nnp restrictns protectproc procsubset oom protecthome section; do
    st_bad chk_unit "$fx/unit-$j.service" user
  done
  st_bad chk_unit "$sy" user
  st_bad chk_unit "$fx/no-such-unit" user
  crit 9A-10 user-unit chk_unit "$us" user
  st_reset
  st_ok chk_unit "$sy" system
  for j in sys-root sys-nodir; do st_bad chk_unit "$fx/unit-$j.service" system; done
  # the same settings in the system unit: each removed or changed line is refused there too
  for j in Delegate=yes KillMode=mixed TimeoutStopSec=75 ExecReload LimitNOFILE=16384 TasksMax=65536; do
    grep -v "^$j" "$sy" >"$fx/sys-no-${j%%=*}.service"
    st_bad chk_unit "$fx/sys-no-${j%%=*}.service" system
  done
  sed 's/^TasksMax=65536$/TasksMax=256/' "$sy" >"$fx/sys-tasks.service"
  st_bad chk_unit "$fx/sys-tasks.service" system
  sed 's/^\[Install\]$/NoNewPrivileges=yes\n[Install]/' "$sy" >"$fx/sys-nnp.service"
  st_bad chk_unit "$fx/sys-nnp.service" system
  st_bad chk_unit "$us" system
  crit 9A-10 system-unit chk_unit "$sy" system
  st_reset
  st_ok chk_plist "$pl"
  for j in keepalive umask throttle nolaunchd tmp env garbage exit files noexit hard; do st_bad chk_plist "$fx/plist-$j.plist"; done
  crit 9A-10 launch-agent chk_plist "$pl"
  st_reset
  st_ok chk_service_sync "$sc" "$rd"
  st_bad chk_service_sync "$fx/svc-script-short.sh" "$rd"
  st_bad chk_service_sync "$sc" "$fx/svc-readme-mode.md"
  st_bad chk_service_sync "$sc" "$fx/svc-readme-nokick.md"
  st_bad chk_service_sync "$fx/svc-script-noaa.sh" "$rd"
  st_bad chk_service_sync "$sc" "$fx/svc-readme-noworker.md"
  st_bad chk_service_sync "$sc" "$fx/svc-readme-noaaexec.md"
  st_bad chk_service_sync "$sc" "$fx/svc-readme-nononlocal.md"
  crit 9A-10 readme-in-step chk_service_sync "$sc" "$rd"
  # the install lines of the sandbox script are lines of the README (WB-010 part C)
  st_reset
  st_ok chk_sandbox_sync "$root/scripts/sandbox-check.sh" "$rd"
  st_bad chk_sandbox_sync "$fx/sbx-script-noworker.sh" "$rd"
  st_bad chk_sandbox_sync "$fx/sbx-script-mode.sh" "$rd"
  st_bad chk_sandbox_sync "$root/scripts/sandbox-check.sh" "$fx/svc-readme-noworker.md"
  crit 9A-10 sandbox-in-step chk_sandbox_sync "$root/scripts/sandbox-check.sh" "$rd"
}

s_generator() {
  local f v n vals="" a b c k secdir d out out1 out2 leaked=""
  make_fixtures_once
  if ! make_scratch; then
    gen_reason="$scratch_reason"
  elif [ ! -x "$scratch_dir/scripts/gen-secrets.sh" ]; then
    gen_reason="scripts/gen-secrets.sh not found or not executable"
  fi
  secdir="$scratch_dir/secrets"
  if [ -z "$gen_reason" ]; then
    out1=$(wfile)
    run_cap "$out1" in_scratch scripts/gen-secrets.sh
    [ "$rc" -eq 0 ] || { gen_reason="scripts/gen-secrets.sh exited $rc in a checkout with no secrets/ directory"; show_tail "$out1"; }
  fi
  if [ -n "$gen_reason" ]; then
    bad 4A-27 "$gen_reason" directory
    for n in $secret_names; do bad 4A-27 "$gen_reason" "$n"; done
    bad 4A-27 "$gen_reason" pairwise-different
    bad 4A-28 "$gen_reason"
  else
    # 4A-27 positive: directory 700 owned by the caller, one 644 hex file per secret, pairwise different
    if [ -d "$secdir" ] && [ ! -L "$secdir" ] && [ -O "$secdir" ] && [ "$(path_mode "$secdir")" = 700 ]; then
      ok 4A-27 directory
    else
      bad 4A-27 "secrets/ is not a directory of mode 700 owned by the caller (mode: $(path_mode "$secdir" 2>/dev/null || echo none))" directory
    fi
    for n in $secret_names; do
      f="$secdir/$n"
      if [ ! -f "$f" ] || [ -L "$f" ]; then
        bad 4A-27 "$f is missing or not a regular file" "$n"
      elif [ "$(path_mode "$f")" != 644 ]; then
        bad 4A-27 "$f has mode $(path_mode "$f"), not 644" "$n"
      else
        v=$(<"$f")
        if [ "$n" = wb_database_url ]; then
          # WB-008 A-09: not hex; it is the URL of wb_app_password, with no final newline
          if [ "$v" = "postgres://wb_app:$(<"$secdir/wb_app_password")@postgres:5432/wb" ] && [ "$(wc -c <"$f" | tr -d ' ')" = "${#v}" ] \
            && grep -Eq '^postgres://wb_app:[0-9a-f]{48}@postgres:5432/wb$' <<<"$v"; then
            ok 4A-27 "$n"
          else
            bad 4A-27 "$f is not postgres://wb_app:<content of wb_app_password>@postgres:5432/wb without a final newline" "$n"
          fi
        elif grep -Eq '^[0-9a-f]{32,}$' <<<"$v"; then ok 4A-27 "$n"; else bad 4A-27 "$f does not hold at least 32 hex characters" "$n"; fi
      fi
    done
    a=$(cat "$secdir/wb_pg_superuser_password" 2>/dev/null || true)
    b=$(cat "$secdir/wb_owner_password" 2>/dev/null || true)
    c=$(cat "$secdir/wb_app_password" 2>/dev/null || true)
    k=$(cat "$secdir/wb_master_key" 2>/dev/null || true)
    if [ -n "$a" ] && [ -n "$b" ] && [ -n "$c" ] && [ -n "$k" ] && [ "$a" != "$b" ] && [ "$a" != "$c" ] && [ "$b" != "$c" ] \
      && [ "$k" != "$a" ] && [ "$k" != "$b" ] && [ "$k" != "$c" ]; then
      ok 4A-27 pairwise-different
    else
      bad 4A-27 "the four hex secrets are not four different non-empty values" pairwise-different
    fi
    # 4A-28: a second run leaves every file byte-identical and prints no value
    for n in $secret_names; do vals="$vals$(shasum -a 256 "$secdir/$n" 2>/dev/null | cut -d' ' -f1) "; done
    out2=$(wfile)
    run_cap "$out2" in_scratch scripts/gen-secrets.sh
    d=""
    for n in $secret_names; do d="$d$(shasum -a 256 "$secdir/$n" 2>/dev/null | cut -d' ' -f1) "; done
    for n in $secret_names; do
      grep -qF -f "$secdir/$n" "$out1" "$out2" && leaked="${leaked:+$leaked, }$n"
    done
    if [ "$rc" -ne 0 ]; then
      bad 4A-28 "the second run of scripts/gen-secrets.sh exited $rc"
    elif [ "$vals" != "$d" ]; then
      bad 4A-28 "a secret file changed on the second run"
    elif [ -z "${vals// /}" ]; then
      bad 4A-28 "no secret file to compare"
    elif ! grep -q 'kept' "$out2"; then
      bad 4A-28 "the second run did not report 'kept' for the existing files"
    elif [ -n "$leaked" ]; then
      bad 4A-28 "scripts/gen-secrets.sh printed the value of: $leaked"
    else
      ok 4A-28
    fi
  fi
  # 4A-27 negative cases, each in its own mini tree (the generator finds its root from its own path)
  if [ -n "$gen_reason" ] && [ ! -x "${scratch_dir:-/nonexistent}/scripts/gen-secrets.sh" ]; then
    bad_all "$gen_reason" 4A-27:mode-755-directory 4A-27:git-tracked 4A-27:symlink 4A-27:file-mode-600 4A-27:argument 4A-27:url-mismatch 4A-27:url-from-existing 4A-27:password-length
  else
    gen_negatives
  fi
}

gen_expect_refusal() {  # gen_expect_refusal <case> <mini dir> <expected exit: nonzero|2> <must-name path>
  local out
  out=$(wfile)
  run_cap "$out" "$2/scripts/gen-secrets.sh" ${5:+"$5"}
  if [ "$3" = 2 ]; then
    if [ "$rc" -eq 2 ]; then ok 4A-27 "$1"; else bad 4A-27 "generator exited $rc, expected 2 (usage)" "$1"; fi
  elif [ "$rc" -eq 0 ]; then
    bad 4A-27 "generator exited 0 on the bad layout" "$1"
  elif ! grep -qF -- "$4" "$out"; then
    bad 4A-27 "generator refused but its output does not name $4" "$1"
    show_tail "$out"
  else
    ok 4A-27 "$1"
  fi
}

gen_negatives() {
  local d real out old_sum
  # control: a fresh tree passes
  if ! mini_root; then bad_all "cannot build a fixture tree" 4A-27:mode-755-directory 4A-27:git-tracked 4A-27:symlink 4A-27:file-mode-600 4A-27:argument 4A-27:url-mismatch 4A-27:url-from-existing 4A-27:password-length; return; fi
  d=$mini_dir
  out=$(wfile)
  run_cap "$out" "$d/scripts/gen-secrets.sh"
  if [ "$rc" -ne 0 ]; then
    bad_all "control failed: the generator exits $rc in a fresh fixture tree, so the refusals prove nothing" 4A-27:mode-755-directory 4A-27:git-tracked 4A-27:symlink 4A-27:file-mode-600 4A-27:argument 4A-27:url-mismatch 4A-27:url-from-existing 4A-27:password-length
    show_tail "$out"
    return
  fi
  # mode 755 directory: the same tree, after the passing run, with secrets/ widened
  real=$(cd "$d" && pwd -P)
  chmod 755 "$d/secrets"
  gen_expect_refusal mode-755-directory "$d" nonzero "$real/secrets"
  # tracked secret: a git work tree whose index holds a file under secrets/
  if have git; then
    mini_root && d=$mini_dir
    real=$(cd "$d" && pwd -P)
    git -C "$d" init -q
    out=$(wfile)
    run_cap "$out" "$d/scripts/gen-secrets.sh"
    if [ "$rc" -ne 0 ]; then
      bad 4A-27 "control failed: the generator exits $rc in a fresh git work tree" git-tracked
    else
      git -C "$d" add -f secrets/wb_app_password
      gen_expect_refusal git-tracked "$d" nonzero "$real/secrets"
    fi
  else
    bad 4A-27 "git not found" git-tracked
  fi
  # symlink: secrets/ is a symlink to a perfectly good 700 directory
  mini_root && d=$mini_dir
  real=$(cd "$d" && pwd -P)
  mkdir -m 700 "$d/elsewhere"
  ln -s "$d/elsewhere" "$d/secrets"
  gen_expect_refusal symlink "$d" nonzero "$real/secrets"
  # an existing file of mode 600
  mini_root && d=$mini_dir
  real=$(cd "$d" && pwd -P)
  run_cap "$(wfile)" "$d/scripts/gen-secrets.sh"
  if [ "$rc" -ne 0 ]; then
    bad 4A-27 "control failed: the generator exits $rc in a fresh fixture tree" file-mode-600
  else
    chmod 600 "$d/secrets/wb_owner_password"
    gen_expect_refusal file-mode-600 "$d" nonzero "$real/secrets/wb_owner_password"
  fi
  # an argument is a usage error
  mini_root && d=$mini_dir
  gen_expect_refusal argument "$d" 2 "" extra-argument
  # WB-008 A-09: wb_database_url that does not match wb_app_password is refused, both files are named, nothing is created
  # (the master key is removed first: it must still be missing afterwards), and no value is printed
  mini_root && d=$mini_dir
  real=$(cd "$d" && pwd -P)
  run_cap "$(wfile)" "$d/scripts/gen-secrets.sh"
  if [ "$rc" -ne 0 ]; then
    bad 4A-27 "control failed: the generator exits $rc in a fresh fixture tree" url-mismatch
  else
    rm "$d/secrets/wb_master_key"
    printf '%s' "postgres://wb_app:$(printf '0%.0s' $(seq 1 48))@postgres:5432/wb" >"$d/secrets/wb_database_url"
    out=$(wfile)
    run_cap "$out" "$d/scripts/gen-secrets.sh"
    if [ "$rc" -eq 0 ]; then bad 4A-27 "generator exited 0 with a wb_database_url that does not match wb_app_password" url-mismatch
    elif ! grep -qF -- "$real/secrets/wb_database_url" "$out" || ! grep -qF -- "$real/secrets/wb_app_password" "$out"; then
      bad 4A-27 "generator refused but its output does not name both wb_database_url and wb_app_password" url-mismatch
    elif [ -e "$d/secrets/wb_master_key" ]; then bad 4A-27 "generator refused but created wb_master_key" url-mismatch
    elif grep -qF -f "$d/secrets/wb_app_password" "$out" || grep -qF -f "$d/secrets/wb_database_url" "$out"; then
      bad 4A-27 "generator printed a secret value" url-mismatch
    else ok 4A-27 url-mismatch; fi
  fi
  # an existing wb_app_password that is not hex of at least 32 characters is refused before anything is created
  mini_root && d=$mini_dir
  real=$(cd "$d" && pwd -P)
  run_cap "$(wfile)" "$d/scripts/gen-secrets.sh"
  if [ "$rc" -ne 0 ]; then
    bad 4A-27 "control failed: the generator exits $rc in a fresh fixture tree" password-length
  else
    rm "$d/secrets/wb_master_key" "$d/secrets/wb_database_url"
    printf '%s' "$(printf 'a%.0s' $(seq 1 20))" >"$d/secrets/wb_app_password"
    old_sum=$(cat "$d/secrets/wb_pg_superuser_password" "$d/secrets/wb_owner_password" "$d/secrets/wb_app_password" | shasum -a 256)
    out=$(wfile)
    run_cap "$out" "$d/scripts/gen-secrets.sh"
    if [ "$rc" -ne 1 ]; then bad 4A-27 "generator exited $rc, expected 1, with a wb_app_password of 20 characters" password-length
    elif ! grep -qF -- "$real/secrets/wb_app_password" "$out"; then bad 4A-27 "generator refused but its output does not name wb_app_password" password-length
    elif [ -e "$d/secrets/wb_master_key" ] || [ -e "$d/secrets/wb_database_url" ]; then bad 4A-27 "generator refused but created a file" password-length
    elif [ "$(cat "$d/secrets/wb_pg_superuser_password" "$d/secrets/wb_owner_password" "$d/secrets/wb_app_password" | shasum -a 256)" != "$old_sum" ]; then bad 4A-27 "an existing secret changed" password-length
    elif grep -qF -f "$d/secrets/wb_app_password" "$out"; then bad 4A-27 "generator printed a secret value" password-length
    else ok 4A-27 password-length; fi
  fi
  # an installation with the four older secrets only gets wb_database_url from its existing password, and keeps the rest
  mini_root && d=$mini_dir
  real=$(cd "$d" && pwd -P)
  run_cap "$(wfile)" "$d/scripts/gen-secrets.sh"
  if [ "$rc" -ne 0 ]; then
    bad 4A-27 "control failed: the generator exits $rc in a fresh fixture tree" url-from-existing
  else
    old_sum=$(cat "$d/secrets/wb_pg_superuser_password" "$d/secrets/wb_owner_password" "$d/secrets/wb_app_password" "$d/secrets/wb_master_key" | shasum -a 256)
    rm "$d/secrets/wb_database_url"
    out=$(wfile)
    run_cap "$out" "$d/scripts/gen-secrets.sh"
    if [ "$rc" -ne 0 ]; then bad 4A-27 "generator exited $rc on an installation with the four older secrets" url-from-existing
    elif [ "$(cat "$d/secrets/wb_pg_superuser_password" "$d/secrets/wb_owner_password" "$d/secrets/wb_app_password" "$d/secrets/wb_master_key" | shasum -a 256)" != "$old_sum" ]; then
      bad 4A-27 "an existing secret changed" url-from-existing
    elif [ "$(<"$d/secrets/wb_database_url")" != "postgres://wb_app:$(<"$d/secrets/wb_app_password")@postgres:5432/wb" ] || [ "$(path_mode "$d/secrets/wb_database_url")" != 644 ]; then
      bad 4A-27 "wb_database_url was not made from the existing wb_app_password with mode 644" url-from-existing
    elif grep -qF -f "$d/secrets/wb_app_password" "$out"; then bad 4A-27 "generator printed a secret value" url-from-existing
    else ok 4A-27 url-from-existing; fi
  fi
}

s_ignored() {  # 4A-31
  local n
  if ! have git || ! git -C "$root" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    for n in $secret_names; do bad 4A-31 "$root is not a git work tree" "$n"; done
    return
  fi
  if git -C "$root" check-ignore -q -- scripts/check.sh; then
    for n in $secret_names; do bad 4A-31 "control failed: git check-ignore also matches scripts/check.sh" "$n"; done
    return
  fi
  for n in $secret_names; do
    if git -C "$root" check-ignore -q -- "secrets/$n"; then ok 4A-31 "$n"; else bad 4A-31 "git does not ignore secrets/$n" "$n"; fi
  done
}

# ---------------------------------------------------------------- compose (4A-19 to 4A-26, 4A-29)

compose_kind=""
if have docker && docker compose version >/dev/null 2>&1; then
  compose_kind=plugin
elif have docker-compose; then
  compose_kind=standalone
fi
compose_exec() {  # compose in the scratch tree with a clean environment (no shell value may override .env)
  if [ "$compose_kind" = plugin ]; then
    ( cd "$scratch_dir" && env -u WB_PUBLIC_URL -u WB_HOST_PORT -u WB_NODE_GATEWAY_URL -u WB_HOST_NODE_PORT -u WB_NODE_CONNECTIONS_PER_ADDRESS -u WB_IMAGE_TAG -u COMPOSE_FILE -u COMPOSE_PROJECT_NAME -u COMPOSE_PROFILES -u COMPOSE_ENV_FILES docker compose "$@" )
  else
    ( cd "$scratch_dir" && env -u WB_PUBLIC_URL -u WB_HOST_PORT -u WB_NODE_GATEWAY_URL -u WB_HOST_NODE_PORT -u WB_NODE_CONNECTIONS_PER_ADDRESS -u WB_IMAGE_TAG -u COMPOSE_FILE -u COMPOSE_PROJECT_NAME -u COMPOSE_PROFILES -u COMPOSE_ENV_FILES docker-compose "$@" )
  fi
}

cfg_reason=""
cfg_json=""
cfg_yaml=""
s_compose() {
  local out id
  make_fixtures_once
  cfg_reason=""
  if ! have jq; then
    cfg_reason="jq not found"
  elif [ -n "$gen_reason" ]; then
    cfg_reason="secrets were not generated ($gen_reason)"
  elif [ -z "$compose_kind" ]; then
    cfg_reason="neither 'docker compose' nor 'docker-compose' found"
  elif [ ! -f "$scratch_dir/compose.yaml" ]; then
    cfg_reason="compose.yaml not found"
  elif [ ! -f "$scratch_dir/.env.example" ]; then
    cfg_reason=".env.example not found"
  fi
  if [ -n "$cfg_reason" ]; then
    bad_all "$cfg_reason" 4A-23 4A-24 4A-25 4A-26 4A-29:wb_pg_superuser_password 4A-29:wb_owner_password 4A-29:wb_app_password 4A-29:wb_master_key 4A-29:wb_database_url 4A-21 4A-33
    return
  fi
  cp "$scratch_dir/.env.example" "$scratch_dir/.env"
  # 4A-23
  out=$(wfile)
  run_cap "$out" compose_exec config --quiet
  if [ "$rc" -eq 0 ]; then ok 4A-23; else bad 4A-23 "config --quiet exited $rc"; show_tail "$out"; fi
  # rendered JSON and YAML (used by every other check of this block)
  cfg_json="$work/config.json"
  cfg_yaml="$work/config.yaml"
  if ! compose_exec config --format json >"$cfg_json" 2>"$work/config-json.err" \
    || ! jq -e '.services | type == "object" and length > 0' "$cfg_json" >/dev/null 2>&1; then
    cfg_reason="config --format json failed or has no services"
    bad_all "$cfg_reason" 4A-24 4A-25 4A-26 4A-21 4A-33
  else
    st_reset
    st_ok chk_ports "$fx/good.json"
    st_bad chk_ports "$fx/ports-any.json"
    st_bad chk_ports "$fx/ports-pg.json"
    st_bad chk_ports "$fx/ports-two.json"
    st_bad chk_ports "$fx/ports-node-any.json"
    st_bad chk_ports "$fx/ports-node-missing.json"
    st_bad chk_ports "$fx/ports-node-extra.json"
    st_bad chk_ports "$fx/ports-host.json"
    st_bad chk_ports "$fx/empty.json"
    crit 4A-24 "" chk_ports "$cfg_json"
    st_reset
    st_ok chk_secret_mounts "$fx/good.json"
    st_bad chk_secret_mounts "$fx/sec-owner-on-server.json"
    st_bad chk_secret_mounts "$fx/sec-owner-missing.json"
    st_bad chk_secret_mounts "$fx/sec-key-on-migrate.json"
    st_bad chk_secret_mounts "$fx/sec-key-on-postgres.json"
    st_bad chk_secret_mounts "$fx/sec-key-missing.json"
    st_bad chk_secret_mounts "$fx/sec-key-undefined.json"
    st_bad chk_secret_mounts "$fx/sec-app-on-server.json"
    st_bad chk_secret_mounts "$fx/sec-url-on-migrate.json"
    st_bad chk_secret_mounts "$fx/sec-url-on-postgres.json"
    st_bad chk_secret_mounts "$fx/sec-url-missing.json"
    st_bad chk_secret_mounts "$fx/sec-url-undefined.json"
    st_bad chk_secret_mounts "$fx/sec-six.json"
    st_bad chk_secret_mounts "$fx/sec-url-env-missing.json"
    st_bad chk_secret_mounts "$fx/sec-url-env-wrong.json"
    st_bad chk_secret_mounts "$fx/sec-app-off-postgres.json"
    st_bad chk_secret_mounts "$fx/sec-env-url.json"
    st_bad chk_secret_mounts "$fx/sec-env-url2.json"
    st_bad chk_secret_mounts "$fx/sec-swapped.json"
    st_bad chk_secret_mounts "$fx/empty.json"
    crit 4A-25 "" chk_secret_mounts "$cfg_json"
    st_reset
    st_ok chk_depends "$fx/good.json"
    st_bad chk_depends "$fx/dep-started.json"
    st_bad chk_depends "$fx/dep-missing.json"
    st_bad chk_depends "$fx/dep-pg.json"
    st_bad chk_depends "$fx/empty.json"
    crit 4A-26 "" chk_depends "$cfg_json"
    st_reset
    st_ok chk_healthcheck "$fx/good.json"
    st_bad chk_healthcheck "$fx/hc-none.json"
    st_bad chk_healthcheck "$fx/hc-path.json"
    st_bad chk_healthcheck "$fx/hc-host.json"
    st_bad chk_healthcheck "$fx/hc-port.json"
    crit 4A-21 "" chk_healthcheck "$cfg_json"
    st_reset
    st_ok chk_hardening "$fx/good.json"
    st_bad chk_hardening "$fx/hard-nonewpriv.json"
    st_bad chk_hardening "$fx/hard-nonewpriv2.json"
    st_bad chk_hardening "$fx/hard-capdrop.json"
    st_bad chk_hardening "$fx/hard-capdrop2.json"
    st_bad chk_hardening "$fx/hard-rw.json"
    st_bad chk_hardening "$fx/hard-rw2.json"
    st_bad chk_hardening "$fx/hard-capadd.json"
    st_bad chk_hardening "$fx/hard-priv.json"
    st_bad chk_hardening "$fx/empty.json"
    crit 4A-33 "" chk_hardening "$cfg_json"
  fi
  # 4A-29: no secret value in the output of config (YAML and JSON), per secret
  compose_exec config >"$cfg_yaml" 2>/dev/null || : >"$cfg_yaml"
  for id in $secret_names; do
    if [ ! -s "$cfg_yaml" ] || [ ! -s "$cfg_json" ]; then
      bad 4A-29 "config printed nothing, so the search would be vacuous" "$id"
    elif ! grep -qF "$id" "$cfg_yaml" || ! grep -qF "$id" "$cfg_json"; then
      bad 4A-29 "the config output does not mention $id, so the search would be vacuous" "$id"
    elif [ ! -f "$scratch_dir/secrets/$id" ] || [ "$(wc -c <"$scratch_dir/secrets/$id" | tr -d ' ')" -lt 32 ]; then
      bad 4A-29 "secret file secrets/$id is missing or shorter than 32 characters" "$id"
    elif grep -qF -f "$scratch_dir/secrets/$id" "$cfg_yaml" "$cfg_json"; then
      bad 4A-29 "the value of $id appears in the output of config" "$id"
    else
      ok 4A-29 "$id"
    fi
  done
}

s_images_user_ignore() {  # 4A-19, 4A-20, 4A-22
  make_fixtures_once
  st_reset
  st_ok chk_images_dockerfile "$fx/df-good"
  st_ok chk_images_dockerfile "$fx/df-stage"
  st_bad chk_images_dockerfile "$fx/df-nodigest"
  st_bad chk_images_dockerfile "$fx/df-nodigest2"
  st_bad chk_images_dockerfile "$fx/df-latest"
  st_bad chk_images_dockerfile "$fx/df-notag"
  st_bad chk_images_dockerfile "$fx/df-empty"
  if have jq; then  # the compose fixtures exist only with jq (CR2)
    st_ok chk_images_compose "$fx/good.json"
    st_bad chk_images_compose "$fx/img-nodigest.json"
    st_bad chk_images_compose "$fx/img-notag.json"
    st_bad chk_images_compose "$fx/img-latest.json"
    st_bad chk_images_compose "$fx/img-extra.json"
    st_bad chk_images_compose "$fx/empty.json"
  fi
  # both halves must hold; the compose half needs the rendered configuration
  if ! have jq; then
    bad 4A-19 "jq not found (the compose half reads the rendered configuration with jq)"
  elif [ -z "$cfg_json" ] || [ -n "$cfg_reason" ]; then
    if chk_images_dockerfile "$root/Dockerfile" && [ -z "$st_msg" ]; then
      bad 4A-19 "Dockerfile half passes, compose half not checked: ${cfg_reason:-no rendered configuration}"
    else
      bad 4A-19 "${st_msg:+checker self-test failed: $st_msg; }${reason:+$reason; }compose half not checked: ${cfg_reason:-no rendered configuration}"
    fi
  else
    crit 4A-19 "" both_images
  fi
  # 4A-20
  st_reset
  st_ok chk_user "$fx/df-good"
  st_ok chk_user "$fx/df-stage"
  st_bad chk_user "$fx/df-user0"
  st_bad chk_user "$fx/df-username"
  st_bad chk_user "$fx/df-user00"
  st_bad chk_user "$fx/df-lastroot"
  st_bad chk_user "$fx/df-nofinaluser"
  crit 4A-20 "" chk_user "$root/Dockerfile"
  # 4A-22
  st_reset
  st_ok chk_dockerignore "$fx/di-good"
  st_bad chk_dockerignore "$fx/di-rootonly"
  st_bad chk_dockerignore "$fx/di-notarget"
  st_bad chk_dockerignore "$fx/di-nosecrets"
  st_bad chk_dockerignore "$fx/di-noenv"
  st_bad chk_dockerignore "$fx/di-order"
  st_bad chk_dockerignore "$fx/di-noexample"
  st_bad chk_dockerignore "$fx/di-reinclude"
  st_bad chk_dockerignore "$fx/di-bang"
  local p
  for p in .git target secrets .env .env.example; do
    one_ignore_path "$p"
  done
}
both_images() {
  chk_images_dockerfile "$root/Dockerfile" || return 1
  chk_images_compose "$cfg_json"
}
one_ignore_path() {  # 4A-22 per path: the self-test is shared, the verdict is per path
  local p=$1 nested=""
  # a nested file of the same kind must be excluded as well (SEC L-2): apps/web/.env.local, a secrets/ directory
  case "$p" in
    .env) nested=apps/web/.env.local ;;
    secrets) nested=apps/web/secrets/wb_app_password ;;
  esac
  if [ -n "$st_msg" ]; then bad 4A-22 "checker self-test failed: $st_msg" "$p"; return; fi
  if [ ! -f "$root/.dockerignore" ]; then bad 4A-22 ".dockerignore not found" "$p"; return; fi
  if [ "$p" = .env.example ]; then
    if di_excluded "$root/.dockerignore" "$p"; then bad 4A-22 ".dockerignore excludes .env.example" "$p"; else ok 4A-22 "$p"; fi
  elif [ -n "$nested" ] && ! di_excluded "$root/.dockerignore" "$nested"; then
    bad 4A-22 ".dockerignore does not exclude the nested $nested" "$p"
  elif di_excluded "$root/.dockerignore" "$p"; then
    ok 4A-22 "$p"
  else
    bad 4A-22 ".dockerignore does not exclude $p" "$p"
  fi
}

# ---------------------------------------------------------------- 4A-30

s_lf() {
  local f miss="" cr="" list required
  make_fixtures_once
  st_reset
  st_ok chk_no_cr "$fx/lf.txt"
  st_bad chk_no_cr "$fx/crlf.txt"
  st_bad chk_no_cr "$fx/no-such-file"
  # the files of the ticket: the tracked and untracked (not ignored) files of these paths, plus a short list of names
  # that must exist (a file that is not there is not listed by git, so it needs its own name)
  required="deny.toml deploy/data-licences.md Dockerfile .dockerignore deploy/wb-entrypoint.sh deploy/postgres-init/10-wb-roles.sh compose.yaml .env.example .gitignore scripts/gen-secrets.sh .github/workflows/ci.yml scripts/ci-linux-setup.sh scripts/check-extra.sh scripts/pipeline-check.sh scripts/stack-check.sh deploy/README.md scripts/check.sh scripts/pg-test-cluster.sh scripts/root-refusal-check.sh scripts/service-check.sh scripts/switch-texts.sh deploy/service/README.md deploy/service/wb-daemon.user.service deploy/service/wb-daemon.system.service deploy/service/wb-daemon.plist docs/specs/WB-004.md docs/specs/WB-004-tasks.md docs/p0/00-gaps.md docs/p0/10-implementation-plan-acceptance-tests.md"
  if have git && git -C "$root" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    list=$(git -C "$root" ls-files -co --exclude-standard -- deny.toml Dockerfile .dockerignore .gitignore compose.yaml .env.example deploy .github scripts 'docs/specs/WB-004*.md' 'docs/adr/0021-*.md' 'docs/adr/0022-*.md')
  else
    list=""
    miss="git not found or $root is not a git work tree (the file list comes from git ls-files); "
  fi
  # a name that git lists but that is deleted in the work tree (not yet committed) is no defect: only the required names
  # must exist
  for f in $required $list; do
    if [ ! -f "$root/$f" ]; then
      case " $required " in *" $f "*) miss="${miss:+$miss, }$f" ;; esac
    elif grep -q $'\r' "$root/$f"; then cr="${cr:+$cr, }$f"; fi
  done
  if [ -n "$st_msg" ]; then bad 4A-30 "checker self-test failed: $st_msg"
  elif [ -n "$miss$cr" ]; then bad 4A-30 "${miss:+file(s) not found: $miss. }${cr:+carriage return in: $cr}"
  else ok 4A-30; fi
}

# ---------------------------------------------------------------- 7A-01..06 (WB-007 area A, Chrome on Linux x86_64)

# Text checks of scripts/ci-linux-setup.sh. Comment lines are ignored. 7A-07 is not here: shellcheck and actionlint
# of the changed script run through check-extra.sh workflow-lint (s_lint covers the script list).
cs_lines() {  # cs_lines <file> <ERE> [i]: "<line number>" of every non-comment line that matches (i: ignore case)
  grep -n${3:+i}E -- "$2" "$1" | grep -Ev '^[0-9]+:[[:space:]]*#' | cut -d: -f1 || true
}
cs_first() { cs_lines "$@" | head -n1; }
cs_last() { cs_lines "$@" | tail -n1; }
cs_count() { cs_lines "$@" | grep -c . || true; }

cs_install_re='apt-get install .*google-chrome-stable'
# shellcheck disable=SC2016  # the patterns match a literal $
cs_keyring_re='^[[:space:]]*install -m 0644 "\$chrome_tmp/pinned\.gpg" "\$chrome_keyring"[[:space:]]*$'
# shellcheck disable=SC2016
cs_bypass_re='trusted=yes|allow-unauthenticated|allow-insecure|AllowInsecureRepositories|AllowDowngradeToInsecure|dpkg +(-i|--install)|\.deb([^A-Za-z0-9]|$)|apt-key'
# shellcheck disable=SC2016
cs_compare_re='\[ +"\$[a-z_]+" += +"\$chrome_key_fpr" +\] +\|\| +fail '

# shellcheck disable=SC2016  # the patterns match a literal $
chk_cs_no_playwright() {  # 7A-01
  chk_file "$1" || return 1
  if [ -n "$(cs_first "$1" '(playwright|\$pw).*install[^#]*[[:space:]]chrome([[:space:]]|$)')" ]; then
    reason="$1 installs Chrome with Playwright (unsigned installer); use the pinned apt repository"
    return 1
  fi
}
chk_cs_bypass() {  # 7A-01 case bypass: no way around the signed repository in any non-comment line of the script
  chk_file "$1" || return 1
  local l
  l=$(cs_first "$1" "$cs_bypass_re" i)
  [ -z "$l" ] || { reason="$1 line $l uses a way around the signed repository (trusted=yes, allow-unauthenticated, allow-insecure, AllowInsecureRepositories, AllowDowngradeToInsecure, dpkg -i, a .deb file or apt-key)"; return 1; }
}
# shellcheck disable=SC2016  # the patterns match a literal $
chk_cs_source() {  # 7A-02, case source: one signed-by source entry, whose keyring the script writes
  chk_file "$1" || return 1
  [ "$(cs_count "$1" 'signed-by=')" -eq 1 ] || { reason="$1 must have exactly one apt source entry with signed-by="; return 1; }
  [ -n "$(cs_first "$1" 'signed-by=\$chrome_keyring\]')" ] || { reason="the signed-by= entry of $1 does not name \$chrome_keyring"; return 1; }
  [ "$(cs_count "$1" '^[[:space:]]*chrome_keyring=/etc/apt/keyrings/[A-Za-z0-9._-]+\.gpg$')" -eq 1 ] || { reason="$1 must set chrome_keyring once, to a file under /etc/apt/keyrings"; return 1; }
  [ -n "$(cs_first "$1" "$cs_keyring_re")" ] || { reason="$1 does not install the pinned key into \$chrome_keyring"; return 1; }
}
# shellcheck disable=SC2016  # the patterns match a literal $
chk_cs_onedeb() {  # 7A-02 case one-source: exactly one "deb " source line, and it is the signed-by= one
  chk_file "$1" || return 1
  local n l
  n=$(cs_count "$1" '(^|["'"'"'[:space:]=])deb(-src)? ')
  [ "$n" -eq 1 ] || { reason="$1 has $n apt source line(s) ('deb ...'), need exactly 1"; return 1; }
  l=$(cs_first "$1" '(^|["'"'"'[:space:]=])deb(-src)? ')
  [ "$l" = "$(cs_first "$1" 'signed-by=\$chrome_keyring\]')" ] || { reason="the one 'deb ' line of $1 (line $l) is not the signed-by=\$chrome_keyring one"; return 1; }
}
chk_cs_fprset() {  # 7A-02, case fingerprint set: one pinned constant, and it is compared
  chk_file "$1" || return 1
  [ "$(cs_count "$1" '^[[:space:]]*chrome_key_fpr=')" -eq 1 ] || { reason="$1 must set the pinned constant chrome_key_fpr once"; return 1; }
  [ -n "$(cs_first "$1" "$cs_compare_re")" ] || { reason="$1 does not compare the key file against chrome_key_fpr"; return 1; }
}
# shellcheck disable=SC2016  # the patterns match a literal $
chk_cs_compare() {  # 7A-03: exact comparison (twice: downloaded and exported file) with fail, before keyring and install
  chk_file "$1" || return 1
  local n last kr inst ex
  n=$(cs_count "$1" "$cs_compare_re")
  [ "$n" -ge 2 ] || { reason="$1 has $n exact comparison(s) '[ \"\$x\" = \"\$chrome_key_fpr\" ] || fail', need 2 (downloaded and exported key file; 'contains' does not count)"; return 1; }
  last=$(cs_last "$1" "$cs_compare_re")
  kr=$(cs_first "$1" "$cs_keyring_re")
  inst=$(cs_first "$1" "$cs_install_re")
  [ -n "$kr" ] && [ -n "$inst" ] || { reason="$1 has no keyring install or no apt-get install of google-chrome-stable"; return 1; }
  [ "$last" -lt "$kr" ] || { reason="a fingerprint comparison of $1 (line $last) is not before the keyring install (line $kr)"; return 1; }
  [ "$kr" -lt "$inst" ] || { reason="the keyring install of $1 (line $kr) is not before the Chrome install (line $inst)"; return 1; }
  ex=$(cs_first "$1" '^[[:space:]]*got_fprs=.*chrome_primary_fprs "\$chrome_tmp/pinned\.gpg"')
  [ -n "$ex" ] && [ "$ex" -lt "$kr" ] || { reason="$1 does not read the fingerprints of \$chrome_tmp/pinned.gpg (the file that is installed) before the keyring install"; return 1; }
}
# shellcheck disable=SC2016  # the patterns match a literal $
chk_cs_sources() {  # 7A-02 case second-source (M-2): own list name, package opt-out, hard fail on another source, no swallowed update
  chk_file "$1" || return 1
  local inst opt oth fl up
  [ "$(cs_count "$1" '^[[:space:]]*chrome_list=/etc/apt/sources\.list\.d/wb-google-chrome\.list([[:space:]]|$)')" -eq 1 ] \
    || { reason="$1 must set chrome_list once, to /etc/apt/sources.list.d/wb-google-chrome.list (a name the Chrome package ignores)"; return 1; }
  [ "$(cs_count "$1" '^[[:space:]]*chrome_list=')" -eq 1 ] || { reason="$1 sets chrome_list more than once"; return 1; }
  inst=$(cs_first "$1" "$cs_install_re")
  [ -n "$inst" ] || { reason="$1 has no apt-get install of google-chrome-stable"; return 1; }
  opt=$(cs_first "$1" 'repo_add_once="false".*>/etc/default/google-chrome')
  [ -n "$opt" ] && [ "$opt" -lt "$inst" ] || { reason="$1 does not write repo_add_once=\"false\" to /etc/default/google-chrome before the Chrome install"; return 1; }
  oth=$(cs_first "$1" '^[[:space:]]*other_sources=.*grep .*dl\\\.google\\\.com/linux/chrome.* /etc/apt/sources\.list /etc/apt/sources\.list\.d ')
  fl=$(cs_first "$1" '^[[:space:]]*\[ -z "\$other_sources" \] \|\| fail ')
  [ -n "$oth" ] && [ -n "$fl" ] && [ "$oth" -gt "$inst" ] && [ "$fl" -gt "$oth" ] \
    || { reason="$1 has no hard fail (grep over /etc/apt/sources.list and /etc/apt/sources.list.d, then '[ -z \"\$other_sources\" ] || fail') after the Chrome install"; return 1; }
  [ -z "$(cs_first "$1" 'apt-get update.*\|\|')" ] || { reason="$1 swallows the failure of an apt-get update ('||')"; return 1; }
  up=$(cs_last "$1" '^[[:space:]]*apt-get update$')
  [ -n "$up" ] && [ "$up" -gt "$fl" ] || { reason="$1 has no apt-get update after the second-source check"; return 1; }
}
chk_cs_pinned() {  # 7A-04: the constant holds 40 upper-case hex digits (a placeholder fails)
  chk_file "$1" || return 1
  local v
  v=$(sed -n 's/^[[:space:]]*chrome_key_fpr=//p' "$1" | head -n1)
  grep -Eq '^[0-9A-F]{40}$' <<<"$v" || { reason="chrome_key_fpr in $1 is '$v', not 40 upper-case hex digits (placeholder?)"; return 1; }
}
chk_cs_version() {  # 7A-05
  chk_file "$1" || return 1
  local v inst
  v=$(cs_first "$1" '^[[:space:]]*google-chrome --version[[:space:]]*$')
  inst=$(cs_first "$1" "$cs_install_re")
  [ -n "$v" ] && [ -n "$inst" ] || { reason="$1 has no 'google-chrome --version' line (printed, no redirect) or no Chrome install"; return 1; }
  [ "$v" -gt "$inst" ] || { reason="'google-chrome --version' in $1 (line $v) is not after the Chrome install (line $inst)"; return 1; }
}
# shellcheck disable=SC2016  # the patterns match a literal $
chk_cs_branch() {  # 7A-06: Chrome apt code only in the x86_64 branch; the aarch64 branch keeps its SKIPPED line
  chk_file "$1" || return 1
  local r inb ins skp out
  r=$(awk '
    /^if \[ "\$arch" = x86_64 \]; then$/ { st = 1; next }
    st == 1 && /^else$/ { st = 2; next }
    st >= 1 && /^fi$/ { st = 3; next }
    /^[[:space:]]*#/ { next }
    st == 1 { if ($0 ~ /apt-get install .*google-chrome-stable/) ins = 1; next }
    $0 ~ /google-chrome|chrome_|dl\.google\.com|gpg/ && !/SKIPPED/ { out++ }
    st == 2 && /SKIPPED/ { skp = 1 }
    END { printf "%d %d %d %d\n", (st == 3), ins + 0, skp + 0, out + 0 }' "$1")
  read -r inb ins skp out <<<"$r"
  [ "$inb" = 1 ] || { reason="$1 has no 'if [ \"\$arch\" = x86_64 ]; then ... else ... fi' block"; return 1; }
  [ "$ins" = 1 ] || { reason="the x86_64 branch of $1 does not install google-chrome-stable"; return 1; }
  [ "$skp" = 1 ] || { reason="the aarch64 branch of $1 lost its SKIPPED line"; return 1; }
  [ "$out" = 0 ] || { reason="$out line(s) of Chrome apt or gpg code in $1 are outside the x86_64 branch"; return 1; }
}

# mutant <name> <sed|awk> <program text>: a changed copy of the script in $work/cs-mut; the mutation must change it
cs_real=scripts/ci-linux-setup.sh
cs_mut_dir=""
mutant() {
  local name=$1 tool=$2 prog=$3
  if [ "$tool" = sed ]; then sed -e "$prog" "$root/$cs_real" >"$cs_mut_dir/$name"; else awk "$prog" "$root/$cs_real" >"$cs_mut_dir/$name"; fi \
    || { st_msg="${st_msg:+$st_msg; }mutation $name could not be made"; return 0; }
  ! cmp -s "$root/$cs_real" "$cs_mut_dir/$name" || st_msg="${st_msg:+$st_msg; }mutation $name did not change the script"
}

mutant_ins() {  # mutant_ins <name> <line>: the line is inserted after the Chrome apt-get install (no backslash in the text)
  local name=$1 text=$2
  awk -v t="$text" '{ print } /apt-get install .*google-chrome-stable/ && !d { print t; d = 1 }' "$root/$cs_real" >"$cs_mut_dir/$name" \
    || { st_msg="${st_msg:+$st_msg; }mutation $name could not be made"; return 0; }
  ! cmp -s "$root/$cs_real" "$cs_mut_dir/$name" || st_msg="${st_msg:+$st_msg; }mutation $name did not change the script"
}

# shellcheck disable=SC2016  # the mutation programs hold a literal $
s_chrome() {
  local m="" mu real="$root/$cs_real"
  new_tmp || { bad_all "cannot create a scratch directory" 7A-01 7A-01:bypass 7A-02:source 7A-02:one-source 7A-02:second-source 7A-02:fingerprint 7A-03 7A-04 7A-05 7A-06; return; }
  cs_mut_dir=$new_tmp_dir
  # mutants of the real script; the control (the real script passes) is the crit call itself
  st_reset
  mutant pw-chrome awk '{ print } /^[[:space:]]*"\$pw" install-deps / { print "\"$pw\" install --with-deps chrome" }'
  mutant pw-chrome2 awk '{ print } /^[[:space:]]*"\$pw" install-deps / { print "npx playwright install chrome" }'
  mutant no-signed-by sed 's/ signed-by=\$chrome_keyring//'
  mutant no-keyring-install sed '/^[[:space:]]*install -m 0644 .*"\$chrome_keyring"[[:space:]]*$/d'
  mutant no-fpr sed '/^[[:space:]]*chrome_key_fpr=/d'
  mutant no-compare-dl awk '/"\$chrome_key_fpr" \] \|\| fail / && !d { d = 1; next } { print }'
  mutant no-compare sed '/"\$chrome_key_fpr" \] || fail /d'
  mutant loose sed 's/\[ "\$got_fprs" = "\$chrome_key_fpr" \]/[[ "$got_fprs" == *"$chrome_key_fpr"* ]]/'
  mutant after awk '/"\$chrome_key_fpr" \] \|\| fail / { held = held $0 "\n"; next } { print } /apt-get install .*google-chrome-stable/ { printf "%s", held }'
  mutant placeholder sed 's/^\([[:space:]]*chrome_key_fpr=\).*/\1NOT_A_FINGERPRINT/'
  mutant raw-key sed 's#^\([[:space:]]*install -m 0644 \)"\$chrome_tmp/pinned\.gpg"#\1"$chrome_tmp/key.pub"#'
  mutant exported-unchecked sed 's#^\([[:space:]]*got_fprs=.*chrome_primary_fprs \)"\$chrome_tmp/pinned\.gpg"#\1"$chrome_tmp/key.pub"#'
  mutant trusted-yes sed 's/arch=amd64 signed-by/arch=amd64 trusted=yes signed-by/'
  mutant allow-unauth sed 's/google-chrome-stable$/google-chrome-stable --allow-unauthenticated/'
  mutant allow-insecure sed 's/^  apt-get update$/  apt-get update --allow-insecure-repositories/'
  mutant_ins acquire-insecure '  apt-get update -o Acquire::AllowInsecureRepositories=true'
  mutant_ins acquire-downgrade '  apt-get update -o Acquire::AllowDowngradeToInsecureRepositories=true'
  mutant_ins dpkg-only '  dpkg -i /tmp/x'
  mutant_ins deb-url '  curl -fsSLO https://example.invalid/chrome.deb'
  mutant_ins deb-dpkg '  curl -fsSLO https://example.invalid/chrome.deb && dpkg -i chrome.deb'
  mutant_ins apt-key '  apt-key add /tmp/x'
  mutant_ins echo-deb-trusted '  echo "deb [arch=amd64 trusted=yes] https://example.invalid/ stable main" >>"$chrome_list"'
  mutant_ins echo-deb '  echo "deb [arch=amd64] https://example.invalid/ stable main" >>/etc/apt/sources.list'
  mutant list-name sed 's#wb-google-chrome\.list#google-chrome.list#'
  mutant no-optout sed '/repo_add_once=/d'
  mutant optout-after awk '/repo_add_once=/ { held = $0; next } { print } /apt-get install .*google-chrome-stable/ { print held }'
  mutant no-hardfail sed '/^[[:space:]]*\[ -z "\$other_sources" \] || fail /d'
  mutant soft-fail sed 's/^\([[:space:]]*\[ -z "\$other_sources" \] || \)fail /\1echo /'
  mutant narrow-grep sed 's# /etc/apt/sources\.list\.d 2># 2>#'
  mutant swallow-update sed 's/^  apt-get update$/  apt-get update || true/'
  mutant no-version sed '/^[[:space:]]*google-chrome --version/d'
  mutant devnull sed 's#^\([[:space:]]*google-chrome --version\)#\1 >/dev/null#'
  mutant outside awk '/^echo "ci-linux-setup: done"/ { print "gpg --version" } { print }'
  mutant else-install awk '/SKIPPED/ { print "  apt-get install -y google-chrome-stable" } { print }'
  mutant no-skipped sed '/SKIPPED/d'
  mutant no-branch sed 's/^if \[ "\$arch" = x86_64 \]; then$/if true; then/'
  m=$st_msg
  local d=$cs_mut_dir

  st_reset; st_bad chk_cs_no_playwright "$d/pw-chrome"; st_bad chk_cs_no_playwright "$d/pw-chrome2"
  [ -z "$m" ] || st_msg="${st_msg:+$st_msg; }$m"
  crit 7A-01 "" chk_cs_no_playwright "$real"
  st_reset
  for mu in trusted-yes allow-unauth allow-insecure acquire-insecure acquire-downgrade dpkg-only deb-url deb-dpkg apt-key echo-deb-trusted; do
    st_bad chk_cs_bypass "$d/$mu"
  done
  [ -z "$m" ] || st_msg="${st_msg:+$st_msg; }$m"
  crit 7A-01 bypass chk_cs_bypass "$real"

  st_reset; st_bad chk_cs_source "$d/no-signed-by"; st_bad chk_cs_source "$d/no-keyring-install"; st_bad chk_cs_source "$d/raw-key"
  [ -z "$m" ] || st_msg="${st_msg:+$st_msg; }$m"
  crit 7A-02 source chk_cs_source "$real"
  st_reset; st_bad chk_cs_onedeb "$d/echo-deb"; st_bad chk_cs_onedeb "$d/echo-deb-trusted"; st_bad chk_cs_onedeb "$d/no-signed-by"
  [ -z "$m" ] || st_msg="${st_msg:+$st_msg; }$m"
  crit 7A-02 one-source chk_cs_onedeb "$real"
  st_reset
  for mu in list-name no-optout optout-after no-hardfail soft-fail narrow-grep swallow-update; do
    st_bad chk_cs_sources "$d/$mu"
  done
  [ -z "$m" ] || st_msg="${st_msg:+$st_msg; }$m"
  crit 7A-02 second-source chk_cs_sources "$real"
  st_reset; st_bad chk_cs_fprset "$d/no-fpr"; st_bad chk_cs_fprset "$d/no-compare"
  [ -z "$m" ] || st_msg="${st_msg:+$st_msg; }$m"
  crit 7A-02 fingerprint chk_cs_fprset "$real"

  st_reset; st_bad chk_cs_compare "$d/no-compare"; st_bad chk_cs_compare "$d/no-compare-dl"; st_bad chk_cs_compare "$d/loose"; st_bad chk_cs_compare "$d/after"; st_bad chk_cs_compare "$d/exported-unchecked"; st_bad chk_cs_compare "$d/raw-key"
  [ -z "$m" ] || st_msg="${st_msg:+$st_msg; }$m"
  crit 7A-03 "" chk_cs_compare "$real"

  st_reset; st_bad chk_cs_pinned "$d/placeholder"; st_bad chk_cs_pinned "$d/no-fpr"
  [ -z "$m" ] || st_msg="${st_msg:+$st_msg; }$m"
  crit 7A-04 "" chk_cs_pinned "$real"

  st_reset; st_bad chk_cs_version "$d/no-version"; st_bad chk_cs_version "$d/devnull"
  [ -z "$m" ] || st_msg="${st_msg:+$st_msg; }$m"
  crit 7A-05 "" chk_cs_version "$real"

  st_reset; st_bad chk_cs_branch "$d/outside"; st_bad chk_cs_branch "$d/else-install"; st_bad chk_cs_branch "$d/no-skipped"; st_bad chk_cs_branch "$d/no-branch"
  [ -z "$m" ] || st_msg="${st_msg:+$st_msg; }$m"
  crit 7A-06 "" chk_cs_branch "$real"
}

# ---------------------------------------------------------------- 7B-01..06 (WB-007 part B, the web stage of the Dockerfile)

# Text checks of Dockerfile, .dockerignore and the rendered compose configuration (ADR-0025). A Dockerfile check
# reads one stage at a time through df_stage (comment lines and the other stages are blanked, so line numbers stay
# those of the file) and matches commands as tokens, so `.npmrc`, `npm_config_offline` or `/tmp/npm-cache` are not
# `npm` and an echo text is not a command. Each check proves itself on mutants of the real file (each must be
# rejected; a mutation that changes nothing is a failure of the self-test); the control is the real file passing.

df_stage() {  # df_stage <file> <web|last>: the lines of that stage, everything else (FROM lines, comments) blanked
  awk -v want="$2" '
    { l[NR] = $0 }
    END {
      for (i = 1; i <= NR; i++) if (l[i] ~ /^[Ff][Rr][Oo][Mm][[:space:]]/) nf++
      for (i = 1; i <= NR; i++) {
        if (l[i] ~ /^[Ff][Rr][Oo][Mm][[:space:]]/) {
          idx++
          cur = (want == "last") ? (idx == nf) : (tolower(l[i]) ~ ("[[:space:]]as[[:space:]]+" want "[[:space:]]*$"))
          print ""
        } else if (cur && l[i] !~ /^[[:space:]]*#/) print l[i]
        else print ""
      }
    }' "$1"
}
df_at() {  # df_at <text> <ERE> [last]: line number of the first (or last) matching line, empty when none
  if [ "${3:-}" = last ]; then
    { grep -nE -- "$2" <<<"$1" | tail -n 1 | cut -d: -f1; } || true
  else
    { grep -nE -- "$2" <<<"$1" | head -n 1 | cut -d: -f1; } || true
  fi
}
df_count() { { grep -cE -- "$2" <<<"$1"; } || true; }  # df_count <text> <ERE>
df_line() { sed -n "${2}p" <<<"$1"; }                 # df_line <text> <line number>
df_has() { grep -Eq -- "$3" <<<"$(df_line "$1" "$2")"; }  # df_has <text> <line number> <ERE>: that line matches

# mut_make <src> <dir> <name> <sed|awk> <program>: <dir>/<name> is a changed copy of <src>; a no-op is a self-test failure
mut_make() {
  local src=$1 dir=$2 name=$3 tool=$4 prog=$5
  if [ "$tool" = sed ]; then sed -e "$prog" "$src" >"$dir/$name"; else awk "$prog" "$src" >"$dir/$name"; fi \
    || { st_msg="${st_msg:+$st_msg; }mutation $name could not be made"; return 0; }
  ! cmp -s "$src" "$dir/$name" || st_msg="${st_msg:+$st_msg; }mutation $name did not change $(basename "$src")"
}

chk_df_stages() {  # 7B-01
  chk_file "$1" || return 1
  local list n i1 n1 i2 n2 i3 n3 img
  list=$(awk 'toupper($1) == "FROM" { i = 2; while ($i ~ /^--/) i++; nm = ""; if (toupper($(i + 1)) == "AS") nm = tolower($(i + 2)); print $i " " nm }' "$1")
  n=$(df_count "$list" .)
  [ "$n" -eq 3 ] || { reason="$1 has $n FROM lines, need exactly 3 stages (build, web, runtime)"; return 1; }
  { read -r i1 n1; read -r i2 n2; read -r i3 n3; } <<<"$list"
  [ "$n1" = build ] || { reason="the first stage of $1 is '$n1', not build"; return 1; }
  [ "$n2" = web ] || { reason="the second stage of $1 is '$n2', not web"; return 1; }
  [ -z "$n3" ] || { reason="the last stage of $1 is named '$n3'; it stays unnamed"; return 1; }
  [ "$i2" = "$i3" ] || { reason="the web stage image ($i2) is not the runtime stage image ($i3)"; return 1; }
  for img in "$i1" "$i2" "$i3"; do
    case "$img" in
      node | node:* | node@* | */node | */node:* | */node@*) reason="a FROM of $1 names a node image ($img)"; return 1 ;;
    esac
  done
}

# the two pin lines of ci-linux-setup.sh and of the web stage, as text: "<version>-<arch>) node_sha256=<64 hex> ;;"
df_pin_re='^[[:space:]]*[0-9][0-9.]*-(x64|arm64)\) node_sha256=[0-9a-f]{64} ;;'
df_pins() {  # df_pins <text>
  { grep -E "$df_pin_re" <<<"$1" | sed 's/^[[:space:]]*//; s/[[:space:]]*;;.*$/ ;;/' | sort; } || true
}
chk_df_nodepin() {  # 7B-02: chk_df_nodepin <Dockerfile> <ci-linux-setup.sh> <.nvmrc>
  chk_file "$1" || return 1
  chk_file "$2" || return 1
  chk_file "$3" || return 1
  local web ci_pins df_p v l first star chk tarx run
  web=$(df_stage "$1" web)
  ci_pins=$(df_pins "$(cat "$2")")
  [ "$(df_count "$ci_pins" .)" -eq 2 ] || { reason="$2 does not hold exactly two node_sha256 case lines (x64 and arm64)"; return 1; }
  df_p=$(df_pins "$web")
  [ "$df_p" = "$ci_pins" ] || { reason="the node_sha256 case lines of the web stage of $1 differ from those of $2 (version, arch or value)"; return 1; }
  v=$(tr -d '[:space:]' <"$3")
  while IFS= read -r l; do
    [ "${l%%-*}" = "$v" ] || { reason="the Node version of the pins ('${l%%-*}') is not the one of $3 ('$v')"; return 1; }
  done <<<"$df_p"
  first=$(df_at "$web" "$df_pin_re")
  star=$(grep -nE '^[[:space:]]*\*\)' <<<"$web" | cut -d: -f1 | awk -v p="$first" '$1 + 0 > p + 0 { print; exit }')
  [ -n "$star" ] || { reason="the web stage of $1 has no '*)' branch after the pins"; return 1; }
  df_has "$web" "$star" 'exit[[:space:]]+[1-9]' || { reason="the '*)' branch of the pins in $1 (line $star) does not exit non-zero"; return 1; }
  chk=$(df_at "$web" 'sha256sum[[:space:]]+-c')
  tarx=$(df_at "$web" '(^|[^A-Za-z0-9_-])tar[[:space:]]+(-[A-Za-z-]*x|--extract|x)')
  [ -n "$chk" ] || { reason="the web stage of $1 has no 'sha256sum -c'"; return 1; }
  [ -n "$tarx" ] || { reason="the web stage of $1 has no 'tar -x'"; return 1; }
  # shellcheck disable=SC2016  # the pattern matches a literal $
  df_has "$web" "$chk" 'node_sha256' || { reason="the 'sha256sum -c' line of $1 (line $chk) does not use \$node_sha256"; return 1; }
  [ "$chk" -lt "$tarx" ] || { reason="'sha256sum -c' (line $chk) is not before the first 'tar -x' (line $tarx) in $1"; return 1; }
  # the check must be able to stop the build: the RUN has `set -eu` first (dash has no pipefail, so the last command of the
  # pipe decides) and the check line has no `||` (security review M-1)
  run=$(awk -v p="$first" 'NR <= p + 0 && /^RUN[[:space:]]/ { r = $0 } END { print r }' <<<"$web")
  grep -Eq '^RUN[[:space:]]+set[[:space:]]+-eu([;[:space:]]|$)' <<<"$run" || { reason="the RUN of the Node download in $1 does not start with 'set -eu'"; return 1; }
  ! df_has "$web" "$chk" '\|\|' || { reason="the 'sha256sum -c' line of $1 (line $chk) has '||', which can swallow a failed check"; return 1; }
}

df_npm_re='(^|[[:space:];&|(/])npm[[:space:]]+'
chk_df_npm() {  # 7B-03
  chk_file "$1" || return 1
  local web lock rcl first subs ci_l run_l after l
  web=$(df_stage "$1" web)
  lock=$(df_at "$web" '^COPY[[:space:]].*package-lock\.json')
  rcl=$(df_at "$web" '^COPY[[:space:]].*[[:space:]]\.npmrc([[:space:]]|$)')
  first=$(df_at "$web" "$df_npm_re")
  [ -n "$first" ] || { reason="the web stage of $1 has no npm command"; return 1; }
  [ -n "$lock" ] && [ "$lock" -lt "$first" ] || { reason="package-lock.json is not copied before the first npm command (line $first) in the web stage of $1"; return 1; }
  [ -n "$rcl" ] && [ "$rcl" -lt "$first" ] || { reason=".npmrc is not copied before the first npm command (line $first) in the web stage of $1"; return 1; }
  subs=$({ grep -oE "${df_npm_re}[A-Za-z-]+" <<<"$web" | sed -E 's/^.*npm[[:space:]]+//' | tr '\n' ' ' | sed 's/ $//'; } || true)
  [ "$subs" = "ci run" ] || { reason="the npm commands of the web stage of $1 are '$subs', need exactly 'ci' then 'run'"; return 1; }
  [ -z "$(df_at "$web" '(^|[[:space:];&|(])npx([[:space:]]|$)')" ] || { reason="the web stage of $1 runs npx"; return 1; }
  ci_l=$(df_at "$web" "${df_npm_re}ci([[:space:]]|\$)")
  run_l=$(df_at "$web" "${df_npm_re}run[[:space:]]+build([[:space:]]|\$)")
  [ -n "$ci_l" ] && [ -n "$run_l" ] && [ "$ci_l" -lt "$run_l" ] || { reason="the web stage of $1 has no 'npm ci' followed by 'npm run build'"; return 1; }
  df_has "$web" "$ci_l" '(^|[[:space:]])--ignore-scripts([[:space:]]|$)' || { reason="'npm ci' of $1 (line $ci_l) does not carry --ignore-scripts"; return 1; }
  df_has "$web" "$run_l" 'npm_config_offline=true' || { reason="'npm run build' of $1 (line $run_l) does not set npm_config_offline=true"; return 1; }
  after=$(tail -n +"$run_l" <<<"$web" | { grep -nE '(^|[^A-Za-z0-9_.-])(apt-get|apt|dpkg|curl|wget|git|node|nodejs|fetch|nc|ncat|netcat|ssh|scp|sftp|ftp|telnet|python3?|perl|ruby)([^A-Za-z0-9_-]|$)|npm[[:space:]]+(ci|install|i)([[:space:]]|$)|(^|[[:space:];&|(])npx([[:space:]]|$)|https?://|/dev/tcp|^[[:space:]]*[Aa][Dd][Dd][[:space:]]' || true; } | head -n 1)
  [ -z "$after" ] || { reason="a network, node or install command follows 'npm run build' in the web stage of $1: $after"; return 1; }
  # no ADD (it can fetch a URL), no plain http URL, and every curl names --proto (security review M-1)
  [ -z "$(df_at "$web" '^[[:space:]]*[Aa][Dd][Dd][[:space:]]')" ] || { reason="the web stage of $1 uses ADD (use COPY; ADD can fetch a URL)"; return 1; }
  [ -z "$(df_at "$web" 'http://')" ] || { reason="the web stage of $1 holds an http:// URL"; return 1; }
  while IFS= read -r l; do
    [ -n "$l" ] || continue
    grep -Eq -- '--proto[ =]' <<<"$l" || { reason="a curl of the web stage of $1 has no --proto: $l"; return 1; }
  done < <(grep -E '(^|[;&|(/])[[:space:]]*(RUN[[:space:]]+|then[[:space:]]+|do[[:space:]]+|else[[:space:]]+)?curl([[:space:]]|$)' <<<"$web" || true)
}

chk_df_last() {  # 7B-04
  chk_file "$1" || return 1
  local last total inlast d m suid usr x hit
  last=$(df_stage "$1" last)
  total=$({ grep -v '^[[:space:]]*#' "$1" | grep -c -- '--from=web'; } || true)
  inlast=$(df_count "$last" '^COPY[[:space:]].*--from=web')
  [ "$total" -eq 2 ] && [ "$inlast" -eq 2 ] || { reason="$1 has $total '--from=web' line(s), $inlast in the last stage; need exactly 2, both in the last stage"; return 1; }
  [ -z "$(df_at "$last" '--from=web.*--chown|--chown.*--from=web')" ] || { reason="a COPY --from=web of the last stage of $1 carries --chown (the files stay root-owned)"; return 1; }
  d=$(df_at "$last" '^COPY --from=web /src/apps/web/dist /srv/web[[:space:]]*$')
  m=$(df_at "$last" '^COPY --from=web /src/web-dist\.sha256 /usr/local/share/wb/web-dist\.sha256[[:space:]]*$')
  [ -n "$d" ] || { reason="the last stage of $1 has no 'COPY --from=web /src/apps/web/dist /srv/web'"; return 1; }
  [ -n "$m" ] || { reason="the last stage of $1 has no 'COPY --from=web /src/web-dist.sha256 /usr/local/share/wb/web-dist.sha256'"; return 1; }
  suid=$(df_at "$last" 'perm /6000')
  usr=$(df_at "$last" '^USER[[:space:]]')
  [ -n "$suid" ] && [ -n "$usr" ] || { reason="the last stage of $1 has no setuid-strip RUN or no USER"; return 1; }
  for x in "$d" "$m"; do
    [ "$x" -lt "$suid" ] && [ "$x" -lt "$usr" ] || { reason="a COPY --from=web of $1 (line $x) is not before the setuid-strip RUN (line $suid) and USER (line $usr)"; return 1; }
  done
  # every from= of the last stage is the build stage or the web stage, and there are three (the two web lines and wb-server);
  # a RUN --mount can read a stage too (security review M-1)
  x=$({ grep -oE 'from=[^[:space:],]+' <<<"$last" | grep -vxE 'from=(build|web)' | head -n 1; } || true)
  [ -z "$x" ] || { reason="the last stage of $1 copies from another stage ($x); only build and web are allowed"; return 1; }
  [ "$(df_count "$(grep -oE 'from=[^[:space:],]+' <<<"$last" || true)" .)" -eq 3 ] || { reason="the last stage of $1 does not have exactly 3 from= references (wb-server from build, the two web lines)"; return 1; }
  [ -z "$(df_at "$last" '(^|[^A-Za-z0-9_.-])chown([^A-Za-z0-9_-]|$)|--chown')" ] || { reason="the last stage of $1 uses chown or --chown (the web files stay root-owned)"; return 1; }
  [ -z "$(df_at "$last" '--mount')" ] || { reason="the last stage of $1 uses RUN --mount"; return 1; }
  hit=$(grep -nE '(^|[^A-Za-z0-9_.-])(node|npm|npx|corepack)([^A-Za-z0-9_-]|$)|node_modules' <<<"$last" | head -n 1 || true)
  [ -z "$hit" ] || { reason="the last stage of $1 names node, npm or node_modules: $hit"; return 1; }
}

# 7B-05: the rendered compose JSON sets WB_WEB_DIR=/srv/web on wb-server and on no other service
chk_web_dir() {
  jq -e '.services["wb-server"].environment.WB_WEB_DIR == "/srv/web"' "$1" >/dev/null 2>&1 \
    || { reason="services[\"wb-server\"].environment.WB_WEB_DIR is not /srv/web in the rendered configuration"; return 1; }
  jq -e '[.services | to_entries[] | select(.key != "wb-server") | select((.value.environment // {}) | has("WB_WEB_DIR"))] | length == 0' "$1" >/dev/null 2>&1 \
    || { reason="a service other than wb-server (wb-migrate, for one) sets WB_WEB_DIR"; return 1; }
}

# 7B-06: the paths of the B.3 list of docs/specs/WB-007.md against .dockerignore, with the rule of 4A-22
chk_dockerignore_web() {
  chk_file "$1" || return 1
  di_bang_ok "$1" || return 1
  local p
  for p in apps/web/dist apps/web/dist/index.html packages/ui/dist apps/web/node_modules node_modules apps/web/e2e apps/web/e2e/login.spec.ts \
    docs docs/adr/0025-image-builds-web-bundle-in-pinned-node-stage.md spikes target; do
    di_excluded "$1" "$p" || { reason=".dockerignore does not exclude $p"; return 1; }
  done
  for p in package.json package-lock.json .npmrc .nvmrc tsconfig.base.json apps/web/package.json apps/web/index.html apps/web/vite.config.ts \
    apps/web/src/main.tsx apps/web/src/icon.svg apps/web/public/assets/inter-ofl.txt packages/ui/package.json packages/ui/src/styles.css \
    Cargo.toml Cargo.lock crates/wb-server/openapi.json proto deploy/wb-entrypoint.sh; do
    ! di_excluded "$1" "$p" || { reason=".dockerignore excludes $p, which a build stage needs"; return 1; }
  done
}

# shellcheck disable=SC2016  # the mutation programs hold a literal $
s_web_image() {
  local d df="$root/Dockerfile" ci="$root/scripts/ci-linux-setup.sh" nv="$root/.nvmrc" di="$root/.dockerignore" m
  make_fixtures_once
  new_tmp || { bad_all "cannot create a scratch directory" 7B-01 7B-02 7B-03 7B-04 7B-05 7B-06; return; }
  d=$new_tmp_dir
  # 7B-01
  st_reset
  mut_make "$df" "$d" node-web sed '/ AS web$/ s#^FROM [^ ]* AS web$#FROM node:26.15.0-trixie-slim@sha256:'"$h64"' AS web#'
  mut_make "$df" "$d" web-digest sed '/ AS web$/ s#@sha256:[0-9a-f]\{64\}#@sha256:'"$h64"'#'
  mut_make "$df" "$d" no-web sed '/ AS web$/d'
  # both web and runtime on the same node image: only the "no node image" rule can reject these (the stages agree)
  mut_make "$df" "$d" node-both sed 's#^FROM debian:trixie-slim@sha256:[0-9a-f]\{64\}#FROM node:26.15.0-trixie-slim@sha256:'"$h64"'#'
  mut_make "$df" "$d" node-both-path sed 's#^FROM debian:trixie-slim@sha256:[0-9a-f]\{64\}#FROM registry.example.invalid/library/node:26.15.0@sha256:'"$h64"'#'
  st_bad chk_df_stages "$d/node-web"
  st_bad chk_df_stages "$d/web-digest"
  st_bad chk_df_stages "$d/no-web"
  st_bad chk_df_stages "$d/node-both"
  st_bad chk_df_stages "$d/node-both-path"
  crit 7B-01 "" chk_df_stages "$df"
  # 7B-02
  st_reset
  mut_make "$df" "$d" pin-digit awk '/^[[:space:]]*26\.15\.0-x64\) node_sha256=/ { i = index($0, "node_sha256=") + 12; c = substr($0, i, 1); $0 = substr($0, 1, i - 1) (c == "0" ? "1" : "0") substr($0, i + 1) } { print }'
  mut_make "$df" "$d" no-arm64 sed '/^[[:space:]]*26\.15\.0-arm64) node_sha256=/d'
  mut_make "$df" "$d" pin-version sed 's/26\.15\.0-x64)/26.14.0-x64)/; s/26\.15\.0-arm64)/26.14.0-arm64)/'
  mut_make "$df" "$d" tar-first awk '/sha256sum -c/ { held = $0; next } { print } /tar -xJf/ { print held }'
  mut_make "$df" "$d" star-noexit sed '/no pinned SHA-256/ s/exit 1/true/'
  mut_make "$df" "$d" check-unpinned sed '/sha256sum -c/ s/"\$node_sha256"/"0"/'
  mut_make "$df" "$d" check-or-true sed 's/| sha256sum -c -;/| sha256sum -c - || true;/'
  mut_make "$df" "$d" no-set-eu sed 's/^RUN set -eu; \\$/RUN \\/'
  printf '26.16.0\n' >"$d/nvmrc-other"
  for m in pin-digit no-arm64 pin-version tar-first star-noexit check-unpinned check-or-true no-set-eu; do st_bad chk_df_nodepin "$d/$m" "$ci" "$nv"; done
  st_bad chk_df_nodepin "$df" "$ci" "$d/nvmrc-other"
  crit 7B-02 "" chk_df_nodepin "$df" "$ci" "$nv"
  # 7B-03
  st_reset
  mut_make "$df" "$d" npm-install sed 's/npm ci /npm install /'
  mut_make "$df" "$d" no-ignore sed 's/ --ignore-scripts//'
  mut_make "$df" "$d" lock-after awk '/^COPY .*package-lock\.json/ { gsub(/ package-lock\.json/, "") } { print } /rm -rf \/tmp\/npm-cache/ { print "COPY package-lock.json ./" }'
  mut_make "$df" "$d" curl-after awk '{ print } />\/src\/web-dist\.sha256$/ { print "RUN curl -fsSL https://example.invalid/x" }'
  mut_make "$df" "$d" no-offline sed 's/npm_config_offline=true //'
  mut_make "$df" "$d" ignore-false sed 's/npm ci --ignore-scripts /npm ci --ignore-scripts=false /'
  mut_make "$df" "$d" abs-npm awk '{ print } /rm -rf \/tmp\/npm-cache$/ { print "RUN /usr/local/bin/npm install --ignore-scripts=false some-pkg" }'
  mut_make "$df" "$d" add-url awk '/^COPY tsconfig\.base\.json/ { print "ADD https://example.invalid/x.js apps/web/public/x.js" } { print }'
  mut_make "$df" "$d" node-after awk '{ print } /\/src\/web-dist\.sha256$/ { print "RUN node -e \"fetch(1)\"" }'
  mut_make "$df" "$d" add-after awk '{ print } /\/src\/web-dist\.sha256$/ { print "ADD config.json /src/" }'
  mut_make "$df" "$d" git-after awk '{ print } /\/src\/web-dist\.sha256$/ { print "RUN git clone https://example.invalid/y" }'
  mut_make "$df" "$d" http-url sed 's#https://nodejs\.org#http://nodejs.org#'
  mut_make "$df" "$d" no-proto sed "s# --proto '=https' --proto-redir '=https'##"
  for m in npm-install no-ignore lock-after curl-after no-offline ignore-false abs-npm add-url node-after add-after git-after http-url no-proto; do st_bad chk_df_npm "$d/$m"; done
  crit 7B-03 "" chk_df_npm "$df"
  # 7B-04
  st_reset
  mut_make "$df" "$d" third-copy awk '{ print } /^COPY --from=web \/src\/apps\/web\/dist / { print "COPY --from=web /src/node_modules /srv/node_modules" }'
  mut_make "$df" "$d" chown sed 's#^COPY --from=web /src/apps#COPY --from=web --chown=10001:10001 /src/apps#'
  mut_make "$df" "$d" after-user awk '/^COPY --from=web \/src\/apps\/web\/dist / { held = $0; next } { print } /^USER / { print held }'
  mut_make "$df" "$d" after-suid awk '/^COPY --from=web \/src\/apps\/web\/dist / { held = $0; next } { print } /perm \/6000/ { print held }'
  mut_make "$df" "$d" run-npm awk '{ print } /^COPY deploy\/wb-entrypoint\.sh / { print "RUN npm --version" }'
  mut_make "$df" "$d" from-index awk '{ print } /^COPY --from=web \/src\/web-dist/ { print "COPY --from=1 /usr/local/bin /usr/local/bin" }'
  mut_make "$df" "$d" run-mount awk '{ print } /^COPY --from=web \/src\/web-dist/ { print "RUN --mount=type=bind,from=web,source=/usr/local,target=/n cp -a /n/bin /usr/local/" }'
  mut_make "$df" "$d" run-chown awk '{ print } /^COPY --from=web \/src\/web-dist/ { print "RUN chown -R 10001:10001 /srv/web" }'
  mut_make "$df" "$d" chmod-777 sed 's#^COPY --from=web /src/apps/web/dist /srv/web$#COPY --from=web --chmod=0777 /src/apps/web/dist /srv/web#'
  for m in third-copy chown after-user after-suid run-npm from-index run-mount run-chown chmod-777; do st_bad chk_df_last "$d/$m"; done
  crit 7B-04 "" chk_df_last "$df"
  # 7B-05 (reads the configuration that s_compose rendered; its failure reason is used as 4A-24 does)
  st_reset
  if have jq; then
    jq '.services["wb-server"].environment.WB_WEB_DIR = "/srv/web"' "$fx/good.json" >"$d/web-good.json"
    jq '.services["wb-migrate"].environment = {"WB_WEB_DIR": "/srv/web"}' "$d/web-good.json" >"$d/web-on-migrate.json"
    jq '.services["wb-server"].environment.WB_WEB_DIR = "/srv/other"' "$fx/good.json" >"$d/web-other.json"
    st_ok chk_web_dir "$d/web-good.json"
    st_bad chk_web_dir "$fx/good.json"
    st_bad chk_web_dir "$d/web-other.json"
    st_bad chk_web_dir "$d/web-on-migrate.json"
    st_bad chk_web_dir "$fx/empty.json"
  fi
  if [ -n "$cfg_reason" ] || [ -z "$cfg_json" ]; then
    bad 7B-05 "${cfg_reason:-no rendered configuration}"
  else
    crit 7B-05 "" chk_web_dir "$cfg_json"
  fi
  # 7B-06
  st_reset
  { cat "$fx/di-good"; printf 'spikes\n**/dist\napps/web/e2e\ndocs\n'; } >"$d/di-web-good"
  mut_make "$di" "$d" no-dist sed '/^\*\*\/dist$/d'
  mut_make "$di" "$d" no-docs sed '/^docs$/d'
  mut_make "$di" "$d" no-e2e sed '/^apps\/web\/e2e$/d'
  mut_make "$di" "$d" web-excluded awk '{ print } END { print "apps/web" }'
  mut_make "$di" "$d" bang-secrets awk '{ print } END { print "!**/secrets/keep" }'
  mut_make "$di" "$d" bang-e2e awk '{ print } END { print "!apps/web/e2e/x" }'
  st_ok chk_dockerignore_web "$d/di-web-good"
  for m in no-dist no-docs no-e2e web-excluded bang-secrets bang-e2e; do st_bad chk_dockerignore_web "$d/$m"; done
  crit 7B-06 "" chk_dockerignore_web "$di"
}

# ---------------------------------------------------------------- groups

finish() {  # finish <expected number of result lines>
  echo "pipeline-check: $n_pass/$n_total passed"
  if [ "$n_total" -ne "$1" ]; then
    echo "pipeline-check: internal error: $n_total result lines, expected $1 for '$group'" >&2
    exit 1
  fi
  [ "$n_pass" -eq "$n_total" ]
}

run_static() {
  make_fixtures_once
  s_deny
  s_data_notice
  s_probes
  s_lint
  s_workflow
  s_service
  s_generator
  s_compose
  s_images_user_ignore
  s_lf
  s_ignored
  s_chrome
  s_web_image
  finish 106
}

run_msrv() {
  local out
  gate "$gate_msrv_gb" "${CARGO_TARGET_DIR:-target}/msrv"  # the file system that check-extra.sh msrv builds on (CR6)
  if ! have rustup || ! grep -q '^1\.88\.0-' <<<"$(rustup toolchain list)"; then
    bad_all "toolchain 1.88.0 not found; install: rustup toolchain install 1.88.0 --profile minimal" 4A-07 4A-08
    finish 2
    return
  fi
  # 4A-07
  run_extra msrv
  if [ "$extra_rc" -eq 0 ]; then ok 4A-07; else bad 4A-07 "check-extra.sh msrv exited $extra_rc"; show_tail "$extra_out"; fi
  # 4A-08: a workspace rust-version of 1.89 must fail the same command, at the version check
  if ! make_scratch; then
    bad 4A-08 "$scratch_reason"
  else
    awk '/^rust-version = "1\.88"/ && !d { print "rust-version = \"1.89\""; d = 1; next } { print }' "$scratch_dir/Cargo.toml" >"$scratch_dir/Cargo.toml.new" \
      && mv "$scratch_dir/Cargo.toml.new" "$scratch_dir/Cargo.toml"
    if ! grep -q '^rust-version = "1\.89"' "$scratch_dir/Cargo.toml"; then
      bad 4A-08 "could not raise rust-version to 1.89 in the scratch Cargo.toml (no 'rust-version = \"1.88\"' line)"
    else
      out=$(wfile)
      run_cap "$out" in_scratch cargo +1.88.0 build --workspace --all-targets --locked --target-dir "$scratch_dir/target"
      if [ "$rc" -eq 0 ]; then
        bad 4A-08 "the 1.88.0 build exited 0 with rust-version 1.89"
      elif grep -q '^ *Compiling' "$out"; then
        bad 4A-08 "the build started compiling before it failed, so it did not fail at the version check"
        show_tail "$out"
      elif ! grep -q '1\.89' "$out" || ! grep -q '1\.88' "$out"; then
        bad 4A-08 "the build failed but its output does not name 1.89 and the active 1.88"
        show_tail "$out"
      else
        ok 4A-08
      fi
    fi
  fi
  echo "pipeline-check: note: ${CARGO_TARGET_DIR:-target}/msrv is left in place; remove it before the next build (docs/specs/WB-004-tasks.md 1.1)" >&2
  finish 2
}

run_release() {
  local before after build_ok=0 fr
  gate "$gate_release_gb"
  # self-test of the snapshot: a fixture work tree whose build-like change must be seen
  new_tmp
  fr=$new_tmp_dir
  if have git && git -C "$fr" init -q \
    && printf 'a\n' >"$fr/Cargo.lock" && printf 'b\n' >"$fr/Cargo.toml" \
    && git -C "$fr" add -A && git -C "$fr" -c user.name=wb-check -c user.email=wb-check@example.invalid -c commit.gpgsign=false commit -q -m i; then
    before=$(snapshot "$fr")
    [ "$before" = "$(snapshot "$fr")" ] || st_msg="snapshot of an unchanged tree differs"
    printf 'c\n' >>"$fr/Cargo.lock"
    [ "$before" != "$(snapshot "$fr")" ] || st_msg="${st_msg:+$st_msg; }snapshot misses a change of Cargo.lock"
    git -C "$fr" checkout -q -- Cargo.lock
    printf 'x\n' >"$fr/new-file"
    [ "$before" != "$(snapshot "$fr")" ] || st_msg="${st_msg:+$st_msg; }snapshot misses a new file"
  else
    st_msg="cannot build the snapshot fixture"
  fi
  if ! have git || ! git -C "$root" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    bad_all "$root is not a git work tree" 4A-09 4A-10
    finish 2
    return
  fi
  before=$(snapshot "$root")
  run_extra release
  after=$(snapshot "$root")
  if [ "$extra_rc" -eq 0 ]; then
    build_ok=1
  elif [ "$before" != "$after" ] && ! grep -q '^error' "$extra_out"; then
    build_ok=1  # the build itself passed; check-extra.sh failed on the status difference
  fi
  if [ "$build_ok" -eq 1 ]; then ok 4A-09; else bad 4A-09 "check-extra.sh release exited $extra_rc"; show_tail "$extra_out"; fi
  if [ -n "$st_msg" ]; then
    bad 4A-10 "checker self-test failed: $st_msg"
  elif [ "$before" = "$after" ]; then
    ok 4A-10
  else
    bad 4A-10 "git status or Cargo.lock changed during the release build"
    diff <(printf '%s\n' "$before") <(printf '%s\n' "$after") | sed 's/^/    | /' || true
  fi
  finish 2
}

case "$group" in
  static) run_static ;;
  msrv) run_msrv ;;
  release) run_release ;;
esac
