#!/usr/bin/env bash
# Throwaway PostgreSQL cluster for tests (WB-001 contract 2.12).
#
#   scripts/pg-test-cluster.sh start|stop|destroy|env
#
# Safety model (a developer's own cluster may run on 5432):
#   - every PG* environment variable is unset, so libpq defaults cannot leak in;
#   - binaries are called by absolute path from WB_PG_BIN only;
#   - port 5432 is refused; the server listens on 127.0.0.1 only;
#   - admin connections use the Unix socket inside WB_PG_DIR, never a TCP port;
#   - the cluster is stopped by data directory (pg_ctl -D), never by process name;
#   - WB_PG_DIR must be a direct child of the temp directory named wb-pg-test-*,
#     must not be a symlink, and must hold the marker file written by `start`
#     before anything in it is stopped or deleted.
# Passwords are random, live only in 0600 files, and never appear on a command line.
set -euo pipefail

umask 077

# Drop libpq defaults of the calling shell (PGHOST, PGPORT, PGDATA, PGUSER, ...).
for v in $(compgen -e | grep '^PG' || true); do unset "$v"; done

readonly MARKER_NAME=".wb-pg-test-cluster"
readonly MARKER_TEXT="wb-pg-test-cluster v1"
readonly SUPER_ROLE="wb_super"

die() { echo "pg-test-cluster: $*" >&2; exit 1; }

canon_dir() { (cd "$1" 2>/dev/null && pwd -P); }

PORT="${WB_PG_PORT:-54329}"
case "$PORT" in
  ''|*[!0-9]*) die "WB_PG_PORT must be a number" ;;
  # Postgres reads port with strtol base 0: 012470 is octal 5432, bash reads it as decimal.
  0*) die "WB_PG_PORT must be plain decimal without a leading zero" ;;
esac
[ "$PORT" -ne 5432 ] || die "refusing port 5432 (reserved for a developer's own cluster)"
{ [ "$PORT" -ge 1024 ] && [ "$PORT" -le 65535 ]; } || die "WB_PG_PORT must be in 1024..65535"

BIN="${WB_PG_BIN:-/opt/homebrew/opt/postgresql@17/bin}"
case "$BIN" in /*) ;; *) die "WB_PG_BIN must be an absolute path" ;; esac

# Resolve WB_PG_DIR. It must be a direct child of the temp dir (or /tmp) named wb-pg-test-*.
TMP_ROOT="$(canon_dir "${TMPDIR:-/tmp}")" || die "temp directory not found"
DIR_RAW="${WB_PG_DIR:-${TMPDIR:-/tmp}/wb-pg-test-54329}"
case "$DIR_RAW" in /*) ;; *) die "WB_PG_DIR must be an absolute path" ;; esac
while [ "${#DIR_RAW}" -gt 1 ] && [ "${DIR_RAW%/}" != "$DIR_RAW" ]; do DIR_RAW="${DIR_RAW%/}"; done
DIR_NAME="${DIR_RAW##*/}"
DIR_PARENT="$(canon_dir "${DIR_RAW%/*}")" || die "parent of WB_PG_DIR not found"
case "$DIR_NAME" in
  wb-pg-test-?*) ;;
  *) die "WB_PG_DIR basename must start with wb-pg-test-" ;;
esac
case "$DIR_NAME" in
  *[!A-Za-z0-9._-]*) die "WB_PG_DIR basename has unsupported characters" ;;
esac
if [ "$DIR_PARENT" != "$TMP_ROOT" ] && [ "$DIR_PARENT" != "$(canon_dir /tmp)" ]; then
  die "WB_PG_DIR must be a direct child of the temp directory ($TMP_ROOT)"
fi
DIR="$DIR_PARENT/$DIR_NAME"
DATA="$DIR/data"
SOCK="$DIR/sock"
[ ! -L "$DIR_RAW" ] || die "WB_PG_DIR is a symlink"
# Unix socket paths are limited to 103 bytes on macOS.
[ "$(( ${#SOCK} + 18 ))" -le 103 ] || die "WB_PG_DIR too long for a Unix socket path"

file_owner_mode() {  # prints "<uid> <octal mode>" of $1
  if stat -c '%u %a' "$1" 2>/dev/null; then return; fi
  stat -f '%u %Lp' "$1"
}

# Succeeds only for a directory this script created.
is_ours() {
  [ -d "$DIR" ] || return 1
  [ ! -L "$DIR" ] || return 1
  [ ! -L "$DATA" ] || return 1
  [ -f "$DIR/$MARKER_NAME" ] || return 1
  [ ! -L "$DIR/$MARKER_NAME" ] || return 1
  [ "$(head -n 1 "$DIR/$MARKER_NAME")" = "$MARKER_TEXT" ] || return 1
  [ "$(sed -n 2p "$DIR/$MARKER_NAME")" = "port=$PORT" ] || return 1
  [ "$(file_owner_mode "$DIR" | cut -d' ' -f1)" = "$(id -u)" ] || return 1
}

check_bin() {
  local t ver major
  for t in postgres pg_ctl initdb psql; do
    [ -x "$BIN/$t" ] || die "$t must exist in $BIN"
  done
  ver="$("$BIN/postgres" --version)"
  major="$(printf '%s' "$ver" | sed -E 's/^[^0-9]*([0-9]+).*/\1/')"
  case "$major" in ''|*[!0-9]*) die "cannot read PostgreSQL version from: $ver" ;; esac
  if [ -z "${WB_PG_BIN:-}" ]; then
    [ "$major" -eq 17 ] || die "PostgreSQL 17 required, found $major ($BIN)"
  else
    [ "$major" -ge 15 ] || die "PostgreSQL 15 or newer required, found $major ($BIN)"
  fi
}

