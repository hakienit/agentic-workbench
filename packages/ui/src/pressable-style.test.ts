import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

// Tripwire for the CSP guard of WB-005 2.1: react-aria injects an inline <style> unless an
// element with this id exists. A react-aria upgrade that renames the id fails here, before
// the browser proof (5A-61) does. Not a criterion title on purpose: this is not the browser test.
const ID = "react-aria-pressable-style";
const root = fileURLToPath(new URL("../../../", import.meta.url));
const read = (rel: string) => readFileSync(join(root, rel), "utf8");

describe("pressable style guard", () => {
  it("react-aria still looks for the guard id in its JavaScript", () => {
    const dist = join(root, "node_modules/react-aria/dist");
    const files = (readdirSync(dist, { recursive: true }) as string[]).filter((f) =>
      /\.(mjs|js)$/.test(f),
    );
    expect(files.length).toBeGreaterThan(0);
    const hit = files.filter((f) => readFileSync(join(dist, f), "utf8").includes(ID));
    expect(hit, `${ID} not found in node_modules/react-aria/dist: update the guard`).not.toEqual(
      [],
    );
  });

  it("apps/web/index.html carries the guard template", () => {
    expect(read("apps/web/index.html")).toContain(`id="${ID}"`);
  });

  it("styles.css carries the pressable rule", () => {
    expect(read("packages/ui/src/styles.css")).toContain("[data-react-aria-pressable]");
  });
});
