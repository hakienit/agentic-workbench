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

# The webkit project runs on every platform (it was left out on Linux from 2026-12-16 to 2026-12-22,
# until WB-003 amendment D-3 sent the session cookie without Secure on plain-http loopback). The
# variable is unset here and never taken from the caller, so a caller cannot switch the check off.
unset WB_NO_WEBKIT

step "browsers present"
[ -z "$no_chrome_msg" ] || echo "$no_chrome_msg"
node - <<'EOF'
const fs = require("node:fs");
const { chromium, firefox, webkit } = require("@playwright/test");
const missing = [];
const engines = [["chromium", chromium], ["firefox", firefox], ["webkit", webkit]];
for (const [name, browser] of engines) {
  const path = browser.executablePath();
  if (!path || !fs.existsSync(path)) missing.push(name);
}
// Google Chrome for the `chrome` project: its system path per platform (never installed here).
const chromePath = { darwin: "/Applications/Google Chrome.app", linux: "/opt/google/chrome/chrome" }[process.platform];
const chrome = process.env.WB_NO_CHROME === "1" || (chromePath !== undefined && fs.existsSync(chromePath));
if (missing.length > 0 || !chrome) {
  if (missing.length > 0) {
    console.error(`check-web.sh: Playwright browsers missing (${missing.join(", ")}); run: npx playwright install chromium firefox webkit`);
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
# No file of an earlier run may stand in for one that this run did not write.
rm -f target/e2e/{seeds.txt,db.sql,report.json}
# A failed run prints the most, so it is scanned too: keep both exit codes and judge them after the scan.
e2e_rc=0
npm run test:e2e || e2e_rc=$?
# ^C or SIGTERM that npm turned into an exit code: stop here, do not go on to cargo.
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
  # No summary of a failed run: its report may be absent or cut short, and these lines must come last.
  echo "check-web.sh: web summary (5A-10) NOT RUN" >&2
  echo "check-web.sh: e2e run: exit $e2e_rc" >&2
  echo "check-web.sh: e2e output scan (5A-64): $verdict" >&2
  [ "$scan_rc" -eq 0 ] || exit "$scan_rc"
  exit "$e2e_rc"
fi

step "web summary (5A-10)"
node scripts/web/summary.mjs --vitest target/web/vitest.json --playwright target/e2e/report.json
[ -z "$no_chrome_msg" ] || echo "$no_chrome_msg"
