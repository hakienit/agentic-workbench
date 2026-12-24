#!/usr/bin/env bash
# Container entrypoint (WB-004 contract 2.6, ADR-0021).
#
#   wb-entrypoint serve | admin <args...>  wb-server, which reads WB_DATABASE_URL_FILE (compose sets it)
#   wb-entrypoint migrate | break-glass <args...>
#                                          WB_MIGRATION_DATABASE_URL from wb_owner_password, then wb-server
#   wb-entrypoint <anything else>          wb-server <anything else> (--version, openapi, usage errors)
#
# `serve` and `admin` get no URL from this script (WB-008 8A-37): the URL of the app role is the file named by
# WB_DATABASE_URL_FILE, so it is in no environment. The entrypoint only removes the migration variable, because
# `serve` and `admin create` refuse to start when it is present. It does not touch WB_DATABASE_URL, so that the
# server refuses both together. `migrate` and `break-glass` (WB-009 T-8) build their URL from the owner
# password, which only `wb-migrate` and `postgres` mount, so `serve` can never run them; both run in a one-off
# container (`<COMPOSE> run --rm --no-deps wb-migrate break-glass ...`). The value of `break-glass search` is read
# by wb-server from a no-echo prompt or from stdin, never from an argument or an environment variable, and this
# script reads none. A URL is never printed.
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
    unset WB_MIGRATION_DATABASE_URL
    exec /usr/local/bin/wb-server "$@"
    ;;
  migrate | break-glass)
    pw=$(read_secret wb_owner_password)
    unset WB_DATABASE_URL WB_DATABASE_URL_FILE
    export WB_MIGRATION_DATABASE_URL="postgres://wb_owner:${pw}@postgres:5432/wb"
    unset pw
    exec /usr/local/bin/wb-server "$@"
    ;;
  *)
    exec /usr/local/bin/wb-server "$@"
    ;;
esac
