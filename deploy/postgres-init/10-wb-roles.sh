#!/usr/bin/env bash
# Creates the two application roles and the database on an empty data volume (WB-004 contract 2.7).
# The postgres image runs this once, as uid 999, over the local socket (pg_hba.conf says trust there).
# First, it replaces pg_hba.conf (SEC L-3, L-1): the image entrypoint has already appended `host all all all
# scram-sha-256` before any init script runs (docker-entrypoint.sh at 5f4fd26: pg_setup_hba_conf, then
# docker_process_init_files), and initdb's own lines trust 127.0.0.1 and ::1. Doing it before the roles exist means
# a failure later never leaves a volume with the loose default file. No reload is needed: the temporary init server
# is socket-only and `local all all trust` stays, so the role creation below still works; the server stops after
# this script and the real server reads the new file when it starts.
# It reads the password files mounted at /run/secrets; a password never appears on a command line,
# and statement logging is switched off for the session so a failing statement is not logged.
set -euo pipefail

die() { echo "10-wb-roles: $*" >&2; exit 1; }

read_secret() {
  local name=$1 file="/run/secrets/$1" value
  [ -f "$file" ] && [ -r "$file" ] || die "secret $name is missing, unreadable or not hex"
  value=$(< "$file") || die "secret $name is missing, unreadable or not hex"
  [[ $value =~ ^[0-9a-f]{32,}$ ]] || die "secret $name is missing, unreadable or not hex"
  printf '%s' "$value"
}

# Access rule: the local socket (inside the container only) is trusted, the two application roles
# reach the database wb over TCP with a password, everything else over TCP is rejected.
[ -n "${PGDATA:-}" ] && [ -f "$PGDATA/pg_hba.conf" ] || die "PGDATA/pg_hba.conf not found"
hba="$PGDATA/pg_hba.conf"
(
  umask 077
  printf '%s\n' \
    "local all all trust" \
    "host wb wb_app,wb_owner all scram-sha-256" \
    "host all all all reject" >"$hba.new"
)
mv "$hba.new" "$hba"
# The file must parse: a bad pg_hba.conf would stop the final server start.
bad_rules=$(psql --username "$POSTGRES_USER" --dbname postgres --no-password -X -tA \
  -c "select count(*) from pg_hba_file_rules where error is not null") || die "cannot read pg_hba_file_rules"
[ "$bad_rules" = 0 ] || die "pg_hba.conf has $bad_rules rule(s) with an error"
echo "10-wb-roles: pg_hba.conf rewritten (local trust, wb_app and wb_owner to wb by scram-sha-256, rest rejected)"

owner_pw=$(read_secret wb_owner_password)
app_pw=$(read_secret wb_app_password)

# printf is a shell builtin, so the passwords stay off every argument list; hex needs no quoting.
# wb_app gets no attribute besides LOGIN (migration 0001 refuses SUPERUSER, CREATEROLE, CREATEDB,
# BYPASSRLS); wb_owner owns the database and needs no CREATEDB.
printf '%s\n' \
  "set log_statement = 'none';" \
  "set log_min_error_statement = panic;" \
  "create role wb_app login password '${app_pw}';" \
  "create role wb_owner login password '${owner_pw}';" \
  "create database wb owner wb_owner;" \
  | psql -v ON_ERROR_STOP=1 --username "$POSTGRES_USER" --dbname postgres --no-password -X -q

echo "10-wb-roles: roles wb_owner and wb_app and database wb created"
