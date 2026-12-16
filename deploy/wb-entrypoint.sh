#!/usr/bin/env bash
# Container entrypoint (WB-004 contract 2.6, ADR-0021).
#
#   wb-entrypoint serve | admin <args...>  WB_DATABASE_URL from wb_app_password, then wb-server
#   wb-entrypoint migrate                  WB_MIGRATION_DATABASE_URL from wb_owner_password, then wb-server
#   wb-entrypoint <anything else>          wb-server <anything else> (--version, openapi, usage errors)
#
# Exactly one URL variable is set per command; the other is removed, because `serve` and
# `admin create` refuse to start when the migration variable is present. A URL is never printed.
# Every branch ends in `exec`, so PID 1 is wb-server and its exit code is the container's.
set -euo pipefail

die() { echo "wb-entrypoint: $*" >&2; exit 1; }

# Prints the content of /run/secrets/<name>; exits 1 (naming the secret, never the value) unless
# it is a readable regular file holding at least 32 lower-case hex characters.
read_secret() {
  local name=$1 file="/run/secrets/$1" value
  [ -f "$file" ] && [ -r "$file" ] || die "secret $name is missing, unreadable or not hex"
  value=$(< "$file") || die "secret $name is missing, unreadable or not hex"
  [[ $value =~ ^[0-9a-f]{32,}$ ]] || die "secret $name is missing, unreadable or not hex"
  printf '%s' "$value"
}

case "${1:-}" in
  serve | admin)
    pw=$(read_secret wb_app_password)
    unset WB_MIGRATION_DATABASE_URL
    export WB_DATABASE_URL="postgres://wb_app:${pw}@postgres:5432/wb"
    unset pw
    exec /usr/local/bin/wb-server "$@"
    ;;
  migrate)
    pw=$(read_secret wb_owner_password)
    unset WB_DATABASE_URL
    export WB_MIGRATION_DATABASE_URL="postgres://wb_owner:${pw}@postgres:5432/wb"
    unset pw
    exec /usr/local/bin/wb-server "$@"
    ;;
  *)
    exec /usr/local/bin/wb-server "$@"
    ;;
esac
