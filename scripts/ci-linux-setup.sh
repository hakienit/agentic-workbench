#!/usr/bin/env bash
# Linux setup shared by the hosted `linux` job and the local check stack-check.sh linux (4B-20)
# (WB-004 T4-6, docs/specs/WB-004-tasks.md 2.13). Runs as root inside a container of the pinned
# rust image (Debian), from anywhere; takes no argument. Idempotent.
#
# It installs Postgres 17 (server and client, no cluster), creates the non-root user `wb` that runs
# scripts/check.sh (Postgres refuses to run as root), and adds rustfmt and clippy for the pinned
# toolchain (the image is profile minimal and has neither).
set -euo pipefail

[ "$#" -eq 0 ] || { echo "ci-linux-setup: takes no argument" >&2; exit 2; }

fail() {
  echo "ci-linux-setup: $*" >&2
  exit 1
}

[ "$(id -u)" -eq 0 ] || fail "must run as root (uid 0)"
[ -f /etc/debian_version ] || fail "/etc/debian_version not found; this script supports Debian only"

repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
pg_bin=/usr/lib/postgresql/17/bin

# 1. Postgres 17 without a `17/main` cluster (the check creates its own throwaway cluster).
mkdir -p /etc/postgresql-common/createcluster.d
printf 'create_main_cluster = false\n' >/etc/postgresql-common/createcluster.d/wb.conf
export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends postgresql-17 postgresql-client-17
rm -rf /var/lib/apt/lists/*
for tool in postgres initdb pg_ctl psql; do
  [ -x "$pg_bin/$tool" ] || fail "$pg_bin/$tool not found after the install"
done

# 2. The non-root user. uid 1000 when free, any free uid otherwise.
if ! id wb >/dev/null 2>&1; then
  uid_args=()
  if ! getent passwd 1000 >/dev/null 2>&1; then
    uid_args=(--uid 1000)
  fi
  useradd "${uid_args[@]}" --create-home --home-dir /home/wb --shell /bin/bash wb
fi
chown -R wb:wb "$repo"

# 3. The toolchain homes of the image are world-writable; make them so if they are not.
for home_dir in "${CARGO_HOME:-/usr/local/cargo}" "${RUSTUP_HOME:-/usr/local/rustup}"; do
  if ! runuser -u wb -- test -w "$home_dir"; then
    chmod -R a+w "$home_dir"
    echo "ci-linux-setup: $home_dir was not writable for wb; made it world-writable"
  fi
done

# 4. rustfmt and clippy, as wb so the new files stay writable for wb.
runuser -u wb -- env HOME=/home/wb rustup component add --toolchain 1.99.0 rustfmt clippy

echo "ci-linux-setup: done"
