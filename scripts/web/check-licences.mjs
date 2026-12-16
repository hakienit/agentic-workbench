#!/usr/bin/env node
// 5A-07: licence check over package-lock.json (v3). WB-005 tasks 2.2, ADR-0023 point 6.
// Node standard library only. Reads two files, writes nothing. Exit 0 or 1.
//
//   node scripts/web/check-licences.mjs [--lock <file>] [--policy <file>]
//
// Policy file: top-level "allow" (SPDX ids) and "exceptions" are the only keys that grant
// anything. "pending_pm" holds proposals the PM has not answered; it is read for an
// informational line and never applied. The EM moves an entry to "exceptions" after the PM
// reply, with the reply copied into "approval".
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const NO_LICENCE = "no licence";
const POLICY_KEYS = new Set(["allow", "exceptions", "pending_pm", "comment"]);

function die(message) {
  console.error(`check-licences: ${message}`);
  process.exit(1);
}

function readJson(path, what) {
  try {
    return JSON.parse(readFileSync(path, "utf8"));
  } catch (error) {
    return die(`cannot read ${what} ${path}: ${error.message}`);
  }
}

function isText(value) {
  return typeof value === "string" && value.trim() !== "";
}

function loadPolicy(path) {
  const policy = readJson(path, "policy");
  const at = `${path}`;
  if (policy === null || typeof policy !== "object" || Array.isArray(policy)) {
    die(`${at}: top level must be an object`);
  }
  for (const key of Object.keys(policy)) {
    if (!POLICY_KEYS.has(key)) die(`${at}: unknown key "${key}"`);
  }
  if (!Array.isArray(policy.allow) || !policy.allow.every(isText)) {
    die(`${at}: "allow" must be an array of licence ids`);
  }
  if (!Array.isArray(policy.exceptions)) {
    die(`${at}: "exceptions" must be an array`);
  }
  policy.exceptions.forEach((entry, index) => {
    const where = `${at}: exceptions[${index}]`;
    if (entry === null || typeof entry !== "object") die(`${where}: not an object`);
    for (const field of ["package", "licence", "scope", "reason", "approval"]) {
      if (!isText(entry[field])) die(`${where}: "${field}" must be a non-empty string`);
    }
    if (entry.scope !== "dev" && entry.scope !== "dist") {
      die(`${where}: "scope" must be "dev" or "dist"`);
    }
  });
  return {
    allow: new Set(policy.allow),
    exceptions: policy.exceptions,
    pending: policy.pending_pm ?? {},
  };
}

// SPDX expression: ids, OR, AND, parentheses; AND binds tighter than OR. OR passes when one
// side passes, AND when both do. WITH, "+", LicenseRef-*, DocumentRef-* and anything that does
// not parse give null (unknown). Operators are upper case only.
export function evaluateSpdx(expression, allow) {
  const tokens = expression.match(/\(|\)|[^\s()]+/g) ?? [];
  let at = 0;
  const syntax = new Error("syntax");
  const atom = () => {
    const token = tokens[at++];
    if (token === "(") {
      const value = or();
      if (tokens[at++] !== ")") throw syntax;
      return value;
    }
    if (token === undefined || ["OR", "AND", "WITH", ")"].includes(token)) throw syntax;
    if (!/^[A-Za-z0-9.-]+$/.test(token)) throw syntax;
    if (/^(LicenseRef|DocumentRef)-/.test(token)) throw syntax;
    return allow.has(token);
  };
  const and = () => {
    let value = atom();
    while (tokens[at] === "AND") {
      at++;
      const right = atom();
      value = value && right;
    }
    return value;
  };
  const or = () => {
    let value = and();
    while (tokens[at] === "OR") {
      at++;
      const right = and();
      value = value || right;
    }
    return value;
  };
  try {
    const value = or();
    if (at !== tokens.length) throw syntax;
    return value;
  } catch (error) {
    if (error === syntax) return null;
    throw error;
  }
}

// "lightningcss-*" matches names that start with "lightningcss-" and are longer; the bare
// "lightningcss" is its own entry. Anything else is an exact name.
function packageMatches(pattern, name) {
  if (pattern.endsWith("-*")) {
    const prefix = pattern.slice(0, -1);
    return name.startsWith(prefix) && name.length > prefix.length;
  }
  return pattern === name;
}

