#!/usr/bin/env bash
# The web checks of WB-005 (tasks 2.2, ADR-0023 point 7). Run from anywhere; takes no options.
# scripts/check.sh calls this last (WB-005 D-02); it can also run alone once these are set:
#   WB_SERVER_BIN (failpoints build of wb-server), WB_TEST_OWNER_DATABASE_URL,
#   WB_TEST_APP_DATABASE_URL (scripts/pg-test-cluster.sh start, then source the printed file).
# Sources nothing: nvm.sh is never loaded. Works with macOS bash 3.2.
set -euo pipefail

[ "$#" -eq 0 ] || { echo "check-web.sh: takes no options" >&2; exit 2; }
cd "$(dirname "${BASH_SOURCE[0]}")/.."

# Test seeds and the e2e data dump hold throwaway secrets: remove them whatever the outcome.
trap 'rm -f "$PWD/target/e2e/seeds.txt" "$PWD/target/e2e/db.sql"' EXIT

step() { echo "==> $*"; }

step "node per .nvmrc"
# 5A-09: the Node of .nvmrc, found on PATH or under nvm, never skipped, never a different one.
[ -f .nvmrc ] || { echo "check-web.sh: .nvmrc is missing (it pins the Node version)" >&2; exit 1; }
want="v$(tr -d '[:space:]' < .nvmrc)"
if [ "$(node --version 2>/dev/null || true)" != "$want" ]; then
  cand="${NVM_DIR:-$HOME/.nvm}/versions/node/$want/bin"
  if [ -x "$cand/node" ]; then PATH="$cand:$PATH"; export PATH; fi
fi
have="$(node --version 2>/dev/null || echo none)"
[ "$have" = "$want" ] || {
  echo "check-web.sh: Node $want per .nvmrc is needed (found: $have); install it with: nvm install ${want#v}" >&2
  exit 1
}
# npm is the one beside that node.
node_bin="$(dirname "$(command -v node)")"
PATH="$node_bin:$PATH"; export PATH

step "npm ci --ignore-scripts"
npm ci --ignore-scripts --no-audit --no-fund

step "npm run lint"
npm run lint
step "npm run format:check"
npm run format:check

step "npm run typecheck"
npm run typecheck

step "npm run check:api"
npm run check:api

step "npm run check:licences"
npm run check:licences

step "npm test"
mkdir -p target/web target/e2e
npm test

step "npm run build"
npm run build
test -f apps/web/dist/index.html

# Google Chrome has no Linux arm64 build: the chrome project (5A-63) is an explicit, named skip on
# Linux non-x86_64 only. macOS and x86_64 Linux keep the hard requirement. The variable is set or
# unset here from the machine, never taken from the caller, so it cannot switch the check off elsewhere.
unset WB_NO_CHROME
no_chrome_msg=""
if [ "$(uname -s)" = Linux ] && [ "$(uname -m)" != x86_64 ]; then
  no_chrome_msg="check-web: chrome project NOT RUN on $(uname -m): no Google Chrome build for this architecture; proven only on x86_64 Linux or macOS"
  export WB_NO_CHROME=1
fi

# Playwright's Linux WebKit (WebKitGTK, libsoup) drops Secure cookies on plain-http loopback (PM
# decision and probe, 2026-12-16): on Linux, any architecture, the webkit project is an explicit,
# named NOT RUN, never a pass. macOS keeps webkit mandatory. Same rule as WB_NO_CHROME: set here from
# the machine, never taken from the caller.
unset WB_NO_WEBKIT
no_webkit_msg=""
if [ "$(uname -s)" = Linux ]; then
  no_webkit_msg="check-web: webkit project NOT RUN on Linux: Playwright's Linux WebKit drops Secure cookies on plain-http loopback (probe 2026-12-16); proven on macOS only (Safari: manual 5B)"
  export WB_NO_WEBKIT=1
fi

step "browsers present"
[ -z "$no_webkit_msg" ] || echo "$no_webkit_msg"
[ -z "$no_chrome_msg" ] || echo "$no_chrome_msg"
node - <<'EOF'
const fs = require("node:fs");
const { chromium, firefox, webkit } = require("@playwright/test");
const missing = [];
const engines = [["chromium", chromium], ["firefox", firefox]];
if (process.env.WB_NO_WEBKIT !== "1") engines.push(["webkit", webkit]);
for (const [name, browser] of engines) {
  const path = browser.executablePath();
  if (!path || !fs.existsSync(path)) missing.push(name);
}
// Google Chrome for the `chrome` project: its system path per platform (never installed here).
const chromePath = { darwin: "/Applications/Google Chrome.app", linux: "/opt/google/chrome/chrome" }[process.platform];
const chrome = process.env.WB_NO_CHROME === "1" || (chromePath !== undefined && fs.existsSync(chromePath));
if (missing.length > 0 || !chrome) {
  if (missing.length > 0) {
    console.error(`check-web.sh: Playwright browsers missing (${missing.join(", ")}); run: npx playwright install chromium firefox${process.env.WB_NO_WEBKIT === "1" ? "" : " webkit"}`);
  }
  if (!chrome) console.error(`check-web.sh: install Google Chrome (${chromePath ?? "no supported path on " + process.platform}) for the chrome project`);
  process.exit(1);
}
EOF

step "npm run check:mermaid"
npm run check:mermaid

step "npm run test:e2e"
for var in WB_SERVER_BIN WB_TEST_OWNER_DATABASE_URL WB_TEST_APP_DATABASE_URL; do
  if [ -z "${!var:-}" ]; then
    echo "check-web.sh: $var is not set (see the header of scripts/check-web.sh)" >&2
    exit 1
  fi
done
[ -x "$WB_SERVER_BIN" ] || { echo "check-web.sh: WB_SERVER_BIN is not an executable file: $WB_SERVER_BIN" >&2; exit 1; }
npm run test:e2e

step "e2e output scan (5A-64)"
WB_E2E_DIR="$PWD/target/e2e" cargo test -q -p wb-acceptance --test w_e2e_scan -- --ignored

step "web summary (5A-10)"
node scripts/web/summary.mjs --vitest target/web/vitest.json --playwright target/e2e/report.json
[ -z "$no_webkit_msg" ] || echo "$no_webkit_msg"
[ -z "$no_chrome_msg" ] || echo "$no_chrome_msg"
