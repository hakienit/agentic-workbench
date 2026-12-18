// 7A-17 (WB-007 area D): the built index.html has exactly one <link rel="icon"> whose href is a
// hashed file under /assets/, and that file exists in dist/assets/. The page is built by the real
// `vite build` into a temp directory (npm test runs before `npm run build` in check-web.sh, so the
// real dist may not exist, and the check must not depend on a stale one). WB_7A17_DIST names a
// ready dist directory to check instead (used once to show the check going red on a dist copy).
import { spawnSync } from "node:child_process";
import {
  cpSync,
  existsSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const repo = resolve(import.meta.dirname, "..", "..", "..");
const vite = join(repo, "node_modules/vite/bin/vite.js");

/** Problems of one dist directory; empty when the icon link is right. */
function iconProblems(dist: string): string[] {
  const index = join(dist, "index.html");
  if (!existsSync(index)) return [`${index} is missing; run: npm run build`];
  const hrefs: string[] = [];
  for (const tag of readFileSync(index, "utf8").match(/<link\b[^>]*>/gi) ?? []) {
    if (!/\brel\s*=\s*["']?icon["'\s>]/i.test(tag)) continue;
    hrefs.push(/\bhref\s*=\s*"([^"]*)"/i.exec(tag)?.[1] ?? "");
  }
  if (hrefs.length !== 1)
    return [`expected exactly one <link rel="icon">, found ${String(hrefs.length)}`];
  const href = hrefs[0] ?? "";
  if (!/^\/assets\/[^/]+-[\w-]{8}\.\w+$/.test(href)) {
    return [`href ${href} is not /assets/<hashed name>`];
  }
  if (!existsSync(join(dist, href))) return [`${href} does not exist in dist/assets/`];
  return [];
}

let work: string;
let dist: string;
beforeAll(() => {
  work = realpathSync(mkdtempSync(join(tmpdir(), "wb-7a17-")));
  const given = process.env["WB_7A17_DIST"];
  if (given !== undefined && given !== "") {
    dist = resolve(given);
    return;
  }
  dist = join(work, "dist");
  const r = spawnSync(
    process.execPath,
    [vite, "build", "--outDir", dist, "--emptyOutDir", "--logLevel", "error"],
    { cwd: join(repo, "apps/web"), encoding: "utf8", timeout: 120_000 },
  );
  if (r.status !== 0)
    throw new Error(`vite build failed (exit ${String(r.status)}): ${r.stderr || r.stdout}`);
}, 130_000);
afterAll(() => {
  rmSync(work, { recursive: true, force: true });
});

describe("7A-17 the icon link of the built page", () => {
  it("7A-17 index.html has one <link rel=icon> to a hashed file that exists in assets/", () => {
    expect(iconProblems(dist)).toEqual([]);
  });

  // The check can fail: each case is a copy of the built dist with one thing broken.
  const broken: [string, (copy: string, html: string) => void][] = [
    [
      "no icon link",
      (c, h) =>
        writeFileSync(join(c, "index.html"), h.replace(/<link\b[^>]*rel="icon"[^>]*>/i, "")),
    ],
    [
      "two icon links",
      (c, h) =>
        writeFileSync(
          join(c, "index.html"),
          h.replace(/<link\b[^>]*rel="icon"[^>]*>/i, (m) => m + m),
        ),
    ],
    [
      "an unhashed href (as under public/)",
      (c, h) =>
        writeFileSync(
          join(c, "index.html"),
          h.replace(/href="\/assets\/icon-[^"]*"/, 'href="/icon.svg"'),
        ),
    ],
    [
      "a hashed href whose file is missing",
      (c, h) =>
        writeFileSync(
          join(c, "index.html"),
          h.replace(/href="\/assets\/icon-[^"]*"/, 'href="/assets/icon-ZZZZZZZZ.svg"'),
        ),
    ],
  ];
  for (const [name, mutate] of broken) {
    it(`7A-17 control: ${name} is reported`, () => {
      expect(iconProblems(dist), "the good dist is clean first").toEqual([]);
      const copy = mkdtempSync(join(work, "copy-"));
      cpSync(dist, copy, { recursive: true });
      mutate(copy, readFileSync(join(copy, "index.html"), "utf8"));
      expect(iconProblems(copy)).not.toEqual([]);
    });
  }
});