rand_hex() { od -An -N24 -tx1 /dev/urandom | tr -d ' \n'; }

is_running() { "$BIN/pg_ctl" -D "$DATA" status >/dev/null 2>&1; }

admin_psql() {  # SQL on stdin; connects as the superuser over our own socket
  PGPASSFILE="$DIR/pgpass" "$BIN/psql" -X -w -q -v ON_ERROR_STOP=1 \
    -h "$SOCK" -p "$PORT" -U "$SUPER_ROLE" -d postgres "$@"
}

print_source() { echo "source $DIR/env"; }

cmd_start() {
  check_bin
  if [ -e "$DIR" ] || [ -L "$DIR" ]; then
    is_ours || die "$DIR exists but was not created by this script for port $PORT; refusing to use it"
    [ -f "$DIR/ready" ] || die "$DIR is half-built; run: $0 destroy"
  else
    mkdir -m 700 "$DIR"
    printf '%s\nport=%s\n' "$MARKER_TEXT" "$PORT" > "$DIR/$MARKER_NAME"
    mkdir -m 700 "$SOCK"

    local super_pw owner_pw app_pw
    super_pw="$(rand_hex)"; owner_pw="$(rand_hex)"; app_pw="$(rand_hex)"

    printf '%s' "$super_pw" > "$DIR/pw-super"
    # libpq matches the socket directory path literally as the host field.
    local sock_esc
    sock_esc="$(printf '%s' "$SOCK" | sed -e 's/\\/\\\\/g' -e 's/:/\\:/g')"
    printf '%s:%s:*:%s:%s\n%s:%s:*:wb_owner:%s\n%s:%s:*:wb_app:%s\n' \
      "$sock_esc" "$PORT" "$SUPER_ROLE" "$super_pw" "$sock_esc" "$PORT" "$owner_pw" \
      "$sock_esc" "$PORT" "$app_pw" > "$DIR/pgpass"

    "$BIN/initdb" -D "$DATA" -U "$SUPER_ROLE" --pwfile="$DIR/pw-super" \
      --auth-local=scram-sha-256 --auth-host=scram-sha-256 -E UTF8 --no-locale >/dev/null
    cat >> "$DATA/postgresql.conf" <<EOF
# wb-pg-test-cluster
port = $PORT
listen_addresses = '127.0.0.1'
unix_socket_directories = '$SOCK'
unix_socket_permissions = 0700
log_min_error_statement = panic
log_statement = 'none'
fsync = off
synchronous_commit = off
full_page_writes = off
EOF
    rm -f "$DIR/pw-super"
  fi

  if ! is_running; then
    "$BIN/pg_ctl" -D "$DATA" -l "$DIR/server.log" -w -t 60 start >/dev/null
  fi

  if [ ! -f "$DIR/ready" ]; then
    # Confirm we talk to our own server before creating roles.
    local dd
    # shellcheck disable=SC2016  # $$ is the SQL dollar-quote, not a shell expansion
    dd="$(printf 'select current_setting($$data_directory$$);\n' | admin_psql -At)"
    [ "$dd" = "$DATA" ] || die "connected server has data_directory '$dd', expected '$DATA'"

    local owner_pw app_pw super_pw
    super_pw="$(awk -F: '$(NF-1)=="'"$SUPER_ROLE"'"{print $NF}' "$DIR/pgpass")"
    owner_pw="$(awk -F: '$(NF-1)=="wb_owner"{print $NF}' "$DIR/pgpass")"
    app_pw="$(awk -F: '$(NF-1)=="wb_app"{print $NF}' "$DIR/pgpass")"
    printf "set log_statement = 'none';\ncreate role wb_owner login createdb password '%s';\ncreate role wb_app login password '%s';\ncreate database wb_owner owner wb_owner;\n" \
      "$owner_pw" "$app_pw" | admin_psql
    # WB_TEST_SUPER_DATABASE_URL (WB-008 A-09): the superuser of this throwaway cluster, for tests that make and drop
    # roles (8A-38). 127.0.0.1 and this cluster's port only (the port guard above refuses 5432); database postgres.
    printf "export WB_TEST_OWNER_DATABASE_URL='postgres://wb_owner:%s@127.0.0.1:%s/wb_owner'\nexport WB_TEST_APP_DATABASE_URL='postgres://wb_app:%s@127.0.0.1:%s/wb_owner'\nexport WB_TEST_SUPER_DATABASE_URL='postgres://%s:%s@127.0.0.1:%s/postgres'\n" \
      "$owner_pw" "$PORT" "$app_pw" "$PORT" "$SUPER_ROLE" "$super_pw" "$PORT" > "$DIR/env"
    : > "$DIR/ready"
  fi
  echo "pg-test-cluster: running on 127.0.0.1:$PORT (data $DATA)"
  print_source
}

