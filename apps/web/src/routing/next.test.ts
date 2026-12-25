import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { safeNext } from "./next";

describe("safeNext (5A-26)", () => {
  beforeEach(() => {
    vi.stubGlobal("location", { origin: "http://127.0.0.1:8080" });
  });
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it.each([
    ["/", "/"],
    ["/organizations/abc", "/organizations/abc"],
    ["/projects/1/members", "/projects/1/members"],
    ["/organizations?x=1&y=2#top", "/organizations?x=1&y=2#top"],
    ["/a b", "/a b"],
  ])("keeps the same-origin path %s", (raw, expected) => {
    expect(safeNext(raw)).toBe(expected);
  });

  it.each([
    ["null", null],
    ["empty", ""],
    ["absolute URL", "https://evil.example/x"],
    ["same-origin absolute URL", "http://127.0.0.1:8080/x"],
    ["protocol-relative", "//evil.example"],
    ["backslash form", "/\\evil.example"],
    ["backslash inside", "/a\\b"],
    ["javascript URL", "javascript:alert(1)"],
    ["data URL", "data:text/html,x"],
    ["relative without slash", "organizations"],
    ["tab before the second slash", "/\t/evil.example"],
    ["newline", "/a\nb"],
    ["NUL", "/a\u0000b"],
    ["DEL", "/a\u007fb"],
    ["C1 control", "/a\u0085b"],
    ["the login page itself", "/login?next=/"],
    // Every spelling the router takes for the login route: the form would stay, with its guard held.
    ["the login page with a slash", "/login/"],
    ["the login page in capitals", "/LOGIN"],
    ["the login page, encoded", "/%6Cogin"],
    ["the login page behind a double slash", "/.//login"],
    ["the login page behind dot segments", "/x/..//login"],
  ])("falls back to / for %s", (_name, raw) => {
    expect(safeNext(raw)).toBe("/");
  });
});
