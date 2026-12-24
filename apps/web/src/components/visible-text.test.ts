import { describe, expect, it } from "vitest";
import { visibleText } from "./visible-text";

const range = (from: number, to: number) =>
  Array.from({ length: to - from + 1 }, (_, i) => from + i);

// C0, DEL, C1 and the bidirectional controls (the set of docs/p0/08 §3 for paths, plus U+061C).
const HIDDEN = [
  ...range(0x00, 0x1f),
  ...range(0x7f, 0x9f),
  0x061c,
  0x200e,
  0x200f,
  ...range(0x202a, 0x202e),
  ...range(0x2066, 0x2069),
];

describe("visibleText", () => {
  it("escapes every control and bidirectional character", () => {
    for (const code of HIDDEN) {
      const hex = code.toString(16).toUpperCase().padStart(4, "0");
      expect(visibleText(`a${String.fromCharCode(code)}b`)).toBe(`a\\u{${hex}}b`);
    }
  });

  it("escapes each of several in one name", () => {
    expect(visibleText("\u202Egnp.exe\n")).toBe("\\u{202E}gnp.exe\\u{000A}");
  });

  it("escapes invisible characters, above U+FFFF too", () => {
    expect(visibleText("ad\u200Bmin")).toBe("ad\\u{200B}min");
    expect(visibleText("a\u{E0041}b")).toBe("a\\u{E0041}b");
  });

  it.each([
    ["a line separator", 0x2028],
    ["a paragraph separator", 0x2029],
    ["the empty braille pattern", 0x2800],
    ["a no-break space", 0x00a0],
    ["an ogham space mark", 0x1680],
    ["an em space", 0x2003],
    ["a narrow no-break space", 0x202f],
    ["a mathematical space", 0x205f],
    ["an ideographic space", 0x3000],
  ])("escapes %s", (_what, code) => {
    const hex = code.toString(16).toUpperCase().padStart(4, "0");
    expect(visibleText(`a${String.fromCharCode(code)}b`)).toBe(`a\\u{${hex}}b`);
  });

  it("leaves other text as it is, markup included", () => {
    for (const text of ["build-01", "<img src=x onerror=alert(1)>", "Máy của Hà 🚀 مرحبا", ""]) {
      expect(visibleText(text)).toBe(text);
    }
  });
});