cmd_stop() {
  [ -e "$DIR" ] || { echo "pg-test-cluster: nothing at $DIR"; return 0; }
  is_ours || die "$DIR was not created by this script; refusing to touch it"
  [ -f "$DATA/postmaster.pid" ] || { echo "pg-test-cluster: not running"; return 0; }
  check_bin
  if is_running; then
    "$BIN/pg_ctl" -D "$DATA" -m fast -w -t 60 stop >/dev/null
  fi
  echo "pg-test-cluster: stopped"
}

cmd_destroy() {
  [ -e "$DIR" ] || [ -L "$DIR" ] || { echo "pg-test-cluster: nothing at $DIR"; return 0; }
  is_ours || die "$DIR was not created by this script; refusing to delete it"
  cmd_stop
  if [ -f "$DATA/postmaster.pid" ] && is_running; then die "server still running; not deleting"; fi
  rm -rf -- "$DIR"
  echo "pg-test-cluster: destroyed $DIR"
}

cmd_env() {
  is_ours || die "no cluster at $DIR; run: $0 start"
  [ -f "$DIR/env" ] || die "no env file in $DIR; run: $0 start"
  print_source
}

[ "$#" -eq 1 ] || die "usage: $0 start|stop|destroy|env"
case "$1" in
  start) cmd_start ;;
  stop) cmd_stop ;;
  destroy) cmd_destroy ;;
  env) cmd_env ;;
  *) die "usage: $0 start|stop|destroy|env" ;;
esac
