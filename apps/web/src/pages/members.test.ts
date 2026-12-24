// F-05 unit tests of the pure helpers of the Members tab. The criteria tests are QA's (e2e).
import { describe, expect, it } from "vitest";
import { ApiFailure } from "../api/client";
import { actionFailureText, errorText } from "../api/errors";
import { messages } from "../messages";
import { memberLabel, removeConfirmText, replaceMember, withoutMember } from "./members";

const member = (userId: string, role: "admin" | "viewer" = "viewer") => ({
  userId,
  email: `${userId}@example.test`,
  displayName: `User ${userId}`,
  role,
  organizationId: "00000000-0000-0000-0000-000000000001",
  createdAt: "2026-12-16T00:00:00Z",
});

const data = (...pages: string[][]) => ({
  pages: pages.map((ids, i) => ({
    items: ids.map((id) => member(id)),
    nextCursor: i < pages.length - 1 ? `c${i}` : undefined,
  })),
  pageParams: pages.map((_, i) => (i === 0 ? undefined : `c${i - 1}`)),
});

describe("actionFailureText", () => {
  const f = (status: number, code: string | null, field: string | null = null) =>
    new ApiFailure({ status, code, field, requestId: "req-1" });

  it("reads any 403 as not allowed", () => {
    for (const code of ["auth.forbidden", "something.else", null]) {
      expect(actionFailureText(f(403, code))).toBe(messages.errors["auth.forbidden"]);
    }
  });

  it("keeps the text of the Origin refusal, which says what to do", () => {
    expect(actionFailureText(f(403, "request.origin_mismatch"))).toBe(
      messages.errors["request.origin_mismatch"],
    );
  });

  it("maps the last-admin and concurrent-change conflicts to their catalogue texts", () => {
    expect(actionFailureText(f(409, "conflict.last_admin"))).toBe(
      messages.errors["conflict.last_admin"],
    );
    expect(actionFailureText(f(409, "conflict.concurrent_change"))).toBe(
      messages.errors["conflict.concurrent_change"],
    );
  });

  it("reads a 404 on userId of a role write as a user who is not active, only then", () => {
    expect(actionFailureText(f(404, "not_found", "userId"), true)).toBe(
      messages.members.userNotActive,
    );
    expect(actionFailureText(f(404, "not_found", "userId"))).toBe(messages.errors.not_found);
    expect(actionFailureText(f(404, "not_found"), true)).toBe(messages.errors.not_found);
  });

  it("gives the generic text with the request id for a 500", () => {
    expect(actionFailureText(f(500, "internal.error"))).toContain("req-1");
  });
});

describe("removeConfirmText", () => {
  it("names the user, with a different wording for the signed-in user", () => {
    const m = member("a");
    expect(removeConfirmText(m, "b")).toBe(messages.members.removeConfirm(memberLabel(m)));
    expect(removeConfirmText(m, "a")).toBe(messages.members.removeSelfConfirm(memberLabel(m)));
    expect(removeConfirmText(m, "b")).toContain(m.email);
  });
});

describe("cache updates", () => {
  it("replaces only the matching row, in any page", () => {
    const next = replaceMember(data(["a", "b"], ["c"]), member("c", "admin"));
    expect(next?.pages.map((p) => p.items.map((m) => `${m.userId}:${m.role}`))).toEqual([
      ["a:viewer", "b:viewer"],
      ["c:admin"],
    ]);
    expect(next?.pages[0]?.nextCursor).toBe("c0");
  });

  it("removes only the matching row and keeps the cursors", () => {
    const next = withoutMember(data(["a", "b"], ["c"]), "a");
    expect(next?.pages.map((p) => p.items.map((m) => m.userId))).toEqual([["b"], ["c"]]);
    expect(next?.pages[0]?.nextCursor).toBe("c0");
  });

  it("leaves an empty cache empty", () => {
    expect(replaceMember(undefined, member("a"))).toBeUndefined();
    expect(withoutMember(undefined, "a")).toBeUndefined();
  });
});

describe("a write without an answer", () => {
  const lost = new ApiFailure({ status: 0 });

  it("says the action may have been applied, for a member too", () => {
    expect(actionFailureText(lost)).toBe(messages.form.noAnswer);
    expect(actionFailureText(lost, true)).toBe(messages.form.noAnswer);
  });

  it("leaves the text of a failed read as it was", () => {
    expect(errorText(lost)).toBe(messages.errors.generic(null));
  });
});
