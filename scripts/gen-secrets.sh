#!/usr/bin/env bash
# Generates the five compose secrets under <repo root>/secrets (WB-004 contract 2.4, ADR-0021; the master key
# of WB-008 and ADR-0026 is the fourth; the fifth, wb_database_url, is the database URL of wb-server, WB-008 A-09).
#
#   scripts/gen-secrets.sh        takes no argument
#
# Layout: secrets/ is a directory of mode 700 owned by the caller; each secret is a file of mode 644
# holding 48 hex characters (the three passwords; an existing wb_app_password of 32 or more is accepted) or 64 (wb_master_key, 32 bytes), and no newline (compose
# bind-mounts the file with its host mode, and the non-root users inside the containers must read it; the 700 directory keeps other host users out).
# An existing file is never rewritten (its mode is checked, not changed), so a password never drifts from an
# initialised Postgres volume and the master key never changes under a sealed CA.
# wb_database_url holds postgres://wb_app:<content of wb_app_password>@postgres:5432/wb, no newline. It is made
# after wb_app_password from the file on disk (so an older installation gets it from its existing password).
# If it exists and does not equal that string, the script stops, names both files, and creates nothing.
# A value is never printed.
set -euo pipefail

umask 077
set -C # noclobber: a file that appeared meanwhile is an error, not overwritten

die() { echo "gen-secrets: $*" >&2; exit 1; }

[ "$#" -eq 0 ] || { echo "usage: scripts/gen-secrets.sh (no argument)" >&2; exit 2; }

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
dir="$root/secrets"
names=(wb_pg_superuser_password wb_owner_password wb_app_password wb_master_key wb_database_url)

path_mode() {  # prints the octal permission bits of $1 (GNU stat, then BSD stat as in scripts/check.sh)
  if stat -c '%a' "$1" 2>/dev/null; then return; fi
  stat -f '%Lp' "$1"
}

rand_hex() { od -An -N"$1" -tx1 /dev/urandom | tr -d ' \n'; }  # rand_hex <bytes>

# 1. git must not track anything at or under secrets/.
if ! command -v git >/dev/null 2>&1; then
  [ ! -e "$root/.git" ] || die "git not found, so cannot check that $dir is untracked"
  echo "gen-secrets: not a git work tree, tracked-file check skipped"
elif git -C "$root" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  tracked=$(git -C "$root" ls-files -- secrets) || die "git ls-files failed in $root"
  [ -z "$tracked" ] || die "git tracks a file at or under $dir (first: $root/${tracked%%$'\n'*}); untrack it first"
else
  [ ! -e "$root/.git" ] || die "git cannot read $root/.git, so cannot check that $dir is untracked"
  echo "gen-secrets: not a git work tree, tracked-file check skipped"
fi

# 2. The directory: created at 700, or an existing one is checked and left as it is.
if [ -L "$dir" ]; then
  die "$dir is a symlink"
elif [ -e "$dir" ]; then
  [ -d "$dir" ] || die "$dir is not a directory"
  [ -O "$dir" ] || die "$dir is not owned by the current user"
  dir_mode=$(path_mode "$dir")
  [[ $dir_mode =~ ^[0-7]{3,4}$ ]] || die "cannot read the mode of $dir"
  if (( (8#$dir_mode & 8#077) != 0 )); then
    die "$dir has mode $dir_mode, wider than 700; fix with: chmod 700 $dir"
  fi
  [ -w "$dir" ] && [ -x "$dir" ] || die "$dir is not writable by the current user; fix with: chmod 700 $dir"
else
  mkdir -m 700 -- "$dir"
fi

# 3. Check every existing file before creating any.
for name in "${names[@]}"; do
  f="$dir/$name"
  if [ -L "$f" ]; then
    die "$f is a symlink, not a regular file"
  elif [ -e "$f" ]; then
    [ -f "$f" ] || die "$f is not a regular file"
    [ -s "$f" ] || die "$f is empty; remove it and run again (only before the first start of the stack)"
    f_mode=$(path_mode "$f")
    [ "$f_mode" = "644" ] || die "$f has mode $f_mode, not 644; fix with: chmod 644 $f"
  fi
done

# 3b. wb_database_url must be the URL of the password on disk, byte for byte (size and content). Checked before
# anything is created, so a mismatch leaves the directory as it was. Values are never printed.
# An existing wb_app_password must be lower-case hex of at least 32 characters (the rule of deploy/wb-entrypoint.sh,
# which still reads the owner password; it also keeps the value safe inside a URL). Checked here, before any file is
# created, so a bad password never leaves a half-made set. The message names the file and the rule, never the value.
if [ -e "$dir/wb_app_password" ]; then
  pw=$(<"$dir/wb_app_password")
  [[ $pw =~ ^[0-9a-f]{32,}$ ]] || die "$dir/wb_app_password is not at least 32 lower-case hex characters, so wb_database_url cannot be made; nothing was created"
  unset pw
fi
if [ -e "$dir/wb_database_url" ]; then
  if [ ! -e "$dir/wb_app_password" ]; then
    die "$dir/wb_database_url exists but $dir/wb_app_password does not; nothing was created; remove wb_database_url or restore wb_app_password"
  fi
  want="postgres://wb_app:$(<"$dir/wb_app_password")@postgres:5432/wb"
  have=$(<"$dir/wb_database_url")
  if [ "$have" != "$want" ] || [ "$(wc -c <"$dir/wb_database_url" | tr -d ' ')" != "${#want}" ]; then
    die "$dir/wb_database_url does not match $dir/wb_app_password; nothing was created; fix both files together or remove wb_database_url to have it made again"
  fi
  unset want have
fi

# 4. Create the missing ones.
for name in "${names[@]}"; do
  f="$dir/$name"
  if [ -e "$f" ]; then
    echo "gen-secrets: kept $f"
    continue
  fi
  if [ "$name" = wb_database_url ]; then
    pw=$(<"$dir/wb_app_password")
    [[ $pw =~ ^[0-9a-f]{32,}$ ]] || die "$dir/wb_app_password is not at least 32 lower-case hex characters, so the database URL was not made"
    printf '%s' "postgres://wb_app:${pw}@postgres:5432/wb" > "$f"
    unset pw
    chmod 644 "$f"
    echo "gen-secrets: created $f"
    continue
  fi
  bytes=24
  [ "$name" != wb_master_key ] || bytes=32
  value=$(rand_hex "$bytes")
  re="^[0-9a-f]{$((bytes * 2))}\$"
  [[ $value =~ $re ]] || die "could not read random bytes from /dev/urandom"
  printf '%s' "$value" > "$f"
  chmod 644 "$f"
  echo "gen-secrets: created $f"
done
