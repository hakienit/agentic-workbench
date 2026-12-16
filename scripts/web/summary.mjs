#!/usr/bin/env node
// 5A-10: one summary line over the Vitest and Playwright JSON reports. WB-005 tasks 2.2.
//
//   node scripts/web/summary.mjs --vitest <json> --playwright <json>
//
// A criterion counts when at least one test whose title starts with its id (5A-NN) passed
// (Vitest status "passed", Playwright status "expected"). An expected id with no passing test
// is named on stderr and the exit code is 1.
import { readFileSync } from "node:fs";
import { parseArgs } from "node:util";

const range = (from, to) =>
  Array.from({ length: to - from + 1 }, (_, i) => `5A-${String(from + i).padStart(2, "0")}`);

// 5A-05 and 5A-06 are the npm ci and build steps; 5A-09 and 5A-11 to 5A-19 are cargo tests;
// 5A-64 is the scan step. None of them has a test in these two reports.
const EXPECTED_VITEST = [...range(1, 4), "5A-07", "5A-08"];
const EXPECTED_PLAYWRIGHT = [...range(20, 63), ...range(65, 68)];
const ID = /^(5A-\d\d)(?!\d)/;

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

function vitestPassed(report) {
  if (!Array.isArray(report.testResults)) die("vitest report has no testResults");
  return report.testResults
    .flatMap((file) => file.assertionResults ?? [])
    .filter((test) => test.status === "passed")
    .map((test) => test.title);
}

function playwrightPassed(report) {
  const titles = [];
  const walk = (suite) => {
    for (const spec of suite.specs ?? []) {
      for (const test of spec.tests ?? []) {
        if (test.status === "expected") titles.push(spec.title);
      }
    }
    for (const child of suite.suites ?? []) walk(child);
  };
  if (!Array.isArray(report.suites)) die("playwright report has no suites");
  for (const suite of report.suites) walk(suite);
  return titles;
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

const passing = new Map();
let passingTests = 0;
const titles = [
  ...vitestPassed(readReport(values.vitest, "vitest")),
  ...playwrightPassed(readReport(values.playwright, "playwright")),
];
for (const title of titles) {
  const id = ID.exec(title ?? "")?.[1];
  if (id === undefined) continue;
  passing.set(id, (passing.get(id) ?? 0) + 1);
  passingTests++;
}

const expected = [...EXPECTED_VITEST, ...EXPECTED_PLAYWRIGHT];
const missing = expected.filter((id) => !passing.has(id));
const covered = expected.length - missing.length;
console.log(
  `5A (web) ${covered}/${expected.length} criteria with a passing test, ${passingTests} passing tests`,
);
if (missing.length > 0) die(`no passing test for: ${missing.join(", ")}`);
