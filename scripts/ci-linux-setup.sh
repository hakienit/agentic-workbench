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
# and Google Chrome as root; the browser cache as wb). WebKit is installed too (since 2026-12-22: the
# session cookie has no Secure on plain-http loopback, WB-003 amendment D-3, so the webkit project runs on Linux).
# Linux x86_64 and aarch64 only (other CPUs are refused). Google Chrome comes from Google's apt repository
# with the signing key pinned by fingerprint (step 6). It has no Linux arm64 build: on aarch64 the Chrome
# install is skipped, loudly, and scripts/check-web.sh then reports the chrome project as NOT RUN (never as passed).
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
# ca-certificates, curl and xz-utils are for the Node download of step 2 (Debian packages, no-op if present). git is for the
# tests of the ignored files (tests/d_ignored.rs, a unit test of wb-daemon): Debian trixie has 2.47, and the reftable half of
# t10i09 needs 2.45 or newer; scripts/check.sh refuses to go on with an older one.
apt-get install -y --no-install-recommends postgresql-17 postgresql-client-17 ca-certificates curl xz-utils git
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
  curl -fsSL --proto '=https' --proto-redir '=https' -o "$node_tmp/$node_tar" "https://nodejs.org/dist/v$node_version/$node_tar"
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
# The daemon refuses a program when a folder on the way to it belongs to another user or is writable by
# everyone (WB-010 10B, `config.rs`). The runner's user owns the parents of the checkout in the hosted
# container (/__w and below). Only on that throwaway machine root takes them; the log shows the old state.
up=$(dirname "$repo")
while [ "${GITHUB_ACTIONS:-}" = true ] && [ "$up" != / ]; do
  if [ "$(stat -c %u "$up")" -ne 0 ] || [ -n "$(find "$up" -maxdepth 0 -perm -0002)" ]; then
    echo "ci-linux-setup: $up was $(stat -c '%u:%g %a' "$up"); now root's and not writable by others"
    chown root:root "$up"
    chmod o-w "$up"
  fi
  up=$(dirname "$up")
done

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
"$pw" install-deps chromium firefox webkit
if [ "$arch" = x86_64 ]; then
  # Google Chrome from Google's signed apt repository (WB-007 area A; replaces Playwright's unsigned
  # `install chrome`). The signing key is pinned by the fingerprint of its PRIMARY key: the downloaded
  # key file must hold exactly that one primary key (an extra primary fails), only that primary is
  # exported into the keyring that the apt source names with signed-by, and everything is checked
  # before the keyring is installed (fail closed). To rotate: read the new fingerprint at
  # https://www.google.com/linuxrepositories/ and change chrome_key_fpr.
  chrome_key_fpr=EB4C1BFD4F042F6DDDCCEC917721F63BD38B4796
  chrome_key_url=https://dl.google.com/linux/linux_signing_key.pub
  chrome_keyring=/etc/apt/keyrings/google-chrome.gpg
  chrome_list=/etc/apt/sources.list.d/wb-google-chrome.list  # a name the Chrome package does not touch (it deletes a google-chrome.list)
  chrome_source="deb [arch=amd64 signed-by=$chrome_keyring] https://dl.google.com/linux/chrome/deb/ stable main"
  apt-get update
  apt-get install -y --no-install-recommends ca-certificates curl gpg gpg-agent
  chrome_tmp=$(mktemp -d)
  chmod 700 "$chrome_tmp"
  mkdir -m 700 "$chrome_tmp/gnupg"
  trap 'GNUPGHOME="$chrome_tmp/gnupg" gpgconf --kill all >/dev/null 2>&1 || true; rm -rf "$chrome_tmp"' EXIT
  export GNUPGHOME="$chrome_tmp/gnupg"
  chrome_primary_fprs() {  # the fingerprints of the primary keys of a key file, one per line (subkeys skipped)
    gpg --batch --no-tty --show-keys --with-colons --fingerprint "$1" \
      | awk -F: '$1 == "pub" { want = 1; next } $1 == "fpr" && want { print $10; want = 0 }'
  }
  chrome_mismatch="the primary key of the Google signing key is not the pinned $chrome_key_fpr (see https://www.google.com/linuxrepositories/); nothing was installed"
  curl -fsSL --retry 3 --proto '=https' --tlsv1.2 -o "$chrome_tmp/key.pub" "$chrome_key_url"
  got_fprs=$(chrome_primary_fprs "$chrome_tmp/key.pub") || fail "cannot read the downloaded key file $chrome_key_url"
  # Control for the check above: it reads the downloaded file as gpg parses it, so the check on the exported
  # file below (what gpg --export really wrote, the bytes apt will trust) is the one that binds the keyring.
  [ "$got_fprs" = "$chrome_key_fpr" ] || fail "downloaded key file holds primary key(s) '$got_fprs': $chrome_mismatch"
  gpg --batch --no-tty --import "$chrome_tmp/key.pub"
  gpg --batch --no-tty --export "$chrome_key_fpr" >"$chrome_tmp/pinned.gpg"
  got_fprs=$(chrome_primary_fprs "$chrome_tmp/pinned.gpg") || fail "cannot read the exported key file"
  [ "$got_fprs" = "$chrome_key_fpr" ] || fail "exported key file holds primary key(s) '$got_fprs': $chrome_mismatch"
  install -d -m 0755 /etc/apt/keyrings
  install -m 0644 "$chrome_tmp/pinned.gpg" "$chrome_keyring"
  unset GNUPGHOME
  printf '%s\n' "$chrome_source" >"$chrome_list"
  # UNVERIFIED until the hosted x86_64 run (read from the Chromium sources, chrome/installer/linux/common/apt.include
  # and debian/postinst, not run): the google-chrome-stable package deletes a matching google-chrome.list and
  # writes its OWN signed source /etc/apt/sources.list.d/google-chrome.sources (URI
  # https://dl.google.com/linux/chrome-stable/deb/, Signed-By=/usr/share/keyrings/google-chrome.gpg, an embedded
  # key with the same primary). The opt-out is repo_add_once="false" in /etc/default/google-chrome; it does not
  # work while a matching google-chrome.list exists, which is why our list has another name. Fail closed: any
  # Google Chrome source other than ours after the install is a hard failure that names the file.
  printf 'repo_add_once="false"\n' >/etc/default/google-chrome
  apt-get update
  apt-get install -y --no-install-recommends google-chrome-stable
  google-chrome --version
  [ -x /opt/google/chrome/chrome ] || fail "/opt/google/chrome/chrome not found after the Chrome install"
  other_sources=$(grep -rlE 'dl\.google\.com/linux/chrome' /etc/apt/sources.list /etc/apt/sources.list.d 2>/dev/null | grep -vxF "$chrome_list" || true)
  [ -z "$other_sources" ] || fail "the Chrome package added a Google Chrome apt source besides $chrome_list: $(printf '%s' "$other_sources" | tr '\n' ' ')(see the comment above; the hosted x86_64 run must show: ls /etc/apt/sources.list.d /usr/share/keyrings; cat /etc/default/google-chrome)"
  apt-get update
  rm -rf /var/lib/apt/lists/*
else
  echo "ci-linux-setup: SKIPPED the Google Chrome install on $arch: no Google Chrome build for this architecture (scripts/check-web.sh reports the chrome project as NOT RUN)"
fi
runuser -u wb -- env HOME=/home/wb "$pw" install chromium firefox webkit

echo "ci-linux-setup: done"
