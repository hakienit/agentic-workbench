// 5A-10 (WB-005 D-01): the web summary counts a criterion only when it has a passing test and
// no failing test. Reports are hand-made files in a temp directory; the real script runs on
// them, so nothing in the tree is written and no build or network is needed.
import { spawnSync } from "node:child_process";
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const repo = resolve(import.meta.dirname, "..", "..", "..");
const script = join(repo, "scripts/web/summary.mjs");

const ids = (from: number, to: number) =>
  Array.from({ length: to - from + 1 }, (_, i) => `5A-${String(from + i).padStart(2, "0")}`);
const VITEST_IDS = [...ids(1, 4), "5A-07", "5A-08"];
const PLAYWRIGHT_IDS = [...ids(20, 63), ...ids(65, 68), "5A-70"];

// WB-008: 8E-01 to 8E-54 without 8E-44 (the seed scan).
const IDS_8E = Array.from({ length: 54 }, (_, i) => i + 1)
  .filter((n) => n !== 44)
  .map((n) => `8E-${String(n).padStart(2, "0")}`);

type Outcome = { title: string; status: string; project?: string };
const vitestReport = (tests: Outcome[]) => ({
  testResults: [{ assertionResults: tests }],
});
const playwrightReport = (tests: Outcome[]) => ({
  suites: [
    {
      title: "login.spec.ts",
      specs: [],
      suites: [
        {
          title: "group",
          specs: tests.map((t) => ({
            title: t.title,
            tests: [{ projectName: t.project ?? "chromium", status: t.status }],
          })),
        },
      ],
    },
  ],
});
const allVitest = (status = "passed") => VITEST_IDS.map((id) => ({ title: `${id} case`, status }));
// One test per id in chromium, plus one test in each other required project (firefox, webkit, chrome).
const allPlaywright = (status = "expected"): Outcome[] => [
  ...[...PLAYWRIGHT_IDS, ...IDS_8E].map((id) => ({ title: `${id} case`, status })),
  { title: "5A-28 firefox case", status, project: "firefox" },
  { title: "5A-34 webkit case", status, project: "webkit" },
  { title: "5A-63 chrome case", status, project: "chrome" },
  { title: "3A-37 case", status },
];
const without = (tests: Outcome[], project: string) => tests.filter((t) => t.project !== project);

let work: string;
beforeAll(() => {
  work = realpathSync(mkdtempSync(join(tmpdir(), "wb-t5a10-")));
});
afterAll(() => {
  rmSync(work, { recursive: true, force: true });
});

function run(vitest: Outcome[], playwright: Outcome[], env: Record<string, string> = {}) {
  const v = join(work, "vitest.json");
  const p = join(work, "playwright.json");
  writeFileSync(v, JSON.stringify(vitestReport(vitest)));
  writeFileSync(p, JSON.stringify(playwrightReport(playwright)));
  const base = { ...process.env };
  delete base.WB_NO_CHROME;
  delete base.WB_NO_WEBKIT;
  const r = spawnSync(process.execPath, [script, "--vitest", v, "--playwright", p], {
    cwd: repo,
    encoding: "utf8",
    env: { ...base, ...env },
  });
  return { code: r.status, out: r.stdout, err: r.stderr };
}

