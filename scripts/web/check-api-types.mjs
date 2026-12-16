#!/usr/bin/env node
// 5A-01 (CI-04, TypeScript half): the committed API types equal what openapi-typescript
// generates from the committed openapi.json. WB-005 tasks 2.2, ADR-0023 point 4.
//
//   node scripts/web/check-api-types.mjs [--openapi <file>] [--types <file>] [--write]
//
// One generator path for both modes: the file that --write produces is exactly the file the
// default mode expects. Default mode reads only and exits 1 when the types file differs.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const DEFAULT_OPENAPI = "crates/wb-server/openapi.json";
const DEFAULT_TYPES = "apps/web/src/api/schema.d.ts";
// Fixed options: library defaults of the pinned openapi-typescript. Change here only, so the
// check and --write never differ.
const GENERATOR_OPTIONS = {};

function die(message) {
  console.error(`check-api-types: ${message}`);
  process.exit(1);
}

async function generate(openapiPath) {
  let text;
  try {
    text = readFileSync(openapiPath, "utf8");
  } catch (error) {
    return die(`cannot read ${openapiPath}: ${error.message}`);
  }
  let generator;
  try {
    generator = await import("openapi-typescript");
  } catch {
    return die("openapi-typescript is not installed; run: npm ci --ignore-scripts");
  }
  const { default: openapiTS, astToString } = generator;
  try {
    return astToString(await openapiTS(JSON.parse(text), GENERATOR_OPTIONS));
  } catch (error) {
    return die(`cannot generate types from ${openapiPath}: ${error.message}`);
  }
}

let values;
try {
  ({ values } = parseArgs({
    options: {
      openapi: { type: "string" },
      types: { type: "string" },
      write: { type: "boolean", default: false },
    },
    strict: true,
  }));
} catch (error) {
  die(`${error.message}\nusage: check-api-types.mjs [--openapi <file>] [--types <file>] [--write]`);
}

const openapiShown = values.openapi ?? DEFAULT_OPENAPI;
const typesShown = values.types ?? DEFAULT_TYPES;
const openapiPath = values.openapi ?? resolve(root, DEFAULT_OPENAPI);
const typesPath = values.types ?? resolve(root, DEFAULT_TYPES);

const generated = await generate(openapiPath);

if (values.write) {
  writeFileSync(typesPath, generated);
  console.log(`check-api-types: wrote ${typesShown} from ${openapiShown}`);
} else {
  const committed = existsSync(typesPath) ? readFileSync(typesPath, "utf8") : null;
  if (committed !== generated) {
    die(`${typesShown} is ${committed === null ? "missing" : "stale"}; run: npm run gen:api`);
  }
  console.log(`check-api-types: ${typesShown} matches ${openapiShown}`);
}
