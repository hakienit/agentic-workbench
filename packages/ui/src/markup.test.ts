import { readdirSync, readFileSync } from "node:fs";
import { createElement as h, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import {
  Alert,
  Breadcrumb,
  Breadcrumbs,
  Button,
  PageHeader,
  Select,
  Spinner,
  Status,
  TabLinks,
  TextField,
} from "./index";

// Server-rendered markup of the components: roles, names and ARIA state. Behaviour that
// needs a browser (focus return, keyboard, axe) is proved by the Playwright specs of WB-005.
const html = (el: ReactElement) => renderToStaticMarkup(el);

describe("component markup", () => {
  it("PageHeader renders one h1 with the title", () => {
    const out = html(h(PageHeader, { title: "Organizations", description: "All of them" }));
    expect(out.match(/<h1[ >]/g)).toHaveLength(1);
    expect(out).toContain("Organizations</h1>");
  });

  it("Alert has role alert and a hidden icon; Status has role status", () => {
    expect(html(h(Alert, null, "Failed"))).toMatch(
      /role="alert"[^>]*>.*<svg[^>]*aria-hidden="true"/s,
    );
    expect(html(h(Status, null, "Loading…"))).toContain('role="status"');
  });

  it("Spinner is decorative", () => {
    expect(html(h(Spinner))).toContain('aria-hidden="true"');
  });

  it("Button is a button of type button; pending shows the spinner and aria-disabled", () => {
    const idle = html(h(Button, null, "Save"));
    expect(idle).toMatch(/<button[^>]*type="button"/);
    expect(idle).not.toContain("<svg");
    const pending = html(h(Button, { isPending: true }, "Save"));
    expect(pending).toContain("<svg");
    expect(pending).toContain('aria-disabled="true"');
  });

  it("TextField links label, description and error to the input", () => {
    const out = html(
      h(TextField, {
        label: "Email",
        name: "email",
        type: "email",
        autoComplete: "email",
        description: "Work address",
        isInvalid: true,
        errorMessage: "Taken",
      }),
    );
    expect(out).toContain(">Email</label>");
    expect(out).toContain('type="email"');
    expect(out).toMatch(/autocomplete="email"/i); // HTML attribute names are case-insensitive
    expect(out).toContain('aria-invalid="true"');
    expect(out).toContain("Taken");
    expect(out).toContain("Work address");
    expect(out).toMatch(/aria-describedby="[^"]+ [^"]+"/);
  });

  it("TextField without isInvalid shows no error and no aria-invalid", () => {
    const out = html(h(TextField, { label: "Name", errorMessage: "Nope" }));
    expect(out).not.toContain("Nope");
    expect(out).not.toContain("aria-invalid");
  });

  it("TabLinks marks only the current tab with aria-current", () => {
    const out = html(
      h(TabLinks, {
        "aria-label": "Sections",
        current: "b",
        items: [
          { id: "a", href: "/a", label: "A" },
          { id: "b", href: "/b", label: "B" },
        ],
      }),
    );
    expect(out).toContain('<nav aria-label="Sections">');
    expect(out.match(/aria-current="page"/g)).toHaveLength(1);
    expect(out).toMatch(/href="\/b"[^>]*aria-current="page"|aria-current="page"[^>]*href="\/b"/);
  });

  it("Breadcrumbs is a named nav and the last crumb is current", () => {
    const out = html(
      h(Breadcrumbs, {
        "aria-label": "Path",
        children: [
          h(Breadcrumb, { key: "home", href: "/", children: "Home" }),
          h(Breadcrumb, { key: "org", children: "Org" }),
        ],
      }),
    );
    expect(out).toContain('<nav aria-label="Path">');
    expect(out).toContain('aria-current="page"');
    expect(out).toContain('href="/"');
  });

  it("Select has a visible label and a hidden native select", () => {
    const out = html(
      h(Select, {
        label: "Role",
        name: "role",
        items: [{ id: "admin", label: "Admin" }],
        selectedKey: "admin",
        onSelectionChange: () => undefined,
      }),
    );
    expect(out).toContain("Role");
    expect(out).toContain("Admin");
    expect(out).toContain('name="role"');
  });
});

// Source rules of WB-005 2.6 and the F-02 card: tokens only, nothing that sets styles by markup.
describe("source rules", () => {
  const dir = new URL("./", import.meta.url);
  const files = readdirSync(dir).filter((f) => /\.tsx?$/.test(f) && !f.endsWith(".test.ts"));
  it("has component files to scan", () => expect(files.length).toBeGreaterThan(8));
  it.each(files)("%s: no raw colour, inline style, injected style or HTML sink", (f) => {
    const src = readFileSync(new URL(f, dir), "utf8");
    expect(src).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(src).not.toMatch(
      /\bstyle=|setAttribute\(\s*["']style|cssText|createElement\(\s*["']style|dangerouslySetInnerHTML|<style\b/,
    );
  });
});
