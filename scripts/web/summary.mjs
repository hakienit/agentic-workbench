#!/usr/bin/env node
// 5A-10: one summary line over the Vitest and Playwright JSON reports. WB-005 tasks 2.2.
// WB-008 E-02 adds a line for the browser criteria 8E of step E1, under the same rule.
//
//   node scripts/web/summary.mjs --vitest <json> --playwright <json>
//
// Rule: a criterion counts as passing only when at least one test whose title starts with its
// id (5A-NN) passed AND no test with that id failed. Passed means Vitest status "passed" or
// Playwright status "expected" (a test.fail that failed is "expected"). Failed means any other
// outcome that is not a skip: Vitest "failed"; Playwright "unexpected" (including timeouts) and
// "flaky" (a failed first attempt counts as a failure here: the gate runs with retries 0).
// Skipped tests are listed and never count as passes. Any failing test with an id fails the
// gate, even for an id outside the expected list. Exit 1 names every id that does not count.
import { readFileSync } from "node:fs";
import { parseArgs } from "node:util";

const range = (from, to) =>
  Array.from({ length: to - from + 1 }, (_, i) => `5A-${String(from + i).padStart(2, "0")}`);

// 5A-05 and 5A-06 are the npm ci and build steps; 5A-09, 5A-11 to 5A-19 and 5A-69 are cargo
// tests (keyed by scripts/check.sh); 5A-64 is the scan step. None of them has a test in these
// two reports.
const EXPECTED_VITEST = [...range(1, 4), "5A-07", "5A-08"];
// WB_NO_CHROME=1 (set by scripts/check-web.sh on Linux non-x86_64 only: no Google Chrome build)
// leaves the chrome project out, so 5A-63 is not run: it is listed as not run, never as passed.
const NO_CHROME = process.env.WB_NO_CHROME === "1";
const EXPECTED_PLAYWRIGHT = [...range(20, 63), ...range(65, 68), "5A-70"].filter(
  (id) => !(NO_CHROME && id === "5A-63"),
);
// WB_NO_WEBKIT=1 leaves the webkit project out. Nothing sets it since 2026-12-22: scripts/check-web.sh
// unsets it and the webkit project is required on macOS and on Linux (it was left out on Linux from
// 2026-12-16, until WB-003 amendment D-3 removed Secure from the cookie on plain-http loopback). The
// switch stays for a deliberate, named exception. No criterion leaves the expected list: each still has
// chromium (and firefox) tests. The line below says which proof is missing.
const NO_WEBKIT = process.env.WB_NO_WEBKIT === "1";
// WB-008 step E1. 8E-39 and 8E-24 to 8E-35, 8E-45 to 8E-54 come with step E2 (task E-04).
// 8E-44 is the seed scan step of scripts/check-web.sh (an ignored cargo test), not in a report.
const EXPECTED_8E = [
  ...Array.from({ length: 23 }, (_, i) => `8E-${String(i + 1).padStart(2, "0")}`),
  ...[36, 37, 38, 40, 41, 42, 43].map((n) => `8E-${n}`),
];
const ID = /^(5A-\d\d|8E-\d\d|3A-37)(?!\d)/;

function die(message) {
  console.error(`summary: ${message}`);
  process.exit(1);
}

function readReport(path, what) {
  try {
    return JSON.parse(readFileSync(path, "utf8"));
  } catch (error) {
    return die(`cannot read ${what} report ${path}: ${error.message}`);
  }
}

// Each source returns [{ title, outcome }] with outcome "passed", "failed" or "skipped".
function vitestTests(report) {
  if (!Array.isArray(report.testResults)) die("vitest report has no testResults");
  const outcome = (status) =>
    status === "passed"
      ? "passed"
      : ["skipped", "pending", "todo", "disabled"].includes(status)
        ? "skipped"
        : "failed";
  return report.testResults
    .flatMap((file) => file.assertionResults ?? [])
    .map((test) => ({ title: test.title, outcome: outcome(test.status), detail: test.status }));
}

