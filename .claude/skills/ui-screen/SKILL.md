---
name: ui-screen
description: >
  Builds or changes a page or dialog in apps/web/src with the house design system (React Aria Components, Tailwind v4, Lucide), 
  covering four states, permission rules (CI-08), error messages, accessibility and tests. Use when the frontend engineer implements any screen.
---

Purpose: a screen that composes from the design system, handles loading/empty/error/success states, respects permissions, and leaves local mode unchanged.

1. Read `docs/specs/<ID>.md` and the API contract (route in `docs/p0/02 §6.2`, permission rule in `08 §2`). Find similar pages in `apps/web/src/pages/` (projects.tsx is a good model for CRUD list; runs.tsx for async events with SSE).
2. Compose from design system: `PageHeader`, `Panel`, `SectionLabel`, `Button`, `TextField`, `Checkbox`, `Switch`, `Select`, `Dialog`, `DialogTrigger`, `Table`/`Column`/`Row`/`Cell`, `Tabs`, `Menu`, `Badge`, `Spinner`, `SegmentedControl`, `ComboBox`, `StatusIcon` (from `packages/ui/src/index.ts`). Reuse `LoadState`, `FormDialog`, `ConfirmDialog`, `useFormSubmit` from `apps/web/src/components.tsx`. Add component to `packages/ui` only if TWO screens need it (mục 02 §5).
3. Style with Tailwind v4 and semantic tokens from `packages/ui/src/styles.css`: `canvas`, `surface`, `surface-muted`, `border`, `border-strong`, `fg`, `fg-muted`, `fg-subtle`, `heading`, `accent`, `accent-subtle`, `on-accent`, `focus`, `success`, `success-bg`, `warning`, `warning-bg`, `danger`, `danger-fg`, `danger-subtle`, `info-subtle`, `ai` (agent output), `ai-subtle`. No raw hex; dark mode derives from tokens.
4. Data flow: `useResource(load, key)` from hooks; key identifies what (include project ID, filter params). Calls in `api*.ts`, not in page component. Lazy load: render page, query in effect. Cached by key; cache busts when key changes.
5. Four states in one fixed region: loading (show `Spinner`, "Loading…"), empty (say next action), error (`role="alert"`, text from `errorMessage(error)`), data (render). Keep headers and input controls mounted. Reserve space for async messages so layout doesn't jump.
6. Permissions (mục 08 §2): `can(projectId, "permission.name")` from `useMe()` hides/disables denied actions. `can()` always true in local mode (no auth), so local renders exactly as before. Hosted: `hosted` context flag for hosted-only parts. Server decides; UI hiding is usability, not security.
7. Error codes from `MESSAGES` in `apps/web/src/api.ts`: map each code to human text saying what to do (not just "error XYZ"). When server returns new code, add it here.
8. Test with Playwright (`apps/web/e2e/*.spec.ts`, chưa có: M1). Stub fetch, answer `GET /me` with user. Render, query by role/label, drive with keyboard, assert states and one denied role. No hardcoded sleeps; wait on observable state (`expect(locator).toBeVisible()`).
9. Run: `npm run typecheck && npm test && npm run build`. Report all failures with output. When tests ready: `cd apps/web && npm run test:e2e` (builds and starts compose stack; slow).

Deeper UX rules: use `ui-ux-pro-max` skill for design polish. House design system wins; never fork its colors or drop shadows.

Checklist (WCAG 2.2 AA)
- [ ] Every input has visible label or `aria-label`; icon buttons have names; decorative icons `aria-hidden="true"`.
- [ ] Keyboard-navigable; dialogs trap focus and restore after close; no hover-only actions.
- [ ] Focus visible via `focusRing` token; one `<h1>` via `PageHeader`; status cues by color + icon or text.
- [ ] Token-based contrast (`fg` on `surface`, `danger-fg` on `danger-subtle`); targets ≥24px clickable area.
- [ ] Four states, one denied role, local mode unchanged, new error codes in `MESSAGES`.

Interface details (source: Vercel web-interface-guidelines, adapted)
- [ ] `<button>` for actions, `<a href>` for navigation, never `<div onClick>`; native before ARIA.
- [ ] `:focus-visible` only, never `:focus`; `focus-within` for compound controls. Never remove focus ring without replacement.
- [ ] Sticky bars never cover focused element; anchors get `scroll-mt-[var(--header-height)]`.
- [ ] Async toast/status announced in persistent `aria-live="polite"` region (not removed after action).
- [ ] Inputs: correct `type`, `inputMode` (number, email, etc.), `name`. `spellCheck={false}` on IDs/paths. Passwords: `type="password"`, `autocomplete="new-password"`, never prefilled, never in URL. Never block paste.
- [ ] Submit button enabled → pressed/loading with spinner → disabled. `useFormSubmit` handles this. Failed submit focuses first invalid field.
- [ ] Placeholders: example value. Ellipsis: `…` (U+2026), not `...`.
- [ ] Confirm destructive actions in `ConfirmDialog` naming the item. Consider undo for less-risky actions.
- [ ] Animation: `transform`/`opacity` only. Explicit `transition: transform opacity` (never `all`).
- [ ] Numeric columns: right-aligned, `tabular-nums` font variant.
- [ ] Long text: `truncate`, `line-clamp-*`, `break-words`; `min-w-0` on flex children. Test empty, short (10 chars), and very long (500 chars) values.
- [ ] Filters, tabs, selection in URL (IDs only; no tokens, secrets, PII). Links for navigation (middle-click works). Pagination or virtual scroll for unbounded lists (workflow runs, audit log).
- [ ] Dates/numbers via `Intl.DateTimeFormat`, `Intl.NumberFormat`; no hand-built formatting.
- [ ] Dark mode: `color-scheme: light dark` on root; tokens handle rest.

Pitfalls
- Bare `<button>` or `<input>`: use design system; labels and focus come from components.
- `LoadState` preserves old data while reloading. Do not blank rows on refetch; data flow: load state → old data shown → new data replaces it.
- Change `useResource` key when project ID changes or filter changes, else old project's data flashes.
- New API route with no permission rule (mục 08 §2) → server rejects with 403. Alert EM; backend engineer adds rule, not you. Never bypass with client-side check.
