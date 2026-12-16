// 5A-08 (WB-005 Q-01, CI-15): the mermaid check on a scratch copy of docs/.
// The copy gets one broken block appended to a file; the real script runs with --root on the
// copy, so the tree is never written. The real docs/ is checked as it is.
import { spawnSync } from "node:child_process";
import {
  cpSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const repo = resolve(import.meta.dirname, "..", "..", "..");
const script = join(repo, "scripts/web/check-mermaid.mjs");
const DOCS = join(repo, "docs");
const TIMEOUT = 120_000;
// Any file of docs/ will do: the block goes at its end.
const TARGET = "p0/00-overview.md";

let work: string;
beforeAll(() => {
  work = realpathSync(mkdtempSync(join(tmpdir(), "wb-t5a08-")));
});
afterAll(() => {
  rmSync(work, { recursive: true, force: true });
});

function run(root?: string) {
  const args = root === undefined ? [script] : [script, "--root", root];
  const r = spawnSync(process.execPath, args, { cwd: repo, encoding: "utf8", timeout: 100_000 });
  return { code: r.status, out: r.stdout, err: r.stderr };
}

/** Independent count: fence lines that are exactly three backticks and "mermaid". */
function countBlocks(dir: string) {
  let blocks = 0;
  const files = new Set<string>();
  for (const name of readdirSync(dir, { recursive: true, encoding: "utf8" })) {
    if (!name.endsWith(".md")) continue;
    const n = readFileSync(join(dir, name), "utf8")
      .split("\n")
      .filter((line) => line === "```mermaid").length;
    if (n > 0) files.add(name);
    blocks += n;
  }
  return { blocks, files: files.size };
}

/** A copy of docs/ with `block` appended to TARGET; returns the root and the fence line. */
function scratchDocs(name: string, block: string) {
  const root = join(work, name, "docs");
  cpSync(DOCS, root, { recursive: true });
  const file = join(root, TARGET);
  const original = readFileSync(file, "utf8").replace(/\n*$/, "\n");
  writeFileSync(file, `${original}\n${block}`);
  const fenceLine = original.split("\n").length - 1 + 2;
  return { root, fenceLine };
}

describe("5A-08 mermaid check", () => {
  it(
    "5A-08 the unmodified docs exit 0 and the count is the number of mermaid fences",
    () => {
      const expected = countBlocks(DOCS);
      const r = run();
      console.log(
        `5A-08 real docs: ${r.out.trim()} (independent count ${String(expected.blocks)})`,
      );
      expect(r.err).toBe("");
      expect(r.code).toBe(0);
      expect(expected.blocks).toBeGreaterThan(0);
      expect(r.out.trim()).toBe(
        `${String(expected.blocks)} blocks in ${String(expected.files)} files`,
      );
    },
    TIMEOUT,
  );

  it(
    "5A-08 a copy of docs/ with only a valid block added exits 0 (control)",
    () => {
      const { root } = scratchDocs("valid", "```mermaid\nflowchart TD\n  A --> B\n```\n");
      const before = countBlocks(DOCS).blocks;
      const r = run(root);
      expect(r.err).toBe("");
      expect(r.code).toBe(0);
      expect(r.out.trim()).toContain(`${String(before + 1)} blocks in`);
    },
    TIMEOUT,
  );

  it(
    "5A-08 a syntax error in a block exits 1 and names the file and the line of the fence",
    () => {
      const { root, fenceLine } = scratchDocs(
        "broken",
        "```mermaid\nflowchart TD\n  A[unclosed --> B\n  C -->> --> D\n```\n",
      );
      const total = countBlocks(DOCS).blocks + 1;
      const r = run(root);
      expect(r.code).toBe(1);
      expect(r.err).toContain(`${join(root, TARGET)}:${String(fenceLine)}: `);
      // only the broken block is blamed
      expect(r.err).toContain(`1 of ${String(total)} blocks failed`);
      expect(r.err.match(/\.md:\d+: /g)).toHaveLength(1);
    },
    TIMEOUT,
  );

  it(
    "5A-08 a block that is never closed exits 1 and names the file and the line",
    () => {
      const { root, fenceLine } = scratchDocs("unclosed", "```mermaid\nflowchart TD\n  A --> B\n");
      const r = run(root);
      expect(r.code).toBe(1);
      expect(r.err).toContain(
        `${join(root, TARGET)}:${String(fenceLine)}: mermaid block is not closed`,
      );
    },
    TIMEOUT,
  );

  it(
    "5A-08 a root that does not exist exits 1",
    () => {
      const r = run(join(work, "no-such-docs"));
      expect(r.code).toBe(1);
      expect(r.err).toContain("no-such-docs");
    },
    TIMEOUT,
  );
});
