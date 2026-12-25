// A navigation to /login while the page is still mounted (a sign-out in another tab just after a sign-in)
// must give a fresh form: the form that signed in keeps its submit guard. No DOM here, so this checks
// what makes React remount it: the component that holds the guard is keyed by the location.
import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter, useLocation } from "react-router";
import { expect, it } from "vitest";
import { LoginForm, LoginPage } from "./login";

it("keys the login form by the navigation that brought the page", () => {
  let tree: ReactElement | undefined;
  let key = "";
  function Probe() {
    key = useLocation().key;
    tree = LoginPage();
    return null;
  }
  renderToStaticMarkup(
    createElement(
      MemoryRouter,
      { initialEntries: [{ pathname: "/login", key: "a" }] },
      createElement(Probe),
    ),
  );
  expect(key).toBe("a");
  expect(tree?.key).toBe(key);
  expect(tree?.type).toBe(LoginForm);
});
