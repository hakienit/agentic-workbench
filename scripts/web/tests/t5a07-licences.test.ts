// 5A-07 (WB-005 Q-01, WB-004 PM-7 (a)): the licence check on scratch lockfiles.
// Each case writes a small lockfile v3 into a temp directory and runs the real script with
// --lock and --policy. A scratch lockfile (not a copy of the real one) keeps a case from
// passing or failing because of what the real tree holds; the real tree has its own test.
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { afterAll, describe, expect, it } from "vitest";

const repo = resolve(import.meta.dirname, "..", "..", "..");
const script = join(repo, "scripts/web/check-licences.mjs");
const REAL_POLICY = join(repo, "scripts/web/licence-policy.json");
const REAL_LOCK = join(repo, "package-lock.json");

// Created at load: the describe bodies below write their policy file while the tests are collected.
const work = realpathSync(mkdtempSync(join(tmpdir(), "wb-t5a07-")));
afterAll(() => {
  rmSync(work, { recursive: true, force: true });
});

type Entry = Record<string, unknown>;
type Policy = { allow: string[]; exceptions: Entry[] };

let counter = 0;
function write(name: string, value: unknown) {
  const path = join(work, `${String(++counter)}-${name}`);
  writeFileSync(path, JSON.stringify(value, null, 2));
  return path;
}

function lockOf(entries: Record<string, Entry>) {
  return write("lock.json", {
    name: "scratch",
    lockfileVersion: 3,
    packages: { "": { name: "scratch" }, ...entries },
  });
}

function check(lock: string, policy: string = REAL_POLICY) {
  const r = spawnSync(process.execPath, [script, "--lock", lock, "--policy", policy], {
    encoding: "utf8",
    timeout: 60_000,
  });
  return { code: r.status, out: r.stdout, err: r.stderr };
}

const OK_ENTRY: Record<string, Entry> = {
  "node_modules/scratch-ok": { version: "1.0.0", license: "MIT", dev: true },
};

describe("5A-07 licence check with the real policy", () => {
  it("5A-07 a lockfile of allowed licences exits 0 (control for the cases below)", () => {
    const r = check(lockOf(OK_ENTRY));
    expect(r.err).toBe("");
    expect(r.code).toBe(0);
  });

  const refused: [string, Entry, string][] = [
    ["GPL-3.0-only", { version: "1.2.3", license: "GPL-3.0-only", dev: true }, "GPL-3.0-only"],
    ["AGPL-3.0-only", { version: "2.0.1", license: "AGPL-3.0-only", dev: true }, "AGPL-3.0-only"],
    ["no licence field", { version: "3.1.0", dev: true }, "no licence"],
    [
      "MPL-2.0 that is not in the exception file",
      { version: "4.0.0", license: "MPL-2.0", dev: true },
      "MPL-2.0",
    ],
  ];

  it.each(refused)(
    "5A-07 a scratch dependency with %s exits 1 and names the package",
    (_label, entry, shown) => {
      const lock = lockOf({ ...OK_ENTRY, "node_modules/scratch-bad": entry });
      const r = check(lock);
      expect(r.code).toBe(1);
      expect(r.err).toContain(`scratch-bad@${String(entry["version"])}: ${shown}`);
      // only the scratch dependency is named: the allowed one is not blamed
      expect(r.err).not.toContain("scratch-ok");
    },
  );

  it("5A-07 an excepted dev package that is not a dev dependency exits 1 (production tree)", () => {
    // axe-core is excepted for scope dev with the licence string MPL-2.0 in the real policy.
    const policy = JSON.parse(readFileSync(REAL_POLICY, "utf8")) as Policy;
    expect(policy.exceptions.some((e) => e["package"] === "axe-core" && e["scope"] === "dev")).toBe(
      true,
    );
    const asDev = check(
      lockOf({
        ...OK_ENTRY,
        "node_modules/axe-core": { version: "4.14.1", license: "MPL-2.0", dev: true },
      }),
    );
    expect(asDev.err).toBe("");
    expect(asDev.code).toBe(0);
    const asProd = check(
      lockOf({ ...OK_ENTRY, "node_modules/axe-core": { version: "4.14.1", license: "MPL-2.0" } }),
    );
    expect(asProd.code).toBe(1);
    expect(asProd.err).toContain("axe-core@4.14.1: MPL-2.0: axe-core is in the production tree");
  });

  it("5A-07 an exception does not cover a different licence string of the same package", () => {
    const r = check(
      lockOf({
        ...OK_ENTRY,
        "node_modules/axe-core": { version: "4.14.1", license: "GPL-3.0-only", dev: true },
      }),
    );
    expect(r.code).toBe(1);
    expect(r.err).toContain("axe-core@4.14.1: GPL-3.0-only");
  });

  it("5A-07 the real lockfile and the real policy exit 0", () => {
    // Red until the EM writes the PM answers into the policy file and the PM answers L-2 khroma
    // (docs/specs/WB-005-tasks.md section 10). Not skipped, not inverted.
    const r = check(REAL_LOCK);
    expect(r.err).toBe("");
    expect(r.code).toBe(0);
  });
});

