---
name: ui-screen
description: >
  Builds or changes a page or dialog in apps/web/src with the house design system (React Aria Components, Tailwind v4, Lucide, Inter),
  covering four states, permission rules (CI-08), the message catalogue, the CSP, accessibility and tests. Use when the frontend engineer implements any screen.
---

Purpose: a screen that composes from the design system, handles loading/empty/error/success states, respects permissions and the CSP, and has its criteria proved by tests.

Source of truth for the web layer: `docs/specs/WB-005-tasks.md` (2.1 toolchain, 2.3 static serving and CSP, 2.4 API layer, 2.5 screens, 2.6 design system, 2.7 e2e), ADR-0023 (toolchain) and ADR-0024 (serving). Where this skill and the tasks file differ, the tasks file wins.

1. Read `docs/specs/<ID>.md` and the API contract: the route in `crates/wb-server/openapi.json` (its `x-permission` label) and the rule in `docs/p0/08` §2. Find a similar page in `apps/web/src/pages/`: `organizations.tsx` (list plus create), `members.tsx` (list, role change, remove with confirm), `users.tsx` (installation-admin only), `login.tsx` (form, alerts).
2. Compose from the design system `@workbench/ui` (`packages/ui/src/index.ts`): `Alert`, `Status`, `Breadcrumbs`/`Breadcrumb`, `Button`, `Dialog`, `Modal`, `ConfirmDialog`, `DialogTrigger`, `Form`, `Link`, `PageHeader`, `Select`, `Spinner`, `Table`/`TableHeader`/`TableBody`/`Column`/`Row`/`Cell`, `TabLinks`, `TextField`, `RouterProvider`. `apps/web` does not import `react-aria-components` directly; add a re-export to `index.ts` instead. App-level parts in `apps/web/src/components/`: `ListRegion` (a list with its four states), `CreateDialog` (modal create form; the server validates, a failure with `field` shows on that field), `LoadingState`/`ErrorState`/`FailureState`/`NotFoundState`/`NotAllowedState`, `LiveRegion` and `useAnnounce`, `usePageTitle`, `Layout`. Add a component to `packages/ui` only if TWO screens need it (mục 02 §5).
3. `packages/ui` is NOT a copy of Test Bench (WB-005 PM-15 (b); `packages/ui/PROVENANCE.md` says "not copied"). Never copy files, class lists or tests from Test Bench or another repository into it; if you think you need to, ask the EM.
4. Style with Tailwind v4 classes and the semantic tokens of `packages/ui/src/styles.css`: `canvas`, `surface`, `surface-muted`, `border`, `border-strong`, `fg`, `fg-muted`, `fg-subtle`, `heading`, `accent`, `accent-hover`, `accent-subtle`, `on-accent`, `focus`, `success`, `success-bg`, `warning`, `warning-bg`, `danger`, `danger-hover`, `danger-fg`, `danger-subtle`, `info-subtle`, `ai`, `ai-subtle`, `scrim`. No raw hex; dark mode derives from the tokens. Font family is "Inter Variable" (self-hosted, `@fontsource-variable/inter`). A new class in a new folder needs its `@source` line (tasks 2.6).
5. CSP (exact string in `docs/p0/08` §11, served by `wb-server`, checked byte for byte by 5A-12): `default-src 'self'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'`. Consequences:
   - No inline styles: no `style={...}` props, no `<style>` elements, no CSS-in-JS that injects at runtime. No inline scripts, no `eval`, no third-party origin (fonts, images, analytics). Never loosen the CSP; a library that needs `'unsafe-inline'` goes to the EM.
   - React Aria's `usePress` would inject `<style id="react-aria-pressable-style">`. The guard: an empty `<template id="react-aria-pressable-style"></template>` in `apps/web/index.html` `<head>`, and the rule `[data-react-aria-pressable] { touch-action: pan-x pan-y pinch-zoom; }` inside `@layer` in `packages/ui/src/styles.css`. Never remove either; `packages/ui/src/pressable-style.test.ts` is the tripwire and 5A-61 proves it in the browsers. Known limit: `usePreventScroll` injects on iOS only.