function playwrightTests(report) {
  const tests = [];
  const outcome = (status) =>
    status === "expected" ? "passed" : status === "skipped" ? "skipped" : "failed";
  const walk = (suite) => {
    for (const spec of suite.specs ?? []) {
      for (const test of spec.tests ?? []) {
        const project = test.projectName ? ` [${test.projectName}]` : "";
        tests.push({
          title: spec.title,
          project: test.projectName,
          outcome: outcome(test.status),
          detail: `${test.status}${project}`,
        });
      }
    }
    for (const child of suite.suites ?? []) walk(child);
  };
  if (!Array.isArray(report.suites)) die("playwright report has no suites");
  for (const suite of report.suites) walk(suite);
  return tests;
}

let values;
try {
  ({ values } = parseArgs({
    options: { vitest: { type: "string" }, playwright: { type: "string" } },
    strict: true,
  }));
} catch (error) {
  die(`${error.message}\nusage: summary.mjs --vitest <json> --playwright <json>`);
}
if (!values.vitest || !values.playwright) {
  die("usage: summary.mjs --vitest <json> --playwright <json>");
}

const byId = new Map();
const projectPassed = new Map();
let passingTests = 0;
let passing8E = 0;
const tests = [
  ...vitestTests(readReport(values.vitest, "vitest")),
  ...playwrightTests(readReport(values.playwright, "playwright")),
];
for (const test of tests) {
  if (test.project !== undefined && test.outcome === "passed") {
    projectPassed.set(test.project, (projectPassed.get(test.project) ?? 0) + 1);
  }
  const id = ID.exec(test.title ?? "")?.[1];
  if (id === undefined) continue;
  const entry = byId.get(id) ?? { passed: 0, failed: [], skipped: [] };
  if (test.outcome === "passed") {
    entry.passed++;
    if (id.startsWith("8E-")) passing8E++;
    else passingTests++;
  } else if (test.outcome === "failed") {
    entry.failed.push(`${test.title} (${test.detail})`);
  } else {
    entry.skipped.push(`${test.title} (${test.detail})`);
  }
  byId.set(id, entry);
}

const expected = [...EXPECTED_VITEST, ...EXPECTED_PLAYWRIGHT];
const counts = (id) => byId.get(id)?.passed > 0 && byId.get(id).failed.length === 0;
const covered = expected.filter(counts).length;
console.log(
  `5A (web) ${covered}/${expected.length} criteria with a passing test and no failing test, ${passingTests} passing tests`,
);
console.log(
  `8E (web) ${EXPECTED_8E.filter(counts).length}/${EXPECTED_8E.length} criteria with a passing test and no failing test, ${passing8E} passing tests`,
);
if (NO_CHROME) {
  console.log(
    "5A-63 NOT RUN (chrome project: no Google Chrome build on this architecture); not counted as passed",
  );
}

if (NO_WEBKIT) {
  console.log(
    "webkit project NOT RUN (WB_NO_WEBKIT=1); the cookie-engine criteria 5A-28, 5A-34, 5A-61 and 5A-62 are proven by chromium and firefox only here; not counted as passed",
  );
}

for (const [id, entry] of byId) {
  for (const title of entry.skipped) console.log(`${id} SKIPPED (not counted as a pass): ${title}`);
  for (const title of entry.failed) console.error(`${id} FAILED: ${title}`);
}
const failing = [...byId].filter(([, entry]) => entry.failed.length > 0).map(([id]) => id);
// 3A-37 (WB-003) is a browser criterion with no cargo test: required here, outside the 5A count.
const missing = [...expected, ...EXPECTED_8E, "3A-37"].filter(
  (id) => !failing.includes(id) && !counts(id),
);
// Every required browser project must have run at least one passing test (a project that never
// ran, or ran only failing tests, is not covered by the other engines).
const requiredProjects = [
  "chromium",
  "firefox",
  ...(NO_WEBKIT ? [] : ["webkit"]),
  ...(NO_CHROME ? [] : ["chrome"]),
];
const idleProjects = requiredProjects.filter((name) => !(projectPassed.get(name) > 0));
const problems = [];
if (idleProjects.length > 0) {
  problems.push(`no passing test in required browser project: ${idleProjects.join(", ")}`);
}
if (failing.length > 0) problems.push(`failing test for: ${failing.join(", ")}`);
if (missing.length > 0) problems.push(`no passing test for: ${missing.join(", ")}`);
if (problems.length > 0) die(problems.join("; "));
