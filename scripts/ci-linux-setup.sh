#!/usr/bin/env bash
# Linux setup shared by the hosted `linux` job and the local check stack-check.sh linux (4B-20)
# (WB-004 T4-6, docs/specs/WB-004-tasks.md 2.13). Runs as root inside a container of the pinned
# rust image (Debian), from anywhere; takes no argument. Idempotent.
#
# It installs Postgres 17 (server and client, no cluster), creates the non-root user `wb` that runs
# scripts/check.sh (Postgres refuses to run as root), and adds rustfmt and clippy for the pinned
# toolchain (the image is profile minimal and has neither). For the web checks of scripts/check.sh
# (WB-005 D-02) it also installs the Node of .nvmrc from the official tarball (pinned SHA-256), the
# npm packages of the repository, and the Playwright browsers (the system packages of the browsers
# and Google Chrome as root; the browser cache as wb). No WebKit on Linux: Playwright's Linux WebKit
# drops Secure cookies on plain-http loopback, so scripts/check-web.sh reports that project as NOT RUN.
# Linux x86_64 and aarch64 only (other CPUs are refused). Google Chrome has no Linux arm64 build: on aarch64 the Chrome install is skipped, loudly,
# and scripts/check-web.sh then reports the chrome project as NOT RUN (never as passed).
set -euo pipefail

[ "$#" -eq 0 ] || { echo "ci-linux-setup: takes no argument" >&2; exit 2; }

fail() {
  echo "ci-linux-setup: $*" >&2
  exit 1
}

[ "$(id -u)" -eq 0 ] || fail "must run as root (uid 0)"
[ -f /etc/debian_version ] || fail "/etc/debian_version not found; this script supports Debian only"

arch=$(uname -m)
case "$arch" in
  x86_64) node_arch=x64 ;;
  aarch64) node_arch=arm64 ;;
  *) fail "unsupported CPU $arch for the web checks (x86_64 and aarch64 only)" ;;
esac

repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
pg_bin=/usr/lib/postgresql/17/bin

# 1. Postgres 17 without a `17/main` cluster (the check creates its own throwaway cluster).
mkdir -p /etc/postgresql-common/createcluster.d
printf 'create_main_cluster = false\n' >/etc/postgresql-common/createcluster.d/wb.conf
export DEBIAN_FRONTEND=noninteractive
apt-get update
# ca-certificates, curl and xz-utils are for the Node download of step 2 (Debian packages, no-op if present).
apt-get install -y --no-install-recommends postgresql-17 postgresql-client-17 ca-certificates curl xz-utils
rm -rf /var/lib/apt/lists/*
for tool in postgres initdb pg_ctl psql; do
  [ -x "$pg_bin/$tool" ] || fail "$pg_bin/$tool not found after the install"
done

# 2. Node of .nvmrc from the official tarball, checked against a pinned SHA-256 (value of
# https://nodejs.org/dist/v<version>/SHASUMS256.txt, read when the pin was written). A new .nvmrc
# needs a new pin here: the script refuses an unpinned version rather than trust a download.
node_version=$(tr -d '[:space:]' <"$repo/.nvmrc")
case "$node_version-$node_arch" in
  26.15.0-x64) node_sha256=8cca2e7a67e8e7d21ba7929638b18c5ad1c77a3229c1105b687dd1522b7c3fc6 ;;
  26.15.0-arm64) node_sha256=9e5b85bcf94d014fa1790a3215f9d72974ad5832fa9f9b9459fa01d415fd30af ;;
  *) fail "no pinned SHA-256 for Node $node_version ($node_arch) of .nvmrc; add it to this script (value from https://nodejs.org/dist/v$node_version/SHASUMS256.txt)" ;;
esac
if [ "$(/usr/local/bin/node --version 2>/dev/null || true)" != "v$node_version" ]; then
  node_tar="node-v$node_version-linux-$node_arch.tar.xz"
  node_tmp=$(mktemp -d)
  curl -fsSL -o "$node_tmp/$node_tar" "https://nodejs.org/dist/v$node_version/$node_tar"
  (cd "$node_tmp" && printf '%s  %s\n' "$node_sha256" "$node_tar" | sha256sum -c -)
  tar -xJf "$node_tmp/$node_tar" --strip-components=1 -C /usr/local
  rm -rf "$node_tmp"
fi
[ "$(/usr/local/bin/node --version)" = "v$node_version" ] || fail "node --version is not v$node_version after the install"

# 3. The non-root user. uid 1000 when free, any free uid otherwise.
if ! id wb >/dev/null 2>&1; then
  uid_args=()
  if ! getent passwd 1000 >/dev/null 2>&1; then
    uid_args=(--uid 1000)
  fi
  useradd "${uid_args[@]}" --create-home --home-dir /home/wb --shell /bin/bash wb
fi
chown -R wb:wb "$repo"

# 4. The toolchain homes of the image are world-writable; make them so if they are not.
for home_dir in "${CARGO_HOME:-/usr/local/cargo}" "${RUSTUP_HOME:-/usr/local/rustup}"; do
  if ! runuser -u wb -- test -w "$home_dir"; then
    chmod -R a+w "$home_dir"
    echo "ci-linux-setup: $home_dir was not writable for wb; made it world-writable"
  fi
done

# 5. rustfmt and clippy, as wb so the new files stay writable for wb.
runuser -u wb -- env HOME=/home/wb rustup component add --toolchain 1.99.0 rustfmt clippy

# 6. Web checks (WB-005 D-02). The npm packages come first, as wb, so the Playwright of the lockfile
# (never an unpinned download) is the one that installs the browsers. Root installs the system
# packages (apt) and, on x86_64 only, Google Chrome for the `chrome` project
# (/opt/google/chrome/chrome); wb installs the browser cache that Playwright reads at test time.
pw="$repo/node_modules/.bin/playwright"
runuser -u wb -- env HOME=/home/wb npm --prefix "$repo" ci --ignore-scripts --no-audit --no-fund
[ -x "$pw" ] || fail "$pw not found after npm ci"
"$pw" install-deps chromium firefox
if [ "$arch" = x86_64 ]; then
  "$pw" install --with-deps chrome
  [ -x /opt/google/chrome/chrome ] || fail "/opt/google/chrome/chrome not found after the Chrome install"
else
  echo "ci-linux-setup: SKIPPED the Google Chrome install on $arch: no Google Chrome build for this architecture (scripts/check-web.sh reports the chrome project as NOT RUN)"
fi
runuser -u wb -- env HOME=/home/wb "$pw" install chromium firefox

echo "ci-linux-setup: done"