6. Data flow (tasks 2.4): calls go through the typed client `api` of `apps/web/src/api/client.ts` (`openapi-fetch` on `schema.d.ts`, generated from `openapi.json` by `npm run gen:api`; never edit `schema.d.ts` by hand; CI-04 fails on drift). Queries are TanStack Query hooks in `apps/web/src/api/lookup.ts` with keys from `keys` that always include the parent id; lists use `PAGE_LIMIT` and the `nextCursor` of the previous page. No fetch in a page component.
7. Four states in one fixed region: use `ListRegion` for lists. Loading (`Spinner`), empty (names the next action), error (`role="alert"`, text from `errorText(failure)`, a Retry button), data. Headings and controls stay mounted in every state; reserve space so the layout does not jump.
8. Every UI text lives in the typed catalogue `apps/web/src/messages.ts` (English only, WB-005 PM-9). No string literal in JSX for user-visible text; `messages.test.ts` lists the keys. Error codes map to text in `apps/web/src/api/errors.ts` (`ERROR_CODES`, `errorText`); a new server code gets an entry there and in the catalogue.
9. Permissions (mục 08 §2): the UI hides only what `GET /me` says (`isInstallationAdmin`; WB-005 PM-10 (a)); every 403 reads as "not allowed". The server decides; UI hiding is usability, not security.
10. Page title and focus: call `usePageTitle(<catalogue name>)` once per page ("<name> - Workbench", 5A-57). One `<h1>` per page through `PageHeader`; `Layout` moves focus to the new page's `h1` after a client-side route change (not on first load), so do not add your own focus jump.
11. `Button isPending`: shows a spinner, sets `aria-disabled` (not `isDisabled`, so focus stays on the button) and blocks presses; a pending submit button becomes `type="button"`. Still guard double submit with a ref in the handler (two activations in one tick, 5A-23), as `login.tsx` and `CreateDialog` do.
12. Tests:
    - Unit (Vitest, `*.test.ts` next to the code): pure logic (error mapping, `safeNext`, session outcomes). Run by `npm test`.
    - e2e (Playwright, owned by qa-engineer, `apps/web/e2e/*.spec.ts`): every spec imports `test` and `expect` from `./support/fixtures`, never from `@playwright/test`. Fixtures: `baseURL` (from `WB_E2E_URL` at test time), `throttleURL`, `hostURL("127.0.0.1" | "localhost")`, `admin`, `api` (seeding through the real API), `seed` (records every generated secret for the CI-10 scan), `signedIn`. Helpers in `support/ui.ts` (`openAs`, `seedTree`, `hold`, `liveRegion`, `signOutButton`).
    - Test titles start with the criterion id (`5A-28 sign-out shows the login page @engines`); `scripts/web/summary.mjs` counts criteria from that prefix.
    - Tags: `@engines` runs the test in chromium, firefox and webkit (only for 5A-28, 5A-34, 5A-62 and one 5A-61 case); `@chrome` runs it in the installed Google Chrome (5A-63). Everything else runs in chromium only.
    - `scripts/check-web.sh` sets `WB_NO_CHROME=1` on Linux non-x86_64 (no Google Chrome build) and nothing else. It unsets `WB_NO_WEBKIT`, so the webkit project runs on macOS and Linux. (Note 2026-12-22, PM "ok": the webkit project was left out on Linux from 2026-12-16 because WebKitGTK dropped the `Secure` cookie on plain-http loopback; WB-003 amendment D-3 removed `Secure` there and run 51001933837 passed WebKit on Linux 8/8.) `WB_NO_CHROME` is set from `uname` only and prints a named NOT RUN line; a left-out project never counts as a pass. Never set either variable yourself to make a run green.
    - Query by role and label, drive with the keyboard, assert the visible state; no hard-coded sleeps. Trace, video and screenshots stay off (they would hold secrets).
13. Run: `npm run lint && npm run typecheck && npm test && npm run build`, then the whole web gate `scripts/check-web.sh` (it also runs the licence, API-type and mermaid checks and the e2e run on the throwaway Postgres; it is called from `scripts/check.sh`). Report all failures with output; an engine that could not launch is reported as not run, not as passed.

Deeper UX rules: use the `ui-ux-pro-max` skill for design polish. House design system wins; never fork its colors or drop shadows.

Checklist (WCAG 2.2 AA)
- [ ] Every input has a visible label or `aria-label`; icon buttons have names; decorative icons `aria-hidden="true"`.
- [ ] Keyboard-navigable; dialogs trap focus and restore it after close; no hover-only actions.
- [ ] Focus visible via the `focus` token; one `<h1>` via `PageHeader`; `usePageTitle` called; status cues by color plus icon or text.
- [ ] Token-based contrast (`fg` on `surface`, `danger-fg` on `danger-subtle`); targets at least 24px.
- [ ] Four states, one denied role, every text in `messages.ts`, new error codes in `errors.ts`.
- [ ] No `style=` prop, no injected `<style>`, no third-party origin; the pressable-style guard untouched.

Interface details (source: Vercel web-interface-guidelines, adapted)
- [ ] `<button>` for actions, `<a href>` (`Link`) for navigation, never `<div onClick>`; native before ARIA.
- [ ] `:focus-visible` only, never `:focus`; `focus-within` for compound controls. Never remove the focus ring without a replacement.
- [ ] Sticky bars never cover the focused element.
- [ ] Async status announced in the persistent `LiveRegion` (`useAnnounce`), not a region removed after the action.
- [ ] Inputs: correct `type`, `inputMode`, `name`. `spellCheck={false}` on IDs and slugs. Passwords: `type="password"`, the right `autoComplete`, never prefilled, never in the URL, storage, query cache or a log. Never block paste.
- [ ] Submit: `isPending` while the request runs plus a ref guard. Failed submit focuses the field named by the error, else shows one alert.
- [ ] Placeholders: example value. Ellipsis: `…` (U+2026), not `...`.
- [ ] Confirm destructive actions in `ConfirmDialog` naming the item.
- [ ] Animation: `transform`/`opacity` only; never `transition: all`.
- [ ] Long text: `truncate`, `break-words`; `min-w-0` on flex children. Test empty, short and very long (500 chars) values.
- [ ] Selection and navigation in the URL (IDs only; no tokens, secrets, PII). Unbounded lists page with the cursor ("Load more").
- [ ] Dates and numbers via `Intl.DateTimeFormat`, `Intl.NumberFormat`.

Pitfalls
- Bare `<button>` or `<input>`: use the design system; labels and focus come from the components.
- Query keys without the parent id: the old organization's data flashes on the next page.
- A `style` prop or a library that injects CSS works in dev and breaks under the served CSP; 5A-61 catches it, the review should first.
- Unknown paths such as `/favicon.ico` get `index.html` from the server (ADR-0024 fallback); do not reference files that are not in the build.
- New API route with no permission rule (mục 08 §2) is refused by CI-08. Alert the EM; the backend engineer adds the rule. Never bypass with a client-side check.
