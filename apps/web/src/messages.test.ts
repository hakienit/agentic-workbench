// F-03 unit tests of the pure helpers. The 5A-04 criterion test is QA's (api/errors.test.ts).
import { describe, expect, it } from "vitest";
import { ApiFailure, failureFromParts } from "./api/client";
import { ERROR_CODES, errorText, toFailure } from "./api/errors";
import { messages } from "./messages";

// The catalogue of docs/specs/WB-005.md DEP-6, written out here on purpose.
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
];

describe("message catalogue", () => {
  it("errors holds exactly the DEP-6 codes plus rateLimited and generic", () => {
    expect([...ERROR_CODES].sort()).toEqual([...DEP6].sort());
    expect(Object.keys(messages.errors).sort()).toEqual([...DEP6, "rateLimited", "generic"].sort());
  });

  it.each(DEP6)("code %s has a non-empty text", (code) => {
    const text = (messages.errors as Record<string, unknown>)[code];
    expect(typeof text).toBe("string");
    expect((text as string).length).toBeGreaterThan(0);
  });

  it("holds every key of the contract (WB-005-tasks 2.4)", () => {
    const keys = (o: object) => Object.keys(o).sort();
    expect(keys(messages)).toEqual(
      [
        "app",
        "login",
        "header",
        "nav",
        "org",
        "ws",
        "project",
        "members",
        "users",
        "nodes",
        "field",
        "state",
        "done",
        "form",
        "errors",
        "role",
      ].sort(),
    );
    expect(keys(messages.login)).toEqual(
      [
        "title",
        "email",
        "password",
        "submit",
        "failed",
        "sessionEnded",
        "signOutFailed",
        "signOutAgain",
      ].sort(),
    );
    expect(keys(messages.members)).toEqual(
      [
        "listTitle",
        "add",
        "empty",
        "emptyAdmin",
        "actions",
        "busy",
        "role",
        "roleOf",
        "user",
        "remove",
        "removeNamed",
        "removeConfirmTitle",
        "removeConfirm",
        "removeSelfConfirm",
        "cancel",
        "confirm",
        "pickerTitle",
        "pickerEmpty",
        "addSubmit",
        "chooseUserFirst",
        "userNotActive",
      ].sort(),
    );
    expect(keys(messages.state)).toEqual(
      ["loading", "retry", "loadMore", "notFound", "notFoundTitle", "notAllowed"].sort(),
    );
    expect(keys(messages.field)).toEqual(
      ["slug", "name", "description", "repoUrl", "email", "displayName", "password", "role"].sort(),
    );
    expect(keys(messages.role)).toEqual(["admin", "maintainer", "operator", "viewer"]);
    expect(keys(messages.done)).toEqual(["created", "memberSet", "memberRemoved"].sort());
  });
});

describe("errorText", () => {
  const failure = (
    code: string | null,
    extra: Partial<ConstructorParameters<typeof ApiFailure>[0]> = {},
  ) => new ApiFailure({ status: 400, code, ...extra });

  it.each(DEP6.filter((c) => c !== "internal.error" && c !== "rate.limited"))(
    "maps %s to its catalogue text",
    (code) => {
      expect(errorText(failure(code))).toBe((messages.errors as Record<string, unknown>)[code]);
    },
  );

  it("shows the Retry-After seconds for rate.limited", () => {
    expect(errorText(failure("rate.limited", { status: 429, retryAfter: 17 }))).toContain("17");
    expect(errorText(failure("rate.limited", { status: 429 }))).toBe(
      messages.errors["rate.limited"],
    );
  });

  it("gives the generic text with the request id for internal.error", () => {
    expect(errorText(failure("internal.error", { status: 500, requestId: "req-123" }))).toContain(
      "req-123",
    );
  });

  it.each(["something.new", "generic", "rateLimited", "constructor", "__proto__", "toString"])(
    "gives the generic text with the request id for the unknown code %s",
    (code) => {
      expect(errorText(failure(code, { requestId: "req-9" }))).toBe(
        messages.errors.generic("req-9"),
      );
    },
  );

  it("gives the generic text for a body that is not the error shape", () => {
    expect(errorText(failure(null, { status: 502, requestId: "req-7" }))).toContain("req-7");
    expect(errorText(failure(null))).toBe(messages.errors.generic(null));
  });

  it("never shows the server message", () => {
    const f = failureFromParts(400, new Headers(), {
      error: { code: "input.invalid", message: "name must not be empty", field: "name" },
    });
    expect(errorText(f)).not.toContain("empty");
  });

  it("turns any thrown value into a failure", () => {
    const f = new ApiFailure({ status: 404, code: "not_found" });
    expect(toFailure(f)).toBe(f);
    expect(toFailure(new TypeError("Failed to fetch")).status).toBe(0);
  });
});

describe("failureFromParts", () => {
  it("reads code, field, request id and Retry-After", () => {
    const headers = new Headers({ "X-Request-Id": "abc", "Retry-After": "12" });
    const f = failureFromParts(429, headers, {
      error: { code: "rate.limited", message: "too many attempts", field: "email" },
    });
    expect(f).toMatchObject({
      status: 429,
      code: "rate.limited",
      field: "email",
      requestId: "abc",
      retryAfter: 12,
    });
  });

  it.each([
    null,
    undefined,
    "text",
    5,
    [],
    {},
    { error: null },
    { error: "x" },
    { error: { code: 5 } },
  ])("gives a null code for the body %j", (body) => {
    const f = failureFromParts(500, new Headers(), body);
    expect(f.code).toBeNull();
    expect(f.field).toBeNull();
    expect(f.requestId).toBeNull();
    expect(f.retryAfter).toBeNull();
  });

  it.each(["soon", "-1", "1.5", "", "12345678901"])("ignores the Retry-After %j", (value) => {
    expect(
      failureFromParts(429, new Headers({ "Retry-After": value }), null).retryAfter,
    ).toBeNull();
  });
});
