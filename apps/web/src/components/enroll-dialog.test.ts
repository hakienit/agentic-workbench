// No DOM in the unit setup: the form is rendered to markup on the server, which is enough to see
// what it shows. Pressing Retry is the browser's to prove.
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { ApiFailure } from "../api/client";
import { messages } from "../messages";
import { MeContext, type Me } from "../session";
import { createFailureText, EnrollForm, type AllOrganizations } from "./enroll-dialog";

const loaded: AllOrganizations = {
  items: [
    { id: "o1", name: "Acme", slug: "acme", createdAt: "2026-01-01T00:00:00Z" },
  ] as AllOrganizations["items"],
  complete: false,
  loadedOnce: true,
  failure: null,
  retry: () => {},
};

const markup = (organizations: AllOrganizations) =>
  renderToStaticMarkup(
    createElement(
      MeContext.Provider,
      { value: { id: "u1", isInstallationAdmin: false } as Me },
      createElement(EnrollForm, { organizations, onClose: () => {}, onIssued: () => {} }),
    ),
  );

describe("EnrollForm", () => {
  it("shows a failed reload above the organizations already loaded, with Retry", () => {
    const html = markup({
      ...loaded,
      failure: new ApiFailure({ status: 500, requestId: "req-1" }),
    });
    expect(html).toContain('role="alert"');
    expect(html).toContain("req-1");
    expect(html).toContain(messages.state.retry);
    expect(html).toContain(messages.nodes.token.submit);
    expect(html.indexOf('role="alert"')).toBeLessThan(html.indexOf(messages.nodes.organization));
  });

  it("shows no alert while the list loads without a failure", () => {
    const html = markup(loaded);
    expect(html).not.toContain('role="alert"');
    expect(html).toContain(messages.nodes.token.submit);
  });
});

describe("createFailureText", () => {
  it("says a token may have been created when no answer came", () => {
    expect(createFailureText(new ApiFailure({ status: 0 }))).toBe(messages.nodes.token.noAnswer);
  });

  it("reads an answered refusal as every other write does", () => {
    expect(createFailureText(new ApiFailure({ status: 403 }))).toBe(
      messages.errors["auth.forbidden"],
    );
  });
});