function main() {
  let values;
  try {
    ({ values } = parseArgs({
      options: { lock: { type: "string" }, policy: { type: "string" } },
      strict: true,
    }));
  } catch (error) {
    return die(`${error.message}\nusage: check-licences.mjs [--lock <file>] [--policy <file>]`);
  }
  const lockPath = values.lock ?? resolve(root, "package-lock.json");
  const policyPath = values.policy ?? resolve(root, "scripts/web/licence-policy.json");
  const lock = readJson(lockPath, "lockfile");
  const policy = loadPolicy(policyPath);

  if (lock.lockfileVersion !== 3 || lock.packages === null || typeof lock.packages !== "object") {
    die(`${lockPath}: lockfileVersion 3 with a "packages" object is required`);
  }

  // Workspace source entries ("apps/web") are not links and have no licence; the link entry
  // under node_modules points at them. They are first-party: skip them.
  const linkTargets = new Set();
  for (const entry of Object.values(lock.packages)) {
    if (entry?.link === true && typeof entry.resolved === "string") linkTargets.add(entry.resolved);
  }

  const failures = [];
  const devOptionalPassed = [];
  const usedExceptions = new Set();
  let checked = 0;
  let byPolicy = 0;
  let byException = 0;

  for (const [key, entry] of Object.entries(lock.packages)) {
    if (key === "" || entry?.link === true) continue;
    const marker = "node_modules/";
    const hasMarker = key.includes(marker);
    if (!hasMarker && linkTargets.has(key)) continue;
    const name = hasMarker ? key.slice(key.lastIndexOf(marker) + marker.length) : key;
    const version = typeof entry?.version === "string" ? entry.version : "?";
    const shown = isText(entry?.license) ? entry.license : NO_LICENCE;
    checked++;

    if (shown !== NO_LICENCE && evaluateSpdx(shown, policy.allow) === true) {
      byPolicy++;
      continue;
    }

    const matching = policy.exceptions.filter(
      (item) => packageMatches(item.package, name) && item.licence === shown,
    );
    if (matching.length === 0) {
      failures.push(`${name}@${version}: ${shown}`);
      continue;
    }
    const isDev = entry.dev === true || entry.devOptional === true;
    const passing = matching.filter((item) => item.scope === "dist" || isDev);
    if (passing.length === 0) {
      failures.push(`${name}@${version}: ${shown}: ${name} is in the production tree`);
      continue;
    }
    for (const item of passing) usedExceptions.add(item);
    byException++;
    if (
      entry.devOptional === true &&
      entry.dev !== true &&
      passing.every((i) => i.scope === "dev")
    ) {
      devOptionalPassed.push(`${name}@${version}`);
    }
  }

  if (devOptionalPassed.length > 0) {
    console.log(
      `info: dev exception passed on devOptional entries (read by the reviewer): ${devOptionalPassed.join(", ")}`,
    );
  }
  for (const item of policy.exceptions) {
    if (!usedExceptions.has(item)) {
      console.log(`info: exception not used by this lockfile: ${item.package} (${item.licence})`);
    }
  }
  const pendingAllow = policy.pending["L-1_allow_extension"]?.add_to_allow ?? [];
  const pendingExceptions = Array.isArray(policy.pending["L-2_exceptions"])
    ? policy.pending["L-2_exceptions"]
    : [];
  if (pendingAllow.length + pendingExceptions.length > 0) {
    const names = pendingExceptions.map((item) => item.package).join(", ");
    console.log(
      `info: pending_pm is NOT applied (no PM answer yet): ${pendingAllow.length} licence id(s) for allow; exceptions for ${names}`,
    );
  }

  if (failures.length > 0) {
    for (const line of failures) console.error(line);
    console.error(
      `check-licences: ${failures.length} package(s) outside the policy (of ${checked})`,
    );
    process.exit(1);
  }
  console.log(
    `check-licences: ${checked} packages, ${byPolicy} allowed by policy, ${byException} by exception`,
  );
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main();
