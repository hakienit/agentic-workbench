import { describe, expect, it } from "vitest";
import { ApiFailure } from "../api/client";
import { firstFailure } from "./list-region";

const failure = (requestId: string) => new ApiFailure({ status: 500, requestId });

describe("firstFailure", () => {
  it("keeps the first failure while the failures go on, and ends with a success", () => {
    const first = firstFailure(null, failure("req-1"));
    expect(first?.requestId).toBe("req-1");
    expect(firstFailure(first, failure("req-2"))).toBe(first);
    expect(firstFailure(first, null)).toBeNull();
    expect(firstFailure(null, failure("req-3"))?.requestId).toBe("req-3");
  });

  it.each([
    ["status", new ApiFailure({ status: 403, code: "internal.error" })],
    ["code", new ApiFailure({ status: 500, code: "service.not_ready" })],
  ])("gives way to a failure with another %s", (_what, other) => {
    const held = new ApiFailure({ status: 500, code: "internal.error" });
    expect(firstFailure(held, other)).toBe(other);
  });
});
