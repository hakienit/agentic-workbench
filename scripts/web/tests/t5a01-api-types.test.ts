// 5A-01 (WB-005 Q-01, CI-04 TypeScript half): the API types check on scratch copies.
// Every case copies openapi.json and schema.d.ts into a temp directory and runs the real
// script there with --openapi and --types; the repository tree is never written.
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const repo = resolve(import.meta.dirname, "..", "..", "..");
const script = join(repo, "scripts/web/check-api-types.mjs");
const OPENAPI = join(repo, "crates/wb-server/openapi.json");
const TYPES = join(repo, "apps/web/src/api/schema.d.ts");
const TIMEOUT = 120_000;

let work: string;
beforeAll(() => {
  work = mkdtempSync(join(tmpdir(), "wb-t5a01-"));
});
afterAll(() => {
  rmSync(work, { recursive: true, force: true });
});

type Doc = {
  paths: Record<string, unknown>;
  components: { schemas: Record<string, { properties: Record<string, unknown> }> };
};

function run(args: string[]) {
  const r = spawnSync(process.execPath, [script, ...args], { encoding: "utf8", timeout: 100_000 });
  return { code: r.status, out: r.stdout, err: r.stderr };
}

/** A scratch case: openapi.json (mutated by `edit`) and the committed, untouched schema.d.ts. */
function scratch(name: string, edit: (doc: Doc) => void) {
  const openapi = join(work, `${name}.openapi.json`);
  const types = join(work, `${name}.schema.d.ts`);
  const doc = JSON.parse(readFileSync(OPENAPI, "utf8")) as Doc;
  edit(doc);
  writeFileSync(openapi, `${JSON.stringify(doc, null, 2)}\n`);
  copyFileSync(TYPES, types);
  return { openapi, types };
}

describe("5A-01 API types check", () => {
  it(
    "5A-01 the unmodified tree exits 0",
    () => {
      const r = run([]);
      expect(r.err).toBe("");
      expect(r.code).toBe(0);
    },
    TIMEOUT,
  );

  it(
    "5A-01 a scratch copy of the unmodified files exits 0 (control for the cases below)",
    () => {
      const { openapi, types } = scratch("control", () => {});
      const r = run(["--openapi", openapi, "--types", types]);
      expect(r.err).toBe("");
      expect(r.code).toBe(0);
    },
    TIMEOUT,
  );

  const cases: [string, (doc: Doc) => void][] = [
    [
      "field added",
      (doc) => {
        const props = doc.components.schemas["CreateProjectRequest"]?.properties;
        if (!props) throw new Error("CreateProjectRequest is missing from openapi.json");
        props["scratchAddedField"] = { type: "string" };
      },
    ],
    [
      "field removed",
      (doc) => {
        const props = doc.components.schemas["CreateProjectRequest"]?.properties;
        if (!props || !("description" in props)) {
          throw new Error("CreateProjectRequest.description is missing from openapi.json");
        }
        delete props["description"];
      },
    ],
    [
      "route added",
      (doc) => {
        doc.paths["/api/v1/scratch-route"] = {
          get: { operationId: "scratchRoute", responses: { "200": { description: "ok" } } },
        };
      },
    ],
  ];

  it.each(cases)(
    "5A-01 %s without regenerating exits 1 and names the types file",
    (name, edit) => {
      const { openapi, types } = scratch(name.replaceAll(" ", "-"), edit);
      const before = readFileSync(types, "utf8");
      const r = run(["--openapi", openapi, "--types", types]);
      expect(r.code).toBe(1);
      expect(r.err).toContain(`${types} is stale`);
      expect(r.err).toContain("npm run gen:api");
      // the default mode only reads
      expect(readFileSync(types, "utf8")).toBe(before);
    },
    TIMEOUT,
  );

  it(
    "5A-01 a missing types file exits 1 and names it",
    () => {
      const { openapi } = scratch("missing", () => {});
      const types = join(work, "does-not-exist.d.ts");
      const r = run(["--openapi", openapi, "--types", types]);
      expect(r.code).toBe(1);
      expect(r.err).toContain(types);
    },
    TIMEOUT,
  );

  it(
    "5A-01 --write on the changed openapi.json makes the check pass again",
    () => {
      const { openapi, types } = scratch("regen", (doc) => {
        doc.paths["/api/v1/scratch-route"] = {
          get: { operationId: "scratchRoute", responses: { "200": { description: "ok" } } },
        };
      });
      expect(run(["--openapi", openapi, "--types", types]).code).toBe(1);
      const written = run(["--openapi", openapi, "--types", types, "--write"]);
      expect(written.code).toBe(0);
      expect(readFileSync(types, "utf8")).toContain("/api/v1/scratch-route");
      const after = run(["--openapi", openapi, "--types", types]);
      expect(after.err).toBe("");
      expect(after.code).toBe(0);
    },
    TIMEOUT,
  );
});
