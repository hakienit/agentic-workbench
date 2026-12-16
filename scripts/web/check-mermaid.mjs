#!/usr/bin/env node
// 5A-08 (CI-15): every mermaid block under docs/ parses. WB-005 tasks 2.2, ADR-0023 point 6.
//
//   node scripts/web/check-mermaid.mjs [--root <dir>]
//
// Finds fenced blocks opened by a line that is exactly three backticks and "mermaid" in
// **/*.md under --root (default docs), loads the mermaid browser bundle from node_modules into
// a blank page of Playwright's headless Chromium (no CSP there) and awaits mermaid.parse per
// block. parse throws on a syntax error; suppressErrors is never set. No network.
import { lstatSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const BUNDLE = resolve(repo, "node_modules/mermaid/dist/mermaid.min.js");

function die(message) {
  console.error(`check-mermaid: ${message}`);
  process.exit(1);
}

function markdownFiles(dir) {
  let names;
  try {
    names = readdirSync(dir, { recursive: true });
  } catch (error) {
    return die(`cannot read ${dir}: ${error.message}`);
  }
  return names
    .filter((name) => name.endsWith(".md") && !name.split("/").includes("node_modules"))
    .filter((name) => lstatSync(join(dir, name)).isFile())
    .sort();
}

function mermaidBlocks(text) {
  const blocks = [];
  let open = null;
  text.split("\n").forEach((line, index) => {
    if (open === null) {
      if (line === "```mermaid") open = { line: index + 1, body: [] };
    } else if (/^```\s*$/.test(line)) {
      blocks.push({ line: open.line, text: open.body.join("\n") });
      open = null;
    } else {
      open.body.push(line);
    }
  });
  if (open !== null) blocks.push({ line: open.line, text: null });
  return blocks;
}

let values;
try {
  ({ values } = parseArgs({
    options: { root: { type: "string" } },
    strict: true,
  }));
} catch (error) {
  die(`${error.message}\nusage: check-mermaid.mjs [--root <dir>]`);
}
const shownRoot = values.root ?? "docs";
const rootDir = values.root ?? resolve(repo, "docs");

const blocks = [];
const files = new Set();
for (const name of markdownFiles(rootDir)) {
  const shown = join(shownRoot, name);
  for (const block of mermaidBlocks(readFileSync(join(rootDir, name), "utf8"))) {
    blocks.push({ file: shown, ...block });
    files.add(shown);
  }
}

const errors = [];
const unterminated = blocks.filter((block) => block.text === null);
for (const block of unterminated) {
  errors.push(`${block.file}:${block.line}: mermaid block is not closed`);
}
const parseable = blocks.filter((block) => block.text !== null);

if (parseable.length > 0) {
  let chromium;
  try {
    ({ chromium } = await import("@playwright/test"));
  } catch {
    die("@playwright/test is not installed; run: npm ci --ignore-scripts");
  }
  let browser;
  try {
    browser = await chromium.launch();
  } catch (error) {
    die(
      `cannot start Chromium (${error.message.split("\n")[0]}); run: npx playwright install chromium`,
    );
  }
  try {
    const page = await browser.newPage();
    await page.goto("about:blank");
    await page.addScriptTag({ path: BUNDLE });
    const results = await page.evaluate(
      async (texts) => {
        if (typeof globalThis.mermaid?.parse !== "function") return null;
        globalThis.mermaid.initialize({ startOnLoad: false });
        const out = [];
        for (const text of texts) {
          try {
            await globalThis.mermaid.parse(text);
            out.push(null);
          } catch (error) {
            out.push(String(error?.message ?? error));
          }
        }
        return out;
      },
      parseable.map((block) => block.text),
    );
    if (results === null) die(`${BUNDLE} did not define globalThis.mermaid`);
    results.forEach((message, index) => {
      if (message === null) return;
      const { file, line } = parseable[index];
      const [first, ...rest] = message.split("\n");
      errors.push([`${file}:${line}: ${first}`, ...rest.map((l) => `  ${l}`)].join("\n"));
    });
  } finally {
    await browser.close();
  }
}

if (errors.length > 0) {
  for (const message of errors) console.error(message);
  die(`${errors.length} of ${blocks.length} blocks failed`);
}
console.log(`${blocks.length} blocks in ${files.size} files`);
