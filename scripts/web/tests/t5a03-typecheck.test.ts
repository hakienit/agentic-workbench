// 5A-03 (WB-005 Q-01, CI-12 JS half): the typecheck refuses an implicit any in both packages.
// The scratch files live in a temp directory; each temp tsconfig extends a real one, so the
// strict setting under test is the one the real file passes on to its children.
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const repo = resolve(import.meta.dirname, "..", "..", "..");
const tsc = join(repo, "node_modules/typescript/bin/tsc");
const TIMEOUT = 180_000;

let work: string;
beforeAll(() => {
  work = realpathSync(mkdtempSync(join(tmpdir(), "wb-t5a03-")));
});
afterAll(() => {
  rmSync(work, { recursive: true, force: true });
});

function runTsc(args: string[], cwd: string) {
  const r = spawnSync(process.execPath, [tsc, ...args], {
    cwd,
    encoding: "utf8",
    timeout: 170_000,
  });
  return { code: r.status, out: r.stdout + r.stderr, stdout: r.stdout };
}

/**
 * A scratch program of one file whose tsconfig extends `pkg`'s tsconfig. Only `types` is
 * overridden: the real value names packages that resolve from the real directory, not from a
 * temp directory (TS2688). Everything else, strict included, comes from the extended file.
 */
function build(pkg: string, name: string, source: string) {
  const dir = mkdtempSync(join(work, `${pkg.replace("/", "-")}-${name}-`));
  writeFileSync(join(dir, "scratch.ts"), source);
  const config = {
    extends: join(repo, pkg, "tsconfig.json"),
    compilerOptions: { types: [] },
    include: ["scratch.ts"],
  };
  writeFileSync(join(dir, "tsconfig.json"), JSON.stringify(config));
  return dir;
}

const IMPLICIT_ANY = "export function pick(x) {\n  return x;\n}\n";
const TYPED = "export function pick(x: number) {\n  return x;\n}\n";

describe("5A-03 typecheck", () => {
  describe.each(["apps/web", "packages/ui"])("%s", (pkg) => {
    it(
      `5A-03 ${pkg}: an implicit any fails the typecheck, naming the file and TS7006`,
      () => {
        const dir = build(pkg, "implicit-any", IMPLICIT_ANY);
        const r = runTsc(["-p", "tsconfig.json"], dir);
        expect(r.code).not.toBe(0);
        expect(r.out).toContain("scratch.ts(1,");
        expect(r.out).toContain("TS7006");
        expect(r.out).toContain("implicitly has an 'any' type");
      },
      TIMEOUT,
    );

    it(
      `5A-03 ${pkg}: the same file with a type passes (control)`,
      () => {
        const dir = build(pkg, "typed", TYPED);
        const r = runTsc(["-p", "tsconfig.json"], dir);
        expect(r.out).toBe("");
        expect(r.code).toBe(0);
      },
      TIMEOUT,
    );

    it(
      `5A-03 ${pkg}: tsc --showConfig of the real tsconfig has strict true`,
      () => {
        const r = runTsc(["--showConfig", "-p", pkg], repo);
        expect(r.code).toBe(0);
        const shown = JSON.parse(r.stdout) as { compilerOptions: Record<string, unknown> };
        expect(shown.compilerOptions["strict"]).toBe(true);
        expect(shown.compilerOptions["noImplicitAny"]).toBe(true);
      },
      TIMEOUT,
    );
  });

  it(
    "5A-03 the unmodified tree passes the typecheck of both packages",
    () => {
      const pkg = JSON.parse(readFileSync(join(repo, "package.json"), "utf8")) as {
        scripts: Record<string, string>;
      };
      const steps = (pkg.scripts["typecheck"] ?? "").split(" && ");
      expect(steps.length).toBe(2);
      for (const step of steps) {
        expect(step.startsWith("tsc ")).toBe(true);
        const r = runTsc(step.slice(4).split(" "), repo);
        expect(r.out, step).toBe("");
        expect(r.code, step).toBe(0);
      }
    },
    TIMEOUT,
  );
});