describe("5A-10 web summary", () => {
  it("5A-10 all criteria passing: exit 0 and the count line", () => {
    const r = run(allVitest(), allPlaywright());
    expect(r.code).toBe(0);
    expect(r.out).toContain("5A (web) 55/55 criteria");
    expect(r.err).toBe("");
  });

  it("5A-10 the 8E criteria of WB-008 have their own line and are required", () => {
    const all = run(allVitest(), allPlaywright());
    expect(all.out).toContain("8E (web) 53/53 criteria");
    const r = run(
      allVitest(),
      allPlaywright().filter((t) => !t.title.startsWith("8E-11 ")),
    );
    expect(r.code).toBe(1);
    expect(r.out).toContain("8E (web) 52/53 criteria");
    expect(r.out).toContain("5A (web) 55/55 criteria");
    expect(r.err).toContain("no passing test for: 8E-11");
  });

  it("5A-10 a failing test among passing ones of the same id fails the gate, with its title", () => {
    const pw = [
      ...allPlaywright(),
      { title: "5A-70 sign-out again keeps the alert", status: "unexpected" },
    ];
    const r = run(allVitest(), pw);
    expect(r.code).toBe(1);
    expect(r.err).toContain(
      "5A-70 FAILED: 5A-70 sign-out again keeps the alert (unexpected [chromium])",
    );
    expect(r.err).toContain("failing test for: 5A-70");
    expect(r.out).toContain("54/55 criteria");
  });

  it.each([
    ["unexpected (timeout or assertion)", "unexpected"],
    ["flaky (failed first attempt)", "flaky"],
  ])("5A-10 a Playwright test with status %s is a failure", (_name, status) => {
    const pw = allPlaywright().map((t) => (t.title.startsWith("5A-30 ") ? { ...t, status } : t));
    const r = run(allVitest(), pw);
    expect(r.code).toBe(1);
    expect(r.err).toContain("5A-30 FAILED");
  });

  it("5A-10 a failing Vitest test among passing ones fails the gate", () => {
    const v = [...allVitest(), { title: "5A-07 extra case", status: "failed" }];
    const r = run(v, allPlaywright());
    expect(r.code).toBe(1);
    expect(r.err).toContain("5A-07 FAILED: 5A-07 extra case (failed)");
  });

  it("5A-10 a failing test of an id outside the expected list still fails the gate", () => {
    const r = run(allVitest(), [
      ...allPlaywright(),
      { title: "5A-64 extra", status: "unexpected" },
    ]);
    expect(r.code).toBe(1);
    expect(r.err).toContain("failing test for: 5A-64");
  });

  it("5A-10 an expected-status test.fail counts as a pass", () => {
    const pw = [...allPlaywright(), { title: "5A-62 discovery case", status: "expected" }];
    const r = run(allVitest(), pw);
    expect(r.code).toBe(0);
  });

  it("5A-10 skipped tests only: not counted, listed, exit 1", () => {
    const pw = allPlaywright().map((t) =>
      t.title.startsWith("5A-41 ") ? { ...t, status: "skipped" } : t,
    );
    const r = run(allVitest(), pw);
    expect(r.code).toBe(1);
    expect(r.out).toContain(
      "5A-41 SKIPPED (not counted as a pass): 5A-41 case (skipped [chromium])",
    );
    expect(r.err).toContain("no passing test for: 5A-41");
    expect(r.out).toContain("54/55 criteria");
  });

  it("5A-10 a Vitest todo or skipped test is skipped, not passed", () => {
    const v = allVitest().map((t) => (t.title.startsWith("5A-08 ") ? { ...t, status: "todo" } : t));
    const r = run(v, allPlaywright());
    expect(r.code).toBe(1);
    expect(r.err).toContain("no passing test for: 5A-08");
  });

  it("5A-10 a skipped test next to a passing one is listed but the id still counts", () => {
    const pw = [...allPlaywright(), { title: "5A-41 webkit only", status: "skipped" }];
    const r = run(allVitest(), pw);
    expect(r.code).toBe(0);
    expect(r.out).toContain("5A-41 SKIPPED");
  });

  it("5A-10 an id with no test at all is named as missing", () => {
    const pw = allPlaywright().filter((t) => !t.title.startsWith("5A-40 "));
    const r = run(allVitest(), pw);
    expect(r.code).toBe(1);
    expect(r.err).toContain("no passing test for: 5A-40");
  });

  it("5A-10 5A-70 is an expected id", () => {
    const pw = allPlaywright().filter((t) => !t.title.startsWith("5A-70 "));
    const r = run(allVitest(), pw);
    expect(r.code).toBe(1);
    expect(r.err).toContain("no passing test for: 5A-70");
  });

  it("5A-10 3A-37 is required, outside the 5A count", () => {
    const pw = allPlaywright().filter((t) => !t.title.startsWith("3A-37 "));
    const r = run(allVitest(), pw);
    expect(r.code).toBe(1);
    expect(r.err).toContain("no passing test for: 3A-37");
    expect(r.out).toContain("55/55 criteria");
  });

  it("5A-10 WB_NO_CHROME=1 drops 5A-63 and says so; without it 5A-63 is required", () => {
    const pw = allPlaywright().filter((t) => !t.title.startsWith("5A-63 "));
    const without = run(allVitest(), pw);
    expect(without.code).toBe(1);
    expect(without.err).toContain("no passing test for: 5A-63");
    const withEnv = run(allVitest(), pw, { WB_NO_CHROME: "1" });
    expect(withEnv.code).toBe(0);
    expect(withEnv.out).toContain("54/54 criteria");
    expect(withEnv.out).toContain("5A-63 NOT RUN");
  });

  it("5A-10 every required browser project with a passing test: exit 0", () => {
    const r = run(allVitest(), allPlaywright());
    expect(r.code).toBe(0);
    expect(r.err).toBe("");
  });

  it("5A-10 a firefox project with no passing test fails the gate, naming the project", () => {
    const r = run(allVitest(), without(allPlaywright(), "firefox"));
    expect(r.code).toBe(1);
    expect(r.err).toContain("no passing test in required browser project: firefox");
  });

  it("5A-10 a firefox project whose tests all failed is as missing as one that did not run", () => {
    const pw = allPlaywright().map((t) =>
      t.project === "firefox" ? { ...t, status: "unexpected" } : t,
    );
    const r = run(allVitest(), pw);
    expect(r.code).toBe(1);
    expect(r.err).toContain("no passing test in required browser project: firefox");
  });

  it("5A-10 a chrome project that did not run fails unless WB_NO_CHROME=1", () => {
    const pw = without(allPlaywright(), "chrome");
    const missing = run(allVitest(), pw);
    expect(missing.code).toBe(1);
    expect(missing.err).toContain("no passing test in required browser project: chrome");
    // 5A-63 still has its chromium test here, so only the project rule is under test.
    const skipped = run(allVitest(), pw, { WB_NO_CHROME: "1" });
    expect(skipped.code).toBe(0);
  });

  it("5A-10 a webkit project that did not run fails unless WB_NO_WEBKIT=1", () => {
    const pw = without(allPlaywright(), "webkit");
    const missing = run(allVitest(), pw);
    expect(missing.code).toBe(1);
    expect(missing.err).toContain("no passing test in required browser project: webkit");
    const skipped = run(allVitest(), pw, { WB_NO_WEBKIT: "1" });
    expect(skipped.code).toBe(0);
  });

  it("5A-10 several idle required projects are all named", () => {
    const pw = without(without(allPlaywright(), "webkit"), "chrome");
    const r = run(allVitest(), pw);
    expect(r.code).toBe(1);
    expect(r.err).toContain("no passing test in required browser project: webkit, chrome");
  });

  it("5A-10 WB_NO_WEBKIT=1 prints the webkit NOT RUN line and drops no criterion", () => {
    const without = run(allVitest(), allPlaywright());
    expect(without.out).not.toContain("webkit project NOT RUN");
    const withEnv = run(allVitest(), allPlaywright(), { WB_NO_WEBKIT: "1" });
    expect(withEnv.code).toBe(0);
    expect(withEnv.out).toContain("55/55 criteria");
    expect(withEnv.out).toContain("webkit project NOT RUN (WB_NO_WEBKIT=1)");
    expect(withEnv.out).toContain(
      "5A-28, 5A-34, 5A-61 and 5A-62 are proven by chromium and firefox only",
    );
  });
});