describe("5A-07 licence check expressions and exception scope (scratch policy)", () => {
  const policy = write("policy.json", {
    allow: ["MIT", "Apache-2.0", "ISC"],
    exceptions: [
      {
        package: "scratch-dev",
        licence: "MPL-2.0",
        scope: "dev",
        reason: "scratch",
        approval: "scratch",
      },
      {
        package: "scratch-dist",
        licence: "OFL-1.1",
        scope: "dist",
        reason: "scratch",
        approval: "scratch",
      },
      {
        package: "scratch-family-*",
        licence: "MPL-2.0",
        scope: "dev",
        reason: "scratch",
        approval: "scratch",
      },
    ],
  });

  const passes: [string, string, Entry][] = [
    [
      "OR with one allowed side",
      "node_modules/scratch-or",
      { version: "1.0.0", license: "(MPL-2.0 OR Apache-2.0)" },
    ],
    [
      "AND of two allowed ids",
      "node_modules/scratch-and",
      { version: "1.0.0", license: "MIT AND ISC" },
    ],
    [
      "an excepted dev package that is dev",
      "node_modules/scratch-dev",
      { version: "1.0.0", license: "MPL-2.0", dev: true },
    ],
    [
      "an excepted dev package that is devOptional",
      "node_modules/scratch-dev",
      { version: "1.0.0", license: "MPL-2.0", devOptional: true },
    ],
    [
      "an excepted dist package in production",
      "node_modules/scratch-dist",
      { version: "1.0.0", license: "OFL-1.1" },
    ],
    [
      "a package of an excepted family",
      "node_modules/scratch-family-arm64",
      { version: "1.0.0", license: "MPL-2.0", dev: true, optional: true },
    ],
    [
      "a nested install",
      "node_modules/a/node_modules/scratch-nested",
      { version: "1.0.0", license: "ISC" },
    ],
  ];

  it.each(passes)("5A-07 passes: %s", (_label, key, entry) => {
    const r = check(lockOf({ [key]: entry }), policy);
    expect(r.err).toBe("");
    expect(r.code).toBe(0);
  });

  const fails: [string, string, Entry, string][] = [
    [
      "AND with one side not allowed",
      "node_modules/scratch-and-bad",
      { version: "1.0.0", license: "MIT AND GPL-3.0-only" },
      "scratch-and-bad@1.0.0: MIT AND GPL-3.0-only",
    ],
    [
      "OR with no side allowed",
      "node_modules/scratch-or-bad",
      { version: "1.0.0", license: "EPL-2.0 OR GPL-3.0-or-later" },
      "scratch-or-bad@1.0.0: EPL-2.0 OR GPL-3.0-or-later",
    ],
    [
      "a WITH clause (unknown)",
      "node_modules/scratch-with",
      { version: "1.0.0", license: "MIT WITH Classpath-exception-2.0" },
      "scratch-with@1.0.0: MIT WITH Classpath-exception-2.0",
    ],
    [
      "SEE LICENSE IN (unknown)",
      "node_modules/scratch-see",
      { version: "1.0.0", license: "SEE LICENSE IN LICENSE.txt" },
      "scratch-see@1.0.0: SEE LICENSE IN LICENSE.txt",
    ],
    [
      "a legacy object licence (unknown)",
      "node_modules/scratch-object",
      { version: "1.0.0", license: { type: "MIT" } },
      "scratch-object@1.0.0: no licence",
    ],
    [
      "an array licence (unknown)",
      "node_modules/scratch-array",
      { version: "1.0.0", license: ["MIT"] },
      "scratch-array@1.0.0: no licence",
    ],
    [
      "an excepted dev package in production",
      "node_modules/scratch-dev",
      { version: "1.0.0", license: "MPL-2.0" },
      "scratch-dev@1.0.0: MPL-2.0: scratch-dev is in the production tree",
    ],
    [
      "the bare name of an excepted family",
      "node_modules/scratch-family-",
      { version: "1.0.0", license: "MPL-2.0", dev: true },
      "scratch-family-@1.0.0: MPL-2.0",
    ],
    [
      "an exception with a different licence string",
      "node_modules/scratch-dist",
      { version: "1.0.0", license: "OFL-1.0" },
      "scratch-dist@1.0.0: OFL-1.0",
    ],
  ];

  it.each(fails)("5A-07 fails: %s", (_label, key, entry, line) => {
    const r = check(lockOf({ ...OK_ENTRY, [key]: entry }), policy);
    expect(r.code).toBe(1);
    expect(r.err).toContain(line);
    expect(r.err).not.toContain("scratch-ok");
  });

  it("5A-07 a pending_pm entry grants nothing", () => {
    const pendingPolicy = write("pending-policy.json", {
      allow: ["MIT"],
      exceptions: [],
      pending_pm: {
        "L-2_exceptions": [{ package: "scratch-pending", licence: "MPL-2.0", scope: "dev" }],
      },
    });
    const r = check(
      lockOf({
        "node_modules/scratch-pending": { version: "1.0.0", license: "MPL-2.0", dev: true },
      }),
      pendingPolicy,
    );
    expect(r.code).toBe(1);
    expect(r.err).toContain("scratch-pending@1.0.0: MPL-2.0");
  });

  it("5A-07 a missing lockfile exits 1 and names it", () => {
    const missing = join(work, "no-such-lock.json");
    const r = check(missing, policy);
    expect(r.code).toBe(1);
    expect(r.err).toContain(missing);
  });
});
