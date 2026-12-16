// Stops the two servers, dumps the e2e database for the seed scan (5A-64), drops it.
// The launcher lives in global-setup.ts so that a failed setup can clean up after itself.
import { lstatSync, readdirSync, rmSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { shutdown } from "./global-setup";

const RESULTS = fileURLToPath(new URL("../../../target/e2e/results", import.meta.url));

/**
 * Playwright 1.64 writes `error-context.md` for every failed test (a page snapshot with the value
 * typed into a password field, and a source excerpt) and has no option to turn it off. It would
 * hold seeds and fail the CI-10 scan (5A-64), so it is deleted here, before the scan runs. The
 * scanner is not weakened: it still reads everything else under the results directory.
 */
function removeErrorContexts(dir: string): void {
  let names: string[];
  try {
    names = readdirSync(dir);
  } catch {
    return; // no results directory: no test failed
  }
  for (const name of names) {
    const file = path.join(dir, name);
    // lstat: a symlink is never followed.
    if (lstatSync(file).isDirectory()) removeErrorContexts(file);
    else if (name === "error-context.md") rmSync(file, { force: true });
  }
}

export default async function globalTeardown(): Promise<void> {
  try {
    removeErrorContexts(RESULTS);
  } finally {
    // The servers are stopped and the database is dropped whatever the scrub did.
    await shutdown({ dump: true });
  }
}
