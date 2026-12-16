import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { Button, blockWhilePending } from "./button";

const html = (el: Parameters<typeof renderToStaticMarkup>[0]) => renderToStaticMarkup(el);

describe("Button pending", () => {
  it("does not forward isPending to React Aria (no pending announcer, no aria-labelledby)", () => {
    const out = html(h(Button, { isPending: true }, "Save"));
    expect(out).not.toContain(" data-pending=");
    expect(out).not.toContain(" aria-labelledby=");
    expect(out).toContain(' aria-disabled="true"');
    expect(out).toMatch(/<svg[^>]*aria-hidden="true"/);
  });

  it("keeps focus: never the disabled attribute while pending", () => {
    const out = html(h(Button, { isPending: true }, "Save"));
    expect(out).not.toMatch(/<button[^>]*\sdisabled/);
    expect(out).not.toContain(" data-disabled=");
  });

  it("idle button has no aria-disabled and no spinner", () => {
    const out = html(h(Button, null, "Save"));
    expect(out).not.toContain(" aria-disabled=");
    expect(out).not.toContain("<svg");
  });

  it("a pending submit button becomes type button (no implicit resubmit)", () => {
    expect(html(h(Button, { isPending: true, type: "submit" }, "Go"))).toMatch(/type="button"/);
    expect(html(h(Button, { type: "submit" }, "Go"))).toMatch(/type="submit"/);
  });

  it("isDisabled still sets the disabled attribute", () => {
    expect(html(h(Button, { isDisabled: true }, "Save"))).toMatch(/<button[^>]*\sdisabled/);
  });
});

describe("blockWhilePending", () => {
  it("passes the handler through when idle", () => {
    const fn = vi.fn();
    expect(blockWhilePending(false, fn)).toBe(fn);
    expect(blockWhilePending(undefined, fn)).toBe(fn);
  });

  it("swaps in a no-op while pending", () => {
    const fn = vi.fn();
    blockWhilePending(true, fn)?.();
    expect(fn).not.toHaveBeenCalled();
  });

  it("keeps an absent handler absent", () => {
    expect(blockWhilePending(true, undefined)).toBeUndefined();
  });
});
