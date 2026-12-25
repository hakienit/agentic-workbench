// Criterion 5A-23 (its browser proof is login.spec.ts) after the first answer: a form that is about to go away is still mounted and enabled for a
// moment (the router navigates in a transition; a dialog closes at the next render), and a second
// activation there must not send a second request. No DOM here: each form is rendered once on the
// server, which keeps its real handlers and its real guard, and the handler is called twice with the
// first request settled in between. Nothing re-renders or unmounts it, which is that moment.
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createElement, isValidElement, type ReactElement, type ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { api, ApiFailure } from "../api/client";
import { LoginForm } from "../pages/login";
import { AddMemberForm } from "../pages/members";
import { MeContext, signIn, type Me } from "../session";
import { CreateForm } from "./create-dialog";
import { EnrollForm, type AllOrganizations } from "./enroll-dialog";

vi.mock("../session", async (original) => ({
  ...(await original<typeof import("../session")>()),
  signIn: vi.fn(),
}));

type Props = Record<string, unknown> & { children?: ReactNode };

/** The first element of the tree (not rendered further) with this property. */
function find(node: ReactNode, prop: string): ReactElement<Props> | undefined {
  if (Array.isArray(node))
    return node.map((n: ReactNode) => find(n, prop)).find((found) => found !== undefined);
  if (!isValidElement<Props>(node)) return undefined;
  return node.props[prop] !== undefined ? node : find(node.props.children, prop);
}

/**
 * Renders `component` and returns the submit handler of its form. `during` runs in the render, so a
 * state it sets is applied before the handler is taken.
 */
function submitOf(
  component: () => ReactNode,
  client = new QueryClient(),
  during?: (tree: ReactNode) => void,
): () => Promise<void> {
  let tree: ReactNode;
  function Probe() {
    tree = component();
    during?.(tree);
    return tree;
  }
  renderToStaticMarkup(
    createElement(
      QueryClientProvider,
      { client },
      createElement(
        MeContext.Provider,
        { value: { id: "u1", isInstallationAdmin: true } as Me },
        createElement(MemoryRouter, { initialEntries: ["/login"] }, createElement(Probe)),
      ),
    ),
  );
  const onSubmit = find(tree, "onSubmit")?.props.onSubmit as ((e: unknown) => unknown) | undefined;
  if (!onSubmit) throw new Error("no form");
  // The forms return nothing from onSubmit (`void submit(e)`): let the request settle.
  return async () => {
    onSubmit({ preventDefault: () => {} });
    await new Promise((resolve) => setTimeout(resolve, 0));
  };
}

const refused = new ApiFailure({ status: 500 });

/** Each form: its submit handler, the request it sends and what to make that answer. */
const FORMS = {
  login: () => {
    const send = vi.mocked(signIn);
    return { send, ok: undefined, submit: submitOf(LoginForm) };
  },
  "create dialog": () => {
    const send = vi.fn();
    const form = () =>
      CreateForm({
        kind: "organization",
        triggerLabel: "New",
        title: "New",
        fields: [{ name: "name", label: "Name" }],
        create: send,
        invalidateKey: ["organizations"],
        onClose: () => {},
      });
    return { send, ok: undefined, submit: submitOf(form) };
  },
  "token dialog": () => {
    const send = vi.spyOn(api, "POST");
    const organizations = {
      items: [{ id: "o1", name: "Acme" }],
      complete: true,
      loadedOnce: true,
      failure: null,
      retry: () => {},
    } as unknown as AllOrganizations;
    const form = () => EnrollForm({ organizations, onClose: () => {}, onIssued: () => {} });
    return { send, ok: { data: {} }, submit: submitOf(form) };
  },
  "add member dialog": () => {
    const send = vi.spyOn(api, "PUT");
    const client = new QueryClient();
    const user = { id: "u2", email: "bo@x.test", displayName: "Bo", status: "active" };
    client.setQueryData(["users"], { pages: [{ items: [user] }], pageParams: [undefined] });
    let chosen = false;
    const form = () => AddMemberForm({ scope: "organizations", scopeId: "o1", onClose: () => {} });
    // Choose the user in the picker, as a click on the row would.
    const submit = submitOf(form, client, (tree) => {
      if (chosen) return;
      chosen = true;
      const region = find(tree, "renderRows")!.props as {
        renderRows: (items: unknown[]) => ReactElement<{
          picker: { onSelect: (id: string) => void };
        }>;
      };
      region.renderRows([user]).props.picker.onSelect("u2");
    });
    return { send, ok: { data: { role: "viewer" } }, submit };
  },
};

describe("a second submit after the first request settled, the form still mounted", () => {
  beforeEach(() => void vi.restoreAllMocks());

  it.each(Object.keys(FORMS) as (keyof typeof FORMS)[])(
    "%s: after a success no second request is sent",
    async (name) => {
      vi.mocked(signIn).mockReset();
      const { send, ok, submit } = FORMS[name]();
      send.mockResolvedValue(ok as never);
      await submit();
      expect(send).toHaveBeenCalledTimes(1);
      await submit();
      expect(send).toHaveBeenCalledTimes(1);
    },
  );

  it.each(Object.keys(FORMS) as (keyof typeof FORMS)[])(
    "%s: after a failure the next submit is sent",
    async (name) => {
      vi.mocked(signIn).mockReset();
      const { send, submit } = FORMS[name]();
      send.mockRejectedValue(refused);
      await submit();
      await submit();
      expect(send).toHaveBeenCalledTimes(2);
    },
  );
});
