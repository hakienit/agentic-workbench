// 5A-02 (WB-005 Q-01, CI-12 JS half): lint and format on scratch files.
// ESLint and Prettier run with the repository configs (--config) on files in a temp directory,
// with that directory as the working directory; nothing is written into the tree.
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const repo = resolve(import.meta.dirname, "..", "..", "..");
const eslintBin = join(repo, "node_modules/eslint/bin/eslint.js");
const prettierBin = join(repo, "node_modules/prettier/bin/prettier.cjs");
const TIMEOUT = 180_000;

let work: string;
beforeAll(() => {
  work = realpathSync(mkdtempSync(join(tmpdir(), "wb-t5a02-")));
});
afterAll(() => {
  rmSync(work, { recursive: true, force: true });
});

function node(args: string[], cwd: string) {
  const r = spawnSync(process.execPath, args, { cwd, encoding: "utf8", timeout: 170_000 });
  return { code: r.status, out: r.stdout, err: r.stderr };
}

type Message = { ruleId: string | null; severity: number; fatal?: boolean; message: string };
type FileResult = { filePath: string; messages: Message[] };

/** ESLint with the repository config and zero allowed warnings, on one scratch file. */
function eslintScratch(file: string, content: string) {
  writeFileSync(join(work, file), content);
  const r = node(
    [
      eslintBin,
      "--config",
      join(repo, "eslint.config.js"),
      "--max-warnings",
      "0",
      "--format",
      "json",
      file,
    ],
    work,
  );
  const results = JSON.parse(r.out) as FileResult[];
  const found = results.find((f) => f.filePath === join(work, file));
  return { code: r.code, results, messages: found?.messages ?? [], err: r.err };
}

function prettierScratch(file: string, content: string) {
  writeFileSync(join(work, file), content);
  return node([prettierBin, "--config", join(repo, ".prettierrc.json"), "--check", file], work);
}

/** The arguments of a root script, read from package.json so this test follows the contract. */
function scriptArgs(name: string, tool: string) {
  const pkg = JSON.parse(readFileSync(join(repo, "package.json"), "utf8")) as {
    scripts: Record<string, string>;
  };
  const line = pkg.scripts[name];
  if (!line?.startsWith(`${tool} `)) throw new Error(`package.json script ${name} is not ${tool}`);
  return line.slice(tool.length + 1).split(" ");
}

describe("5A-02 lint and format", () => {
  const lintCases: [string, string, string, string][] = [
    [
      "an unused variable",
      "unused.ts",
      "const unused = 1;\nexport {};\n",
      "@typescript-eslint/no-unused-vars",
    ],
    [
      "an explicit any",
      "explicit-any.ts",
      "export const value: any = 1;\n",
      "@typescript-eslint/no-explicit-any",
    ],
    [
      "dangerouslySetInnerHTML",
      "inner-html.tsx",
      'export const View = () => <div dangerouslySetInnerHTML={{ __html: "x" }} />;\n',
      "no-restricted-syntax",
    ],
    ["an eval", "uses-eval.ts", 'export const result = eval("1 + 1");\n', "no-eval"],
  ];

  it.each(lintCases)(
    "5A-02 %s fails the lint, naming the file and the rule",
    (_label, file, content, rule) => {
      const r = eslintScratch(file, content);
      expect(r.code).toBe(1);
      const own = r.messages.filter((m) => m.ruleId === rule && m.severity === 2);
      expect(own.length, `${rule} on ${file}: ${JSON.stringify(r.messages)}`).toBeGreaterThan(0);
      // the failure is the rule under test, not a parse error or a config problem
      expect(r.messages.filter((m) => m.fatal === true)).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "5A-02 a react-hooks violation fails the lint, naming the rule",
    () => {
      const content = [
        'import { useEffect, useState } from "react";',
        "export function useScratch(input: number) {",
        "  const [value, setValue] = useState(0);",
        "  useEffect(() => {",
        "    setValue(input);",
        "  }, []);",
        "  return value;",
        "}",
        "",
      ].join("\n");
      const r = eslintScratch("hook-deps.ts", content);
      const own = r.messages.filter((m) => m.ruleId === "react-hooks/exhaustive-deps");
      expect(own.length, JSON.stringify(r.messages)).toBeGreaterThan(0);
      expect(r.code).toBe(1);
    },
    TIMEOUT,
  );

  it("5A-02 the lint script allows zero warnings", () => {
    const args = scriptArgs("lint", "eslint");
    const at = args.indexOf("--max-warnings");
    expect(at).toBeGreaterThanOrEqual(0);
    expect(args[at + 1]).toBe("0");
  });

  it(
    "5A-02 a clean scratch file passes the lint (control for the cases above)",
    () => {
      const r = eslintScratch("clean.ts", "export const value = 1;\n");
      expect(r.messages).toEqual([]);
      expect(r.code).toBe(0);
    },
    TIMEOUT,
  );

  it(
    "5A-02 CRLF line endings fail the format check, naming the file",
    () => {
      const r = prettierScratch("crlf.ts", "export const a = 1;\r\nexport const b = 2;\r\n");
      expect(r.code).toBe(1);
      expect(r.err).toContain("crlf.ts");
    },
    TIMEOUT,
  );

  it(
    "5A-02 the same file with LF line endings passes the format check (control)",
    () => {
      const r = prettierScratch("lf.ts", "export const a = 1;\nexport const b = 2;\n");
      expect(r.err).toBe("");
      expect(r.code).toBe(0);
    },
    TIMEOUT,
  );

  it(
    "5A-02 the unmodified tree passes the lint with zero warnings",
    () => {
      const r = node([eslintBin, ...scriptArgs("lint", "eslint")], repo);
      expect(r.out + r.err).toBe("");
      expect(r.code).toBe(0);
    },
    TIMEOUT,
  );

  it(
    "5A-02 the unmodified tree passes the format check",
    () => {
      const r = node([prettierBin, ...scriptArgs("format:check", "prettier")], repo);
      expect(r.err).toBe("");
      expect(r.code).toBe(0);
    },
    TIMEOUT,
  );
});
