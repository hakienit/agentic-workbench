// 5A-04 (WB-005 Q-01): the error-to-text function. One case per DEP-6 code, one per unknown
// code. Every case goes from a parsed error body and headers (as the client sees them) to text.
import { describe, expect, it } from "vitest";
import { failureFromParts } from "./client";
import { errorText } from "./errors";
import { messages } from "../messages";

// DEP-6 of docs/specs/WB-005.md, written out here on purpose: a code added to or dropped from
// the catalogue without the spec changes must fail this file, not follow it silently.
const DEP6 = [
  "input.invalid",
  "auth.unauthenticated",
  "auth.forbidden",
  "request.origin_mismatch",
  "not_found",
  "conflict.duplicate",
  "conflict.last_admin",
  "conflict.concurrent_change",
  "conflict.user_disabled",
  "request.too_large",
  "request.unsupported_media_type",
  "request.misdirected",
  "rate.limited",
  "internal.error",
  "service.not_ready",
] as const;

const REQUEST_ID = "req-5a04-7f3c9e21";
const SERVER_MESSAGE = "server wording that must never reach the screen 91d0b";

function failure(code: string, extra: { requestId?: string; retryAfter?: string } = {}) {
  const headers = new Headers();
  if (extra.requestId !== undefined) headers.set("X-Request-Id", extra.requestId);
  if (extra.retryAfter !== undefined) headers.set("Retry-After", extra.retryAfter);
  return failureFromParts(400, headers, { error: { code, message: SERVER_MESSAGE } });
}

describe("5A-04 error to text", () => {
  it("5A-04 the catalogue holds a text for every DEP-6 code and nothing else", () => {
    const keys = Object.keys(messages.errors).sort();
    expect(keys).toEqual([...DEP6, "rateLimited", "generic"].sort());
  });

  // internal.error is the one DEP-6 code that is shown as the generic text; rate.limited without a
  // Retry-After keeps its own text (the seconds form is the next test).
  const own = DEP6.filter((code) => code !== "internal.error");
  it.each(own)("5A-04 code %s returns its catalogue text", (code) => {
    const text = errorText(failure(code, { requestId: REQUEST_ID }));
    expect(text).toBe(messages.errors[code]);
    expect(text.length).toBeGreaterThan(0);
    // a known code is not the generic text and carries no request id
    expect(text).not.toContain(REQUEST_ID);
    expect(text).not.toBe(messages.errors.generic(REQUEST_ID));
  });

  it("5A-04 code internal.error returns the generic text with the request id", () => {
    const text = errorText(failure("internal.error", { requestId: REQUEST_ID }));
    expect(text).toBe(messages.errors.generic(REQUEST_ID));
    expect(text).toContain(REQUEST_ID);
  });

  it("5A-04 an unknown code returns the generic text with the request id", () => {
    const text = errorText(failure("brand.new_code", { requestId: REQUEST_ID }));
    expect(text).toBe(messages.errors.generic(REQUEST_ID));
    expect(text).toContain(REQUEST_ID);
  });

  it("5A-04 an unknown code without a request id returns a generic text with no placeholder", () => {
    const text = errorText(failure("brand.new_code"));
    expect(text).toBe(messages.errors.generic(null));
    expect(text).not.toMatch(/null|undefined/);
  });

  // Object keys that exist on every object, and the catalogue's own function keys, are not codes.
  it.each(["constructor", "toString", "__proto__", "hasOwnProperty", "generic", "rateLimited"])(
    "5A-04 the key %s is not a code and returns the generic text",
    (code) => {
      const text = errorText(failure(code, { requestId: REQUEST_ID }));
      expect(text).toBe(messages.errors.generic(REQUEST_ID));
    },
  );

  it("5A-04 a body that is not the error shape returns the generic text with the request id", () => {
    const headers = new Headers({ "X-Request-Id": REQUEST_ID });
    for (const body of [null, "<html>502</html>", 42, [], {}, { error: "text" }, { error: null }]) {
      const text = errorText(failureFromParts(502, headers, body));
      expect(text).toBe(messages.errors.generic(REQUEST_ID));
    }
  });

  it("5A-04 rate.limited with Retry-After returns the text with the seconds", () => {
    const text = errorText(failure("rate.limited", { retryAfter: "7" }));
    expect(text).toBe(messages.errors.rateLimited(7));
    expect(text).toContain("7");
    expect(text).not.toBe(messages.errors["rate.limited"]);
  });

  it("5A-04 rate.limited with a Retry-After that is not a number returns the plain text", () => {
    const text = errorText(failure("rate.limited", { retryAfter: "soon" }));
    expect(text).toBe(messages.errors["rate.limited"]);
  });

  it("5A-04 the server message is never shown", () => {
    const codes = [...DEP6, "brand.new_code"];
    for (const code of codes) {
      const text = errorText(failure(code, { requestId: REQUEST_ID, retryAfter: "3" }));
      expect(text).not.toContain(SERVER_MESSAGE);
    }
  });
});
