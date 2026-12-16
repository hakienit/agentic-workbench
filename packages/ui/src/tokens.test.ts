import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

// Contrast of the colour tokens (WCAG 2.2 AA: 1.4.3 text 4.5:1, 1.4.11 UI parts 3:1).
// Reads the tokens from styles.css so a changed value fails here, not in the axe run.
const css = readFileSync(new URL("./styles.css", import.meta.url), "utf8");
const lightBlock = /:root\s*{([^}]*)}/.exec(css)?.[1] ?? "";
const darkBlock = /prefers-color-scheme:\s*dark\)\s*{\s*:root\s*{([^}]*)}/.exec(css)?.[1] ?? "";

type Palette = Record<string, string>;
const parse = (block: string): Palette =>
  Object.fromEntries(
    [...block.matchAll(/--([a-z-]+):\s*(#[0-9a-f]{6})\s*;/g)].map((m) => [m[1]!, m[2]!]),
  );
const light = parse(lightBlock);
const dark = { ...light, ...parse(darkBlock) };

function luminance(hex: string): number {
  const [r, g, b] = [1, 3, 5].map((i) => {
    const c = parseInt(hex.slice(i, i + 2), 16) / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  }) as [number, number, number];
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
function contrast(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x) as [number, number];
  return (hi + 0.05) / (lo + 0.05);
}

// [foreground, background, minimum ratio]
const surfaces = ["canvas", "surface", "surface-muted"];
const pairs: [string, string, number][] = [
  ...surfaces.flatMap((s): [string, string, number][] => [
    ["fg", s, 4.5],
    ["fg-muted", s, 4.5],
    ["fg-subtle", s, 4.5],
    ["heading", s, 4.5],
    ["accent", s, 4.5],
    ["accent-hover", s, 4.5],
    ["success", s, 4.5],
    ["danger-fg", "danger-subtle", 4.5],
    ["border-strong", s, 3],
    ["focus", s, 3],
  ]),
  ["on-accent", "accent", 4.5],
  ["on-accent", "accent-hover", 4.5],
  ["on-accent", "danger", 4.5],
  ["on-accent", "danger-hover", 4.5],
  ["fg", "accent-subtle", 4.5],
  ["accent", "accent-subtle", 4.5],
  ["success", "success-bg", 4.5],
  ["warning", "warning-bg", 4.5],
  ["danger-fg", "danger-subtle", 4.5],
  ["danger", "danger-subtle", 3],
  ["fg", "info-subtle", 4.5],
  ["ai", "ai-subtle", 4.5],
  ["fg-muted", "surface-muted", 4.5],
  ["success", "surface", 4.5],
  ["danger", "surface", 4.5],
];

describe("design tokens", () => {
  it("parses both palettes", () => {
    expect(Object.keys(light).length).toBeGreaterThan(20);
    expect(parseInt(dark["canvas"]!.slice(1), 16)).not.toBe(
      parseInt(light["canvas"]!.slice(1), 16),
    );
  });

  it("every colour of the ui-screen token list is defined", () => {
    const names =
      "canvas surface surface-muted border border-strong fg fg-muted fg-subtle heading accent accent-subtle on-accent focus success success-bg warning warning-bg danger danger-fg danger-subtle info-subtle ai ai-subtle".split(
        " ",
      );
    for (const n of names) expect(light[n], `light ${n}`).toBeDefined();
    for (const n of names) expect(parse(darkBlock)[n], `dark ${n}`).toBeDefined();
  });

  for (const [name, palette] of [
    ["light", light],
    ["dark", dark],
  ] as const) {
    it.each(pairs)(`${name}: %s on %s is at least %s:1`, (fg, bg, min) => {
      const ratio = contrast(palette[fg]!, palette[bg]!);
      expect(
        ratio,
        `${fg} on ${bg} (${palette[fg]} on ${palette[bg]}) = ${ratio.toFixed(2)}`,
      ).toBeGreaterThanOrEqual(min);
    });
  }
});
