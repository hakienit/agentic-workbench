// The pure decisions of the node actions: the hash gate of the activate dialog (8E-35, SEC-47), the
// controls of a row (8E-24, 8E-29, 8E-45) and the texts of a refused action (8E-28, 8E-32, 8E-53).
import { describe, expect, it } from "vitest";
import { ApiFailure } from "../api/client";
import type { components } from "../api/schema";
import { messages } from "../messages";
import {
  changedSince,
  nodeActions,
  nodeFailureText,
  repeatedNames,
  shortId,
  type NodeAction,
} from "./node-action-dialog";

type Node = components["schemas"]["NodeDto"];

const node = (over: Partial<Node>) =>
  ({
    id: "n1",
    name: "build-01",
    kind: "shared",
    status: "pending",
    pubkeySha256: "a".repeat(64),
    capacityUsed: 0,
    ...over,
  }) as Node;

describe("changedSince (the hash gate)", () => {
  const shown = node({});

  it.each<[string, Node | undefined]>([
    ["another hash", node({ pubkeySha256: "b".repeat(64) })],
    ["no hash any more", node({ pubkeySha256: null })],
    ["another status", node({ status: "disabled" })],
    ["gone from the list", undefined],
  ])("blocks: %s", (_what, current) => {
    expect(changedSince(shown, current)).toBe(true);
  });

  it("lets a refresh pass that changes neither the hash nor the status", () => {
    expect(changedSince(shown, node({ capacityUsed: 3 }))).toBe(false);
  });
});

describe("nodeActions", () => {
  const STATUSES = ["pending", "online", "unreachable", "disabled"] as const;
  const cases = [true, false].flatMap((admin) =>
    (["shared", "personal"] as const).flatMap((kind) =>
      STATUSES.map((status) => {
        let want: NodeAction[] = ["disable"];
        if (status === "disabled") want = ["enable"];
        else if (admin && kind === "shared" && status === "pending") want = ["activate", "disable"];
        return [
          admin ? "an installation admin" : "another user",
          kind,
          status,
          admin,
          want,
        ] as const;
      }),
    ),
  );

  it.each(cases)("%s, %s node, %s", (_who, kind, status, admin, want) => {
    expect(nodeActions(node({ kind, status }), admin)).toEqual(want);
  });

  it("offers Enable on a node the system disabled too: the server says why not", () => {
    const bySystem = node({ status: "disabled", disabledAutomatically: true });
    expect(nodeActions(bySystem, false)).toEqual(["enable"]);
  });
});

describe("nodeFailureText", () => {
  const failure = (status: number, code: string) => new ApiFailure({ status, code });
  const ACTIONS = ["activate", "disable", "enable"] as const;

  it.each(ACTIONS)("%s: a 409 says the node changed and what did not happen", (action) => {
    expect(nodeFailureText(action, failure(409, "conflict.concurrent_change"))).toBe(
      messages.nodes.action[action].conflict,
    );
  });

  it("a 409 for a node the system disabled says to register it again", () => {
    expect(nodeFailureText("enable", failure(409, "conflict.reenroll_required"))).toBe(
      messages.nodes.reenrollRequired,
    );
  });

  it.each(ACTIONS)("%s: no answer says the action may have been applied", (action) => {
    expect(nodeFailureText(action, new ApiFailure({ status: 0 }))).toBe(messages.form.noAnswer);
  });

  it.each(ACTIONS)("%s: 403 and 404 read as for every other write", (action) => {
    expect(nodeFailureText(action, failure(403, "auth.forbidden"))).toBe(
      messages.errors["auth.forbidden"],
    );
    expect(nodeFailureText(action, failure(404, "not_found"))).toBe(messages.errors.not_found);
  });
});

describe("nodes with one name", () => {
  it("finds the names shown more than once, and no other", () => {
    const names = ["build-01", "build-02", "build-01"].map((name) => node({ name }));
    expect([...repeatedNames(names)]).toEqual(["build-01"]);
  });

  it("compares the names as they are shown", () => {
    const names = ["a\u200Bb", "a\\u{200B}b"].map((name) => node({ name }));
    expect([...repeatedNames(names)]).toEqual(["a\\u{200B}b"]);
  });

  it("shortens an id to its first 8 and last 4 characters", () => {
    expect(shortId("0190bbbb-0000-7000-8000-00000000a1f3")).toBe("0190bbbb…a1f3");
  });
});
