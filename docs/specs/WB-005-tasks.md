# WB-005: task split

Spec: `docs/specs/WB-005.md`, approved by the PM on 2026-12-16 with every recommended default (reply "approve WB-004 và approve WB-005"; PM-5 (a), PM-8 this Mac, PM-9 (a), PM-10 (a) to PM-14 (a), PM-15 (b), PM-16 (a), T-W1 to T-W17). Written by solution-architect, 2026-12-16. Where this file differs from the spec, this file wins; the differences are listed in section 6. ADRs: `docs/adr/0023-js-toolchain-npm-vite-generated-api-types.md`, `docs/adr/0024-wb-server-serves-web-build-from-memory-fallback.md`.

Updated 2026-12-16 by the solution-architect with the R-01 result (tech-researcher report of 2026-12-16; section 2.9 holds the answers, 2.1 the pin table) and the EM's decision on the React Aria style injection (option (a), CSP unchanged). Contracts changed by R-01: 2.1 (pins, Node, Vite 8, TypeScript 5.9.3, Tailwind `@source`, font family, the pressable-style guard, Vitest JSON in config), 2.2 (licence parser, policy, mermaid bundle, step 7), 2.3 (hashed-name rule), 2.6 (font family, `@source`, pressable rule), 2.7 (`baseURL` by fixture, Playwright 1.64.0, axe probe), section 6, section 9, section 10. Updated again 2026-12-16 after F-01 (EM report): Vite 8.4.2 and `rolldown` 1.4.0 recorded (2.1); hashed-name rule corrected (2.3, ADR-0024 point 4); licence scope of `allow` entries and the F-01 lockfile findings (2.2, coverage 5A-07); L-1 and L-2 recorded, N-1 wording corrected, L-2 khroma opened (section 10); Node and browsers in CI moved to D-02 per WB-004-tasks section 7 (2.2, section 3, section 8, section 10); `passWithNoTests` not set (2.2 step 7). Updated a third time 2026-12-16 for W4 A-1 and the review amendments the PM approved (EM report): M-1 API `Cache-Control: no-store` (2.3, 2.8, section 4, section 6 item 8; criterion 5A-69); M-2 sign-out failure alert (2.4, section 3, section 4; 5A-28 reworded, criterion 5A-70); `summary.mjs` and `scripts/check.sh` expected ids (2.2); L-2 khroma approved (coverage 5A-07, section 10); A-1 done (section 3). Then the WebKit engine decision of the PM (2026-12-16): projects per platform (2.7), the NOT RUN lines (2.2 step 8b), risks (section 5), unprovable list (section 10).

Subagents cannot start other subagents, so the EM runs the waves in order. Within a wave every task touches files no other task touches. A task that finds it needs a file owned by another task, a new npm package or a new crate stops and reports to the EM; it does not edit the file. Versions come only from the pin table of 2.1; no engineer pins a version from memory.

One cargo build at a time on this Mac: every cargo command uses the default `target/` or the existing `target/wb-acceptance/` (failpoints build of `scripts/check.sh`), never a new `--target-dir` or `CARGO_TARGET_DIR`. Two cargo commands in parallel wait on the target lock; they never use a second directory (disk, section 9).

## 1. Waves

| Wave | Part | Tasks | Starts when |
|---|---|---|---|
| W0 | - | R-01 tech-researcher (questions of section 2.9; done 2026-12-16); E-1 EM confirms ownership (section 10) | now |
| W1 | A | F-01 JS toolchain skeleton (every `package.json`, the lockfile, `.nvmrc`, configs); D-01 web check scripts (new files under `scripts/`, not `scripts/check.sh`) | R-01 done (met); the PM's Node answer (section 10, N-1) |
| W2 | A | F-02 design system `packages/ui`; F-03 app shell, API layer, login, session; Q-01 check self-tests and 5A-04; Q-02 e2e launcher | W1 merged; `npm ci --ignore-scripts` and `npm run build` green |
| W2b | A | B-01 static serving in `wb-server`; Q-03 Rust tests 5A-09, 5A-11 to 5A-19, 5A-64 scan | W1 merged and WB-004 part A merged (see "Ordering with WB-004"); may run in parallel with W2 or W3 once both hold |
| W3 | A | F-04 tree pages; F-05 members tab and Users page; Q-04 e2e specs | W2 merged |
| W3b | A | EM runs `scripts/check-web.sh` directly (after `scripts/check.sh` has built `target/wb-acceptance/debug/wb-server` with B-01 in it, or the same `cargo build` by hand), the first full Playwright run; owners fix | W2b and W3 merged |
| W4 | A | D-02 `scripts/check.sh` integration; A-1 architect folds `WB_WEB_DIR` and headers into `docs/p0` | W3b green except 5A-07 (licence round); WB-004 part A merged |
| W5 | A | EM runs `scripts/check.sh`; code-reviewer reads every diff; security-reviewer reads the items of section 5; fix wave; PM accepts part A | W4 merged |
| W6 | B | PM runs the checklist of section 7 (5B-01 to 5B-03); EM records 5B-04 | part A accepted |

Gates per wave: W1 ends with `npm ci --ignore-scripts && npm run build && npm run lint && npm run format:check && npm run typecheck` green on the placeholder app. Licence round (between W1 and W2, EM and PM): the EM runs `npm run check:licences` on F-01's lockfile and takes each needed exception to the PM (PM-14 (a)); W2 starts without waiting for the answers, and 5A-07 stays the one expected red until they come. W2 and W3 end with the W1 gate plus `npm test` (5A-07's real-tree case may be red only for unanswered exceptions). W2b ends with `cargo check --workspace --all-targets`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test -p wb-server` and the new `wb-acceptance` tests, run one at a time. The full `scripts/check.sh` gates part A (W5), after D-02.

Ordering with WB-004: settled by `docs/specs/WB-004-tasks.md` section 7 (rules 1 to 6), which wins over this paragraph where they differ: `scripts/check.sh` after WB-004's 4B-20 run is green; the proof freeze of rule 2a (no half-built WB-005 change under `crates/`, `Cargo.*` or `scripts/` while a WB-004 proof runs); Node and browsers in CI after WB-004 part B is accepted (D-02); one cargo build at a time across both tickets. Earlier proposal, kept for the record: WB-004 T4-13 (a) keeps `scripts/check.sh` untouched by WB-004 except Linux fixes (WB-004 risk table, 4B-20). WB-005 changes `scripts/check.sh` (D-02) and `crates/wb-server` (B-01) only after WB-004 part A is merged, so the two tickets never edit one file in the same window and the WB-004 Linux proof 4B-20 is taken on the tree it specified. New files of WB-005 under `scripts/` (`scripts/check-web.sh`, `scripts/web/`) can land earlier: nothing calls them until D-02. Name reservation: WB-005 owns `scripts/check-web.sh` and `scripts/web/`; the WB-004 second check script (T4-13) takes another name. Cost of the wait: no Playwright criterion can run before B-01 is merged, so W3b waits on WB-004 part A. WB-004's defaults edit nothing under `crates/` (only T4-2 (b) or T4-12 (c) would), so if the WB-004 architect confirms that, B-01 may start right after W1 and only D-02 waits.

## 2. Contracts

Every task depends on these. A change goes through the EM to the architect.

### 2.1 npm workspace, Node, scripts (F-01)

Layout (all created by F-01; later tasks fill the `src/` files and never edit `package.json`, the lockfile or the config files):

```
/.nvmrc                       exact Node version, "26.15.0" (no "v", no alias); "26.8.1" only under N-1 fallback (section 10)
/package.json                 private; "workspaces": ["apps/web", "packages/ui"]; scripts below; root devDependencies
/package-lock.json            lockfileVersion 3, committed
/tsconfig.base.json           strict, noUncheckedIndexedAccess, noEmit, moduleResolution "bundler", jsx "react-jsx", no skipLibCheck unless commented
/eslint.config.js             flat config, rules of 5A-02
/.prettierrc.json             { "endOfLine": "lf" } plus house choices
/.prettierignore              apps/web/src/api/schema.d.ts, apps/web/dist, node_modules, target, crates, docs, *.md
/vitest.config.ts             test.projects: web, ui, checks (all environment "node"); reporters ["default", "json"], outputFile { json: "target/web/vitest.json" }
/apps/web/package.json        name "@workbench/web", private, "type": "module"; script "build": "vite build", "dev": "vite"
/apps/web/tsconfig.json       extends ../../tsconfig.base.json; include src, e2e, vite.config.ts
/apps/web/vite.config.ts      see below
/apps/web/index.html          one <div id="root">, one module script /src/main.tsx; no inline script or style;
                              in <head>: <template id="react-aria-pressable-style"></template> (pressable guard, below)
/apps/web/README.md           setup, dev server caveat (spec R-5), browser install command, check command
/apps/web/public/assets/      only the Inter licence text (F-02 adds it); nothing at the root of public/
/apps/web/src/main.tsx        placeholder (h1 "Workbench"); F-03 replaces it
/packages/ui/package.json     name "@workbench/ui", private, "type": "module", "exports": { ".": "./src/index.ts", "./styles.css": "./src/styles.css" }; no build step
/packages/ui/tsconfig.json    extends ../../tsconfig.base.json
/packages/ui/src/index.ts     placeholder "export {};" (F-02 replaces it)
```

`vite.config.ts`: `@vitejs/plugin-react` and `@tailwindcss/vite`; `base: "/"`; `build.outDir: "dist"`, `build.assetsDir: "assets"`, `build.sourcemap: false`, `build.assetsInlineLimit: 0` (a `data:` font or script would break the CSP: `font-src` and `script-src` fall back to `'self'`), `build.modulePreload: { polyfill: false }`; `publicDir: "public"`; default file names `[name]-[hash].[ext]` under `assets/` (one level, no subdirectory: ADR-0024 point 2). Dev server: `server.proxy["/api"]` to `http://127.0.0.1:8080` with `changeOrigin: true` and an `Origin: http://127.0.0.1:8080` header, so the dev loop passes the Host and Origin rules; it is a convenience, not a gate (README says so). (Since 2026-12-22, WB-003 amendment D-3: no `changeOrigin`; `Host` and `Origin` are rewritten only for a page opened on `127.0.0.1` or `localhost`.)

Vite 8 build check (F-01 acceptance, R-01 finding 4: the four build options were not verified under Vite 8, which builds with Rolldown and has no esbuild or rollup in the tree). After `npm run build`, F-01 proves and reports, by commands on `apps/web/dist`: (a) no `*.map` file and no `sourceMappingURL` in any `.js` or `.css`; (b) `index.html` holds no `<script>` without `src` and no `<style>`, and no `style=` attribute; (c) `grep -l "url(data:" dist/assets/*.css` is empty (no inlined font or image); (d) no inline modulepreload polyfill (no `<script>` body in `index.html`; `grep -c "modulepreload" dist/assets/*.js` reported); (e) every file is directly under `dist/` (only `index.html`) or `dist/assets/` with no subdirectory; (f) `ls dist/assets` listed, so B-01's hashed-name rule (2.3) is checked against the real names (the seven Inter woff2 files among them). A failing item is fixed in the Vite config, never by a CSP change.

React Aria pressable style (R-01 finding 2; EM decision 2026-12-16, option (a), CSP unchanged). `usePress` of `react-aria` runs, on mount, `if (process.env.NODE_ENV === 'test' || document.getElementById('react-aria-pressable-style')) return;` and otherwise prepends `<style id="react-aria-pressable-style">@layer{[data-react-aria-pressable]{touch-action:pan-x pan-y pinch-zoom}}</style>` to `<head>`; under the CSP of `docs/p0/08` §11 (no `style-src`, so `'self'` only) that element is refused, one `securitypolicyviolation` per page load (5A-61 red). Compliant variant:
- `apps/web/index.html` carries `<template id="react-aria-pressable-style"></template>` in `<head>`. A `<template>` is not a style element and holds no CSS, so the CSP has nothing to judge; it is valid in `<head>` and inert. The guard finds the id and returns before creating the `<style>`. A `<style>` element in `index.html` would be inline too and blocked; a `<link rel="stylesheet" id=...>` would also work but needs one more asset; the `<template>` needs none.
- The same rule ships in the stylesheet: `packages/ui/src/styles.css` holds `@layer { [data-react-aria-pressable] { touch-action: pan-x pan-y pinch-zoom; } }` (served as a hashed asset under `'self'`), so the touch behaviour is kept.
- Tripwire, unit test `packages/ui/src/pressable-style.test.ts` (F-02): reads every `.mjs` and `.js` file under `node_modules/react-aria/dist` and fails unless the string `react-aria-pressable-style` occurs; also reads `apps/web/index.html` and fails unless it holds `id="react-aria-pressable-style"`, and reads `packages/ui/src/styles.css` and fails unless it holds `[data-react-aria-pressable]`. A React Aria upgrade that renames the id fails this test before 5A-61 fails in the browser.
- Proof that the guard works in browsers: 5A-61 per screen in Chromium, plus one 5A-61 case (login page, then the organization list after login) tagged `@engines`, so Firefox and WebKit prove it too. Not loosened: no `'unsafe-inline'`, no hash, no nonce. If 5A-61 stays red with the guard in place, there is no compliant variant left that keeps the CSP string; the EM takes it to the PM (section 10).
- Known second injection: `usePreventScroll` creates a `<style>` only when `isIOS() && isWebKit()` (iPhone, iPad). No Playwright project emulates iOS, so 5A-61 does not see it; on a real iPad it costs one violation report and the scroll-lock style. Recorded as a known limit (section 5), not fixed at M1.

Dependency placement (ADR-0023 point 1): `apps/web` and `packages/ui` `dependencies` hold only what is bundled into `dist`; everything else is a `devDependency` of the root. F-01 declares all of them at once, including QA's and devops' tools, as B-01 did for Cargo in WB-003. Nothing outside the pin table without the EM. Exact versions in `package.json` (no `^` or `~`).

Pin table (R-01, read 2026-12-16 from `https://registry.npmjs.org/<pkg>/<version>`; confidence H = registry or source read, M = secondary or inferred, L = unverified):

| Package | Where | Version | Licence | Confidence | Note |
|---|---|---|---|---|---|
| `react` | `apps/web` dep | 19.3.1 | MIT | H | |
| `react-dom` | `apps/web` dep | 19.3.1 | MIT | H | `scheduler` licence: lockfile run |
| `react-aria-components` | `packages/ui` dep | 1.23.0 | Apache-2.0 | H | pulls `react-aria` 3.54.0 (pressable guard above) |
| `react-router` | `apps/web` dep | 8.5.4 | MIT | H | engines Node `>=22.22.0`; `react-router-dom` no longer exists; `BrowserRouter` still in v8 |
| `@tanstack/react-query` | `apps/web` dep | 5.108.7 | MIT | H | |
| `openapi-fetch` | `apps/web` dep | 0.17.0 | MIT | H | no `Content-Type` on a bodiless request; no `credentials` default (set it) |
| `lucide-react` | `packages/ui` dep | 1.92.0 | ISC | H | |
| `@fontsource-variable/inter` | `packages/ui` dep | 5.3.2 | OFL-1.1 | H | ships in `dist`; PM exception (section 10); family name `"Inter Variable"` |
| `typescript` | root dev | 5.9.3 | Apache-2.0 | H | not `latest` 7.x: peers of `typescript-eslint` (`<6.1.0`) and `openapi-typescript` (`^5.x`) |
| `vite` | root dev | 8.4.2 (as built by F-01, 2026-12-16) | MIT | H | rule: the newest `8.x` at least 7 days old on the day of W1 (8.4.4 of 2026-12-15 was too new). Resolves `rolldown` 1.4.0 (not the 1.5.0 of 8.4.4) and `lightningcss` (MPL-2.0) |
| `@vitejs/plugin-react` | root dev | 6.3.1 | MIT | H | peer `vite ^8` |
| `tailwindcss` | root dev | 4.3.5 | MIT | H | |
| `@tailwindcss/vite` | root dev | 4.3.5 | MIT | H | `@tailwindcss/oxide` platform packages, no install script |
| `@types/react` | root dev | 19.3.4 | MIT | H | |
| `@types/react-dom` | root dev | 19.3.0 | MIT | H | |
| `@types/node` | root dev | 26.6.12 | MIT | H | matches Node 26 |
| `eslint` | root dev | 10.17.0 | MIT | H | pulls `minimatch` 11 (BlueOak-1.0.0) |
| `@eslint/js` | root dev | 10.0.1 | MIT | H | |
| `typescript-eslint` | root dev | 8.76.0 | MIT | H | |
| `eslint-plugin-react-hooks` | root dev | 7.1.1 | MIT | H | pulls `caniuse-lite` (CC-BY-4.0) through `@babel/core` (M) |
| `prettier` | root dev | 3.10.3 | MIT | H | |
| `vitest` | root dev | 5.1.2 | MIT | H | config key `test.projects`; inline projects inherit root options |
| `@playwright/test` | root dev | 1.64.0 | Apache-2.0 | H | browsers chromium 1248, headless shell 1248, webkit 2370 (already cached), firefox 1555 (to download); not 1.66.0 (full download) |
| `@axe-core/playwright` | root dev | 4.14.1 | MPL-2.0 | H | PM exception, dev |
| `axe-core` | transitive | 4.14.1 | MPL-2.0 | H | PM exception, dev |
| `openapi-typescript` | root dev | 7.13.0 | MIT | H | Node API `openapiTS()` plus `astToString()`; pulls `argparse` 2 (Python-2.0, L) |
| `mermaid` | root dev | 12.4.1 | MIT | H | pulls `elkjs` (`EPL-2.0 OR GPL-3.0-or-later`), `robust-predicates` (Unlicense), `dompurify` (`(MPL-2.0 OR Apache-2.0)`, passes) |

Licences not read by R-01 (the first lockfile run settles them): `react-aria`, `react-stately`, `@internationalized/*`, `client-only`, `use-sync-external-store`, `scheduler`, `cookie-es`, `@remix-run/route-pattern`, `openapi-typescript-helpers`, `undici-types`, `@tailwindcss/node`, most `mermaid` and `eslint` transitives. Not declared: `eslint-plugin-react` (the `dangerouslySetInnerHTML` ban is `no-restricted-syntax`), a form library (T-W8), an i18n library (PM-9 (a)), `jsdom` or `happy-dom` (unit tests are pure functions), `pg` (the launcher uses `psql`), `@mermaid-js/mermaid-cli`, a licence-checker package, `@fontsource/inter` (non-variable).

Node (R-01 finding 3): `.nvmrc` `26.15.0` (Node 26 is LTS since 2026-10-28, supported to 2029-04-30; 26.15.0 of 2026-12-07 is the newest security release, npm 11.21.3). `engines.node` in the root `package.json`: `">=26.15.0 <27"`. Installed lines that fail the engines of the pins: 20.20.2 (end of life, and vitest, mermaid, `@axe-core/playwright`, react-router), 22.12.0 (eslint 10, react-router 8). 26.15.0 is not installed: `nvm install 26.15.0` is a network install into `~/.nvm` that needs the PM's ok (section 10, N-1). Fallback, **needs PM ok**: `.nvmrc` `26.8.1` and `engines.node` `">=26.8.1 <27"` (installed, passes every engine, misses the security releases 26.12.1, 26.13.1 and 26.15.0). Homebrew's 24.3.0 is not used (`check-web.sh` looks on `PATH`, then nvm only).

Root scripts (names are the contract; D-01, D-02 and QA call them):

| Script | Command |
|---|---|
| `lint` | `eslint apps/web packages/ui scripts/web eslint.config.js vitest.config.ts --max-warnings 0` |
| `format:check` | `prettier --check apps/web packages/ui scripts/web package.json tsconfig.base.json eslint.config.js vitest.config.ts .prettierrc.json` |
| `typecheck` | `tsc -p apps/web && tsc -p packages/ui` |
| `test` | `vitest run` |
| `build` | `npm run build -w apps/web` |
| `gen:api` | `node scripts/web/check-api-types.mjs --write` |
| `check:api` | `node scripts/web/check-api-types.mjs` |
| `check:licences` | `node scripts/web/check-licences.mjs` |
| `check:mermaid` | `node scripts/web/check-mermaid.mjs` |
| `test:e2e` | `playwright test -c apps/web/e2e/playwright.config.ts` |
| `dev` | `npm run dev -w apps/web` |

ESLint rules (5A-02), errors, zero warnings: `@typescript-eslint/no-unused-vars`, `@typescript-eslint/no-explicit-any`, `no-eval`, `no-implied-eval`, `no-new-func`, `no-restricted-syntax` on `JSXAttribute[name.name='dangerouslySetInnerHTML']`, the `react-hooks` recommended rules. CRLF is caught by `prettier --check` (`endOfLine: "lf"`). ESLint ignores `apps/web/src/api/schema.d.ts`, `dist`, `node_modules`, `target`. Both tools get named paths, never `.`: the repository holds files they must not judge (`.claude/workflows/*.js` use top-level `return` and `await`; WB-004's YAML; `docs/`).

Vitest projects (`vitest.config.ts`, key `test.projects`): `web` = `apps/web/src/**/*.test.ts`; `ui` = `packages/ui/src/**/*.test.ts`; `checks` = `scripts/web/tests/**/*.test.ts`. Environment `node` for all; no DOM. The JSON report is set in the config (`reporters: ["default", "json"]`, `outputFile: { json: "target/web/vitest.json" }`), not by a command-line flag (`--outputFile.json` is not documented). `apps/web/e2e/` is excluded. Every test title starts with its criterion id when it proves one (`5A-04 ...`).

Browsers: `npx playwright install chromium firefox webkit` once (network). With `@playwright/test` 1.64.0 the cache already holds `chromium-1248`, `chromium_headless_shell-1248` and `webkit-2370`, so only `firefox-1555` downloads (to confirm with `npx playwright install --list` after F-01). Google Chrome from `/Applications` for the `chrome` project (`channel: "chrome"`; never `npx playwright install chrome`, which would replace the system Chrome). No `--with-deps` on macOS.

### 2.2 Web check scripts (D-01, D-02)

All take paths as options with repository defaults, read only, write nothing into the tree (`--write` of the first is the one exception), exit 0 or 1, and name the file or package at fault. Node standard library only, plus the named dev tool where stated. QA runs them on mutated copies in a temp directory.

`scripts/web/check-api-types.mjs [--openapi <file>] [--types <file>] [--write]` (5A-01, CI-04 TS half). Generates with the `openapi-typescript` Node API (`openapiTS(json)`, then `astToString(ast)`) from `--openapi` (default `crates/wb-server/openapi.json`), in memory, with fixed options. Default mode: compare byte for byte with `--types` (default `apps/web/src/api/schema.d.ts`); a difference prints `<types path> is stale; run: npm run gen:api` and exits 1. `--write` writes the file. One generator path for both, so the committed file is exactly what the check expects. Two facts R-01 could not confirm, which D-01 proves and reports: the output is deterministic (generate twice, compare), and `type: ["string", "null"]` (OpenAPI 3.1, used by `CreateProjectRequest`) becomes `string | null`. If either fails, D-01 stops and reports; the fallback is the `openapi-typescript` CLI with the same check, not a hand-written type.

`scripts/web/check-licences.mjs [--lock <file>] [--policy <file>]` (5A-07). Reads `package-lock.json` v3 (`packages`), skips the root entry (`""`) and entries with `link: true` (workspaces). The package name is the part of the key after the last `node_modules/`. For each entry:
- The `license` string is parsed as an SPDX expression: identifiers, `OR`, `AND`, parentheses (`(MPL-2.0 OR Apache-2.0)`), `AND` binding tighter than `OR`. `OR` is allowed when one side is allowed, `AND` when both are. `WITH`, `+`, `LicenseRef-*`, `SEE LICENSE IN ...` and anything that does not parse are unknown. A missing field, an object (legacy form) or an array is unknown.
- An unknown or not-allowed expression passes only through an exception whose `licence` equals the lock string exactly. So `EPL-2.0 OR GPL-3.0-or-later` (`elkjs`) needs an exception: neither side is allowed.
- Failure line: `name@version: <licence string or "no licence">`.
- Scope applies to exceptions only: a licence in `allow` passes in any entry, dev or production. So `tslib` 2.9.1 (`0BSD`, production: `react-aria-components` pulls `aria-hidden`, which pulls `tslib`, and it ships in `dist`) passes through `allow` under L-1 (a), with no exception and no scope check. Entries F-01's lockfile shows outside the original PM-7 list that pass this way: `tslib` (0BSD, prod), `graceful-fs` 4.2.12 (BlueOak-1.0.0, dev), the other BlueOak, Unlicense, CC-BY-4.0 and Python-2.0 entries of R-01; and through `OR`: `type-fest` (`(MIT OR CC0-1.0)`), `dompurify` (`(MPL-2.0 OR Apache-2.0)`).
- Scope of an exception: `"dist"` passes anywhere. `"dev"` passes only when the entry has `"dev": true` or `"devOptional": true`; otherwise it fails with `<name> is in the production tree`. `devOptional` counts as dev because npm sets it on a dev dependency that is also an optional dependency of a non-dev package, never on a package the production code imports (npm docs); the script prints such entries on one informational line so the reviewer sees them. There is no `peer` flag in lockfile v3 `packages` entries; `optional` alone does not make an entry dev.

Policy file `scripts/web/licence-policy.json`:

```json
{
  "allow": ["MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "Unicode-3.0", "CC0-1.0"],
  "exceptions": [
    { "package": "<name>", "licence": "<exact license string>", "scope": "dev | dist",
      "reason": "<why>", "approval": "<PM reply verbatim and date>" }
  ]
}
```

`allow` is the WB-004 PM-7 (a) list. If the PM approves the extension of section 10 (L-1), `allow` also holds `BlueOak-1.0.0`, `Unlicense`, `0BSD`, `CC-BY-4.0`, `Python-2.0` for the JS tree (this file only; `deny.toml` of WB-004 is not changed by WB-005). `package` is an exact name, or a prefix ending in `-*` for one family of per-platform packages (for example `lightningcss-*` with `lightningcss` itself as its own entry); one PM answer covers one entry. A third key `pending_pm` (as built by D-01) holds proposals without a PM answer; the script prints it on one informational line and never applies it. `exceptions` starts empty; the first run lists the packages that need one; the EM takes each to the PM (PM-14 (a)) and D-01 or the EM adds the approved entries (the file is devops-owned; the EM may edit it after a PM reply). Until then 5A-07 is red, as 4A-01 is for Rust.

`scripts/web/check-mermaid.mjs [--root <dir>]` (5A-08, CI-15). Finds every fenced block opened by a line that is exactly three backticks and `mermaid` in `**/*.md` under `--root` (default `docs`), launches Playwright's Chromium (headless), loads the `mermaid` browser bundle from `node_modules` into a blank page (no CSP there), and awaits `mermaid.parse(text)` per block (it throws on a syntax error; `suppressErrors` is never set). Bundle: `node_modules/mermaid/dist/mermaid.min.js` with `page.addScriptTag({ path })` if it defines `globalThis.mermaid` (R-01 could not confirm); otherwise `dist/mermaid.esm.min.mjs` with `page.addScriptTag({ type: "module", content })` that assigns the default export to `globalThis.mermaid`. D-01 checks which one works and reports it. Real tree today: 33 blocks in `docs/p0/*.md` (10 flowchart, 19 sequence, 3 state, 1 er). An error prints `<file>:<line of the fence>: <message>` and the run exits 1. Success prints `<n> blocks in <m> files`. No network.

`scripts/web/summary.mjs --vitest <json> --playwright <json>` (5A-10). Reads the Vitest JSON report and the Playwright JSON report, takes the id at the start of each test title (`^5A-\d\d`), counts tests whose outcome is passed (Vitest: `testResults[].assertionResults[]` with `status` `"passed"`) or `expected` (Playwright: `suites[].specs[].tests[]` with `status` = `test.outcome()`; a `test.fail` that failed is `expected` per Playwright semantics, confirmed by the W3b run). Playwright suites nest; the script walks them. Expected ids are a list at the top of the script: 5A-01 to 5A-04, 5A-07, 5A-08 (Vitest) and 5A-20 to 5A-63, 5A-65 to 5A-68, 5A-70 (Playwright). Prints `5A (web) n/m criteria with a passing test, k passing tests`; a missing id exits 1 naming it. 5A-05 and 5A-06 are the `npm ci` and build steps themselves (their `==>` lines); 5A-09, 5A-11 to 5A-19 and 5A-69 are keyed in the cargo summary of `scripts/check.sh`; 5A-64 is the scan step.

`scripts/check-web.sh` (no options; sources nothing; `set -euo pipefail`; every step prints `==> <step>`). Run from anywhere (`cd` to the repo root first). Steps in order:

1. Node selection (5A-09, spec R-2):
   ```bash
   want="v$(tr -d '[:space:]' < .nvmrc)"
   if [ "$(node --version 2>/dev/null || true)" != "$want" ]; then
     cand="${NVM_DIR:-$HOME/.nvm}/versions/node/$want/bin"
     if [ -x "$cand/node" ]; then PATH="$cand:$PATH"; export PATH; fi
   fi
   have="$(node --version 2>/dev/null || echo none)"
   [ "$have" = "$want" ] || { echo "check-web.sh: Node $want per .nvmrc is needed (found: $have); install it with: nvm install ${want#v}" >&2; exit 1; }
   ```
   `npm` is the one beside that `node` (same `bin`). Never `source nvm.sh`.
2. `npm ci --ignore-scripts --no-audit --no-fund` (5A-06).
3. `npm run lint` and `npm run format:check` (5A-02).
4. `npm run typecheck` (5A-03).
5. `npm run check:api` (5A-01).
6. `npm run check:licences` (5A-07).
7. `npm test` (5A-01 to 5A-04, 5A-07, 5A-08 self-tests, and the pressable tripwire of 2.1); the JSON report goes to `target/web/vitest.json` through `vitest.config.ts`. With no test file Vitest exits 1 ("No test files found"). Decision (2026-12-16): `vitest.config.ts` does **not** set `passWithNoTests`; a run with zero tests is a failure, which is what a gate should say. The step order is not changed to tolerate it: the W1 gate does not include `npm test`, and `check-web.sh` is first run at W3b, when F-02's tripwire and Q-01's tests exist. A run of `check-web.sh` before W2 is merged fails at step 7, and that failure is expected and documented here, not skipped.
8. `npm run build`, then `test -f apps/web/dist/index.html` (5A-05).
8b. Browsers present: a short `node -e` that checks `chromium.executablePath()`, `firefox.executablePath()` and `webkit.executablePath()` of `@playwright/test` exist, and that `/Applications/Google Chrome.app` exists on macOS; missing: exit 1 with `npx playwright install chromium firefox webkit` (or "install Google Chrome") in the message. Never downloads by itself. Before this step (added 2026-12-16), the script sets two variables from `uname` only (it unsets them first, so a caller cannot switch a check off), and prints one line for each project it leaves out:
   - Linux, CPU not x86_64: `WB_NO_CHROME=1` and `check-web: chrome project NOT RUN on <arch>: no Google Chrome build for this architecture; proven only on x86_64 Linux or macOS`.
   - Linux, any CPU (PM decision 2026-12-16): `WB_NO_WEBKIT=1` and `check-web: webkit project NOT RUN on Linux: Playwright's Linux WebKit drops Secure cookies on plain-http loopback (probe 2026-12-16); proven on macOS only (Safari: manual 5B)`.
   Step 8b then skips the left-out browsers. `summary.mjs` reads the same variables: with `WB_NO_CHROME`, 5A-63 is listed as NOT RUN and dropped from the expected ids; with `WB_NO_WEBKIT`, no criterion is dropped (chromium and firefox cover every `@engines` criterion) and the summary prints a webkit NOT RUN line. On macOS both projects stay mandatory.
   Note 2026-12-22 (PM "ok"): the Linux `WB_NO_WEBKIT` rule above is removed. `check-web.sh` only unsets `WB_NO_WEBKIT` and prints no webkit line; `ci-linux-setup.sh` installs WebKit; `summary.mjs` requires the `webkit` project on Linux (the variable stays as a switch that nothing sets). The Linux `WB_NO_CHROME` rule is unchanged.
9. `npm run check:mermaid` (5A-08).
10. `npm run test:e2e` (needs `WB_SERVER_BIN`, `WB_TEST_OWNER_DATABASE_URL`, `WB_TEST_APP_DATABASE_URL`; missing: exit 1 naming the variable, before Playwright starts).
11. `cargo test -q -p wb-acceptance --test w_e2e_scan -- --ignored` with `WB_E2E_DIR=$PWD/target/e2e` (5A-64; default target directory, already compiled by `cargo test --workspace`; this is the only cargo call of this script).
12. `node scripts/web/summary.mjs --vitest target/web/vitest.json --playwright target/e2e/report.json`.

An `EXIT` trap removes `target/e2e/seeds.txt` and `target/e2e/db.sql` whatever the outcome. Output dirs `target/web/` and `target/e2e/` are inside the git-ignored `target/`.

D-02 changes in `scripts/check.sh` (after WB-004 part A): (a) before the final `echo`, `step "web checks (WB-005)"` then `scripts/check-web.sh`; (b) in the 3C-09 summary, the awk test-name pattern also takes `t5a[0-9][0-9]` (prefix `t5a`, five characters as today), and the expected list gains `5A=t5a09`, `5A=t5a11` to `5A=t5a19` and `5A=t5a69` (group `5A`, printed as its own line); (c) an informational line "CI-04 (TS), CI-12 (JS), CI-15, licence check: shown by the web ==> lines". Nothing else in `scripts/check.sh` changes. When: after WB-004's 4B-20 run is green (`docs/specs/WB-004-tasks.md` section 7 rule 1), on top of WB-004's version of the file.

D-02 CI setup (`docs/specs/WB-004-tasks.md` section 7 rule 3 and section 6 item 6; after WB-004 part B is accepted; the pins `<PIN:...>` are read by D-02 from `https://nodejs.org/dist/v26.15.0/SHASUMS256.txt` and written into the files, never left as placeholders):
- `scripts/ci-linux-setup.sh` (WB-004 2.13): a new step between step 2 (Postgres packages) and step 3 (user `wb`), as root: download `node-v26.15.0-linux-x64.tar.xz` from `https://nodejs.org/dist/v26.15.0/` with `curl -fsSL`, check it with `sha256sum -c` against `<PIN:node-linux-x64>`, unpack into `/usr/local` (`tar -xJf ... --strip-components=1 -C /usr/local`), check `node --version` prints `v26.15.0`. A new step after step 4 (components as `wb`): `runuser -u wb -- npm ci --ignore-scripts --no-audit --no-fund`; then as root `npx playwright install-deps chromium firefox webkit` and `npx playwright install --with-deps chrome` (Google Chrome for the `@chrome` project; root, because it uses apt); then `runuser -u wb -- env HOME=/home/wb npx playwright install chromium firefox webkit` (the browser cache belongs to `wb`). Step 5 (`ci-linux-setup: done`) stays last. The `xz-utils` package joins the `apt-get install` line of step 2 if the image lacks it.
- `.github/workflows/ci.yml`, job `macos` (WB-004 2.12 table): in its one `run:` block, before `scripts/check.sh`: download `node-v26.15.0-darwin-arm64.tar.gz`, `shasum -a 256 -c` against `<PIN:node-darwin-arm64>`, unpack under `$RUNNER_TEMP/node`, `export PATH="$RUNNER_TEMP/node/bin:$PATH"`, then `npm ci --ignore-scripts --no-audit --no-fund` and `npx playwright install chromium firefox webkit`. Google Chrome on the `macos-26` image is assumed present (unverified; if absent, `npx playwright install chrome`). No new action, no `setup-node` (WB-004 4A-14: checkout is the only action).
- `scripts/check-web.sh` step 8b (D-01's file, D-02 may edit it in this task): on Linux the Chrome check is `/opt/google/chrome/chrome`, on macOS `/Applications/Google Chrome.app`.
- Then D-02 (or the EM) reruns `scripts/stack-check.sh linux` (4B-20) on the tree with the web steps; the result is recorded in WB-004's 4B-20 row and in section 3.1 here.

Optional, devops' call: run step 1 of `check-web.sh` early (a `--node-only` mode would be an option, so the script would no longer take "no options"; if chosen, the 5A-09 test runs that mode too) so a missing Node fails before the cargo steps.

### 2.3 Static serving in `wb-server` (B-01; ADR-0024)

No change to `ROUTES`, `crates/wb-server/openapi.json`, `planned-routes.txt`, `mounts.rs`, `check_mounted` or `docs/p0/contracts/freeze.json`. No new crate, no new feature of an existing crate (tokio stays without `fs`; reads use `std::fs` at start only).

Configuration (`config.rs`): `pub web_dir: Option<PathBuf>` in `Config`, from `WB_WEB_DIR`: unset means `None`; empty or not absolute is `ConfigError { var: "WB_WEB_DIR", reason: "must be an absolute path to the web build (or unset)" }`. No file access in `Config::from_env` (it stays pure; `admin create` also calls it).

Module `crates/wb-server/src/api/web.rs` (CI-02: `axum` only under `api/`):

```rust
pub struct WebRoot { /* index: axum::body::Bytes, assets: BTreeMap<String, Asset> */ }
pub struct Asset { /* body: axum::body::Bytes, content_type: &'static str, immutable: bool */ }
impl WebRoot {
    /// Reads index.html and assets/* once. Every refusal text starts with "WB_WEB_DIR: ".
    pub fn load(dir: &Path) -> Result<WebRoot, String>;
}
/// The router fallback (replaces `not_found` in `router::build`).
pub async fn fallback(State(state): State<AppState>, req: Request) -> Response;
```

`WebRoot::load` refusals (5A-19; each names `WB_WEB_DIR` and a fixed reason; the file name may be named, it is not a secret): the directory does not exist; `index.html` missing or not a regular file; `assets/` exists and holds a symlink, a subdirectory or a name outside `^[A-Za-z0-9][A-Za-z0-9_.-]{0,199}$` or containing `..`; an extension outside the table below; `index.html` over 1 MiB; all assets together over 64 MiB or more than 2000 files. `assets/` absent means no assets. Symlinks are never followed (`symlink_metadata`).

Content types (by extension, lower case): `js` `text/javascript; charset=utf-8`; `css` `text/css; charset=utf-8`; `woff2` `font/woff2`; `woff` `font/woff`; `svg` `image/svg+xml`; `png` `image/png`; `ico` `image/x-icon`; `txt` `text/plain; charset=utf-8`. `index.html` is `text/html; charset=utf-8`. Anything else, including `map`, refuses the start.

Hashed name (for caching; corrected 2026-12-16 from F-01's real Vite 8.4.2 output). Vite 8 (Rolldown) writes `<name>-<hash>.<ext>` where `<hash>` is exactly 8 characters of `[A-Za-z0-9_-]`, so the hash itself may contain `-` or `_`; "the part after the last `-`" is therefore wrong. The rule, on the file name inside `assets/`:
1. Split at the **first** `.`: `stem` before it, `ext` after it. `ext` must be non-empty and only `[A-Za-z0-9.]`.
2. `stem` is hashed iff its length is at least 10, its **last 8 characters** are all in `[A-Za-z0-9_-]`, and the character just before those 8 is `-`.
In regex terms: `^.+-[A-Za-z0-9_-]{8}\.[A-Za-z0-9.]+$` with the `.` before the extension being the first `.` of the name (hand-written, no `regex` crate).

Unit-test rows (B-01, in `web.rs`):

| File name | Hashed | Why |
|---|---|---|
| `index-AbCd1234.js` | yes | last 8 of `index-AbCd1234` are `AbCd1234`, preceded by `-` |
| `index-Ab_d-234.css` | yes | `-` and `_` inside the hash |
| `inter-latin-wght-normal-B-_oQOMI.woff2` | yes | last 8 of the stem are `B-_oQOMI`, preceded by `-`; the old rule would have read `_oQOMI` (6 characters) and said no |
| `inter-latin-ext-wght-normal-x9Y-_a0B.woff2` | yes | one of the seven Inter subsets |
| `inter-ofl.txt` | no | stem `inter-ofl` has 9 characters |
| `app.js` | no | no `-` before 8 characters |
| `index-AbCd123.js` | no | 7 characters |
| `index-AbCd1234` | no | no extension |

Real names from F-01's build: `assets/index-<8>.js`, `assets/index-<8>.css`, `assets/inter-{cyrillic-ext,cyrillic,greek-ext,greek,latin-ext,latin,vietnamese}-wght-normal-<8>.woff2`, and `assets/inter-ofl.txt` (from `public/`, unhashed). An unmatched name gets `no-cache`: the safe failure. Known ceiling: an unhashed name whose stem ends in `-` plus 8 such characters (for example `my-long-filename.js`) would get the year-long `immutable` header; no file of the build has that shape today, and `public/` holds only `inter-ofl.txt`. Both name patterns are hand-written character checks (no `regex` crate; `bytes` is not a `wb-server` dependency, so `Bytes` is the `axum::body` re-export).

`fallback` decision, in order:
1. `state.web` is `None`: `ApiError::not_found()` (today's answer; 5A-18).
2. Method other than GET and HEAD: `ApiError::not_found()`.
3. Path (`uri.path()`, raw, never decoded) is `/api` or starts with `/api/`: `ApiError::not_found()` (5A-15; planned API routes keep their JSON 404, 3B-27).
4. Path starts with `/assets/`: the rest must match the asset-name pattern and be a key of the map; else `ApiError::not_found()` (5A-15, 5A-17: `..`, `%2e%2e`, `..%2f` never match, and no lookup reaches the disk).
5. Anything else: `index.html` (5A-11).

HEAD answers as GET; hyper drops the body. B-01 proves it with one test.

Headers on every static answer (steps 4 and 5; 5A-12, 5A-13):

```
Content-Security-Policy: default-src 'self'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'
X-Content-Type-Options: nosniff
Referrer-Policy: no-referrer
Cache-Control: no-cache                                   (index.html; an asset without a hash)
Cache-Control: public, max-age=31536000, immutable        (an asset with a hash)
Content-Type: as the table above
```

API answers and JSON 404s get none of these, with one exception (M-1, PM approval 2026-12-16): an outermost layer in `router::build` adds `Cache-Control: no-store` to every answer that has no `Cache-Control` yet (JSON 200, 401, 404, 421, every method); static answers set their own value first and keep it. No route, `openapi.json` or C5 change. Proved by 5A-69 (Q-03, `w_static.rs`) and B-01's router unit tests. The CSP string is one constant in `web.rs`, byte-equal to `docs/p0/08` §11.

Wiring:
- `state.rs`: `pub web: Option<Arc<WebRoot>>` in `AppState`; `AppState::new` sets `None`; `pub fn with_web(self, web: WebRoot) -> AppState`. `state::testing` is unchanged (tests that need a web root call `with_web`).
- `router.rs`: `.fallback(web::fallback)` instead of `.fallback(not_found)`; `method_not_allowed_fallback(not_found)` unchanged. The session `route_layer` does not run for the router fallback (axum 0.8.9); B-01 proves it with a unit test (a static request without a cookie answers 200, and `GET /api/v1/users` without a cookie still answers 401).
- `serve.rs`: first step of `run`, before `open_database` and before bind: `config.web_dir` set, so `WebRoot::load`, error becomes `ServeError` (exit 1, 5A-19). The startup line is unchanged.
- `api/mod.rs`: `pub mod web;`.

Access log and metrics: a static request has no `MatchedPath`, so `route` is `<unmatched>` (ADR-0024 point 5); unchanged code.

Unit tests (B-01, in `web.rs` and `router.rs`): the decision table per case; name pattern; content types; hashed-name rule; each `load` refusal on a temp directory (`std::env::temp_dir()`); `/api/v1/nodes` (a planned route) gives the JSON 404 with a web root set; `HEAD /` has the headers and an empty body; the 421 of a bad `Host` on `/` and on `/assets/x.js` (layer 3 wraps the fallback).

### 2.4 API layer, session, errors, message catalogue (F-03)

Files: `apps/web/src/api/schema.d.ts` (generated by `npm run gen:api`, never edited by hand), `apps/web/src/api/client.ts`, `apps/web/src/api/errors.ts`, `apps/web/src/messages.ts`, `apps/web/src/session.ts`, `apps/web/src/routing/next.ts`.

`client.ts`: one `openapi-fetch` client typed by `paths` of `schema.d.ts`, `baseUrl` `""` (same origin), `credentials: "same-origin"`. JSON bodies only through the client; no `fetch` elsewhere in `apps/web/src` (the code-reviewer greps). A failed answer becomes:

```ts
export class ApiFailure extends Error {
  readonly status: number;            // HTTP status
  readonly code: string | null;       // ErrorBody.code, null when the body is not the error shape
  readonly field: string | null;      // ErrorBody.field
  readonly requestId: string | null;  // X-Request-Id header
  readonly retryAfter: number | null; // Retry-After header, seconds, on 429
}
```

A client middleware sees every 401 on any route other than `POST /api/v1/auth/login`: it calls `queryClient.clear()` and navigates to `/login?next=<current path and search>`, with router state `{ ended: true }` only when `["me"]` held a user before that 401 (5A-27). A visitor with no session, whose first `GET /api/v1/me` answers 401, sees the plain login page without the "session ended" text (5A-24). Login's own 401 is a form error.

`errors.ts`: `export function errorText(f: ApiFailure): string` (5A-04). Known codes map to `messages.errors[code]`; `rate.limited` uses `messages.errors.rateLimited(seconds)` with `retryAfter` (5A-22); `internal.error`, an unknown code and a non-error body give `messages.errors.generic(requestId)`, which contains the request id when there is one (5A-04, 5A-44). The table covers exactly the DEP-6 codes: `input.invalid`, `auth.unauthenticated`, `auth.forbidden`, `request.origin_mismatch`, `not_found`, `conflict.duplicate`, `conflict.last_admin`, `conflict.concurrent_change`, `conflict.user_disabled`, `request.too_large`, `request.unsupported_media_type`, `request.misdirected`, `rate.limited`, `internal.error`, `service.not_ready`. Server messages are never shown as is.

`messages.ts` (PM-9 (a)): `export const messages = { ... } as const`, English, one object; parameterised texts are functions. QA imports it in e2e, so these keys are the contract (the texts are F-03's):

```
app.name
login.title, login.email, login.password, login.submit, login.failed, login.sessionEnded
header.signOut, header.signedInAs(name)
login.signOutFailed, login.signOutAgain   (texts fixed by 5A-70, M-2)
nav.organizations, nav.users
org.listTitle, org.new, org.emptyAdmin, org.emptyMember, org.workspacesTab, org.membersTab
ws.listTitle, ws.new, ws.empty, ws.projectsTab, ws.membersTab
project.listTitle, project.new, project.empty, project.detailsTitle, project.membersTab
members.listTitle, members.add, members.empty, members.role, members.user, members.remove,
members.removeConfirmTitle, members.removeConfirm(name), members.cancel, members.confirm, members.pickerTitle
users.title, users.new, users.empty
field.slug, field.name, field.description, field.repoUrl, field.email, field.displayName, field.password, field.role
state.loading, state.retry, state.loadMore, state.notFound, state.notAllowed
done.created(kind, name), done.memberSet(name, role), done.memberRemoved(name)
form.submit, form.cancel
errors.<each DEP-6 code as a key>, errors.rateLimited(seconds), errors.generic(requestId)
role.admin, role.maintainer, role.operator, role.viewer
```

`next.ts`: `export function safeNext(raw: string | null): string` (5A-26). Returns `raw` only when it starts with `/`, its second character is not `/` or `\`, it contains no `\` and no control character, and `new URL(raw, location.origin).origin === location.origin`; else `/`. F-03 unit-tests it (`next.test.ts`).

`session.ts`: `useMe()` is the TanStack Query `["me"]` of `GET /api/v1/me`. `signIn(email, password)`: `POST /api/v1/auth/login`, then `queryClient.clear()`, set `["me"]` to the answer, navigate to `safeNext(next)` with `replace`. `signOut()` (amended 2026-12-16, M-2): `POST /api/v1/auth/logout`, then on every outcome `queryClient.clear()` and navigate to `/login` with `replace`. On 2xx or 401 the login page shows no alert (5A-28 to 5A-30). On any other status or a network failure, the login page receives router state `{ signOutFailed: true }` and shows one `role="alert"` with `messages.login.signOutFailed` ("Sign-out did not reach the server. Your session may still be active. Try signing out again.") and a button `messages.login.signOutAgain` ("Sign out again") that sends the logout request again (one at a time); on 2xx or 401 the alert goes and the history state is cleared, otherwise it stays (5A-70). The 401 middleware of 2.4 does not run for the logout request (its 401 is a success here). Query keys always include the parent id (`["workspaces", orgId]`, `["members", scope, id]`). The password lives only in the form's local state until submit; never in the URL, storage, the query cache or a log (5A-31). `pageshow` with `persisted` reloads the page (bfcache, 5A-29).

### 2.5 Screens, client routes, API calls, states (F-03, F-04, F-05)

Client routes (`apps/web/src/app.tsx`, F-03; every route except `/login` sits under a session guard: while `["me"]` loads, the loading state; on 401, the login page with `next`):

| Route | Component (file, task) | API calls | Shown only when |
|---|---|---|---|
| `/login` | `LoginPage` (`pages/login.tsx`, F-03) | `POST /api/v1/auth/login` | - |
| `/` | `OrganizationsPage` (`pages/organizations.tsx`, F-04) | `GET /api/v1/organizations`; `POST /api/v1/organizations` | "New organization": `me.isInstallationAdmin` |
| `/organizations/:orgId` and `/organizations/:orgId/members` | `OrganizationPage({ tab })` (`pages/organization.tsx`, F-04) | name: walk `GET /api/v1/organizations` (DEP-4); `GET /api/v1/organizations/{orgId}/workspaces`; `POST` same; members tab: `MembersTab` | - |
| `/organizations/:orgId/workspaces/:wsId` and `.../members` | `WorkspacePage({ tab })` (`pages/workspace.tsx`, F-04) | names: walk organizations and `GET .../organizations/{orgId}/workspaces`; `GET /api/v1/workspaces/{wsId}/projects`; `POST` same | - |
| `/projects/:projectId` and `/projects/:projectId/members` | `ProjectPage({ tab })` (`pages/project.tsx`, F-04) | `GET /api/v1/projects/{projectId}`; breadcrumb names by the walks (an id when not listable) | - |
| `/users` | `UsersPage` (`pages/users.tsx`, F-05) | `GET /api/v1/users`; `POST /api/v1/users` | link: `me.isInstallationAdmin`; the page itself handles 403 as "not allowed" (5A-67) |
| `*` | `NotFoundPage` (`pages/not-found.tsx`, F-03) | - | - |

`MembersTab({ scope, scopeId })` (`pages/members.tsx`, F-05; `scope` is `"organizations" | "workspaces" | "projects"`): `GET /api/v1/{scope}/{id}/members`; row role change `PUT /api/v1/{scope}/{id}/members/{userId}` `{ role }`; Remove opens a confirm dialog naming the user, confirm sends `DELETE` (cancel sends nothing, 5A-49); "Add member" only when `me.isInstallationAdmin` (PM-11 (a)): a picker fed by `GET /api/v1/users` (paged, "Load more"), a role select, then `PUT`.

F-03 creates every page file of the table with a placeholder export of the named component and the props shown; F-04 and F-05 replace the bodies and never edit `app.tsx`. Create forms send only the fields of `CreateOrganizationRequest`, `CreateWorkspaceRequest`, `CreateProjectRequest`, `CreateUserRequest`; an empty optional field (`description`, `repoUrl`) is left out, not sent as `""`. No client-side length or pattern rule (5A-35); field errors come from `ErrorBody.field`.

Shared components in `apps/web/src/components/` (F-03, used by F-04 and F-05):
- `ListRegion` (`list-region.tsx`): `<section aria-labelledby>` with an `h2` from the catalogue; props `{ title, query (TanStack infinite query of a page type), empty: string, renderRows }`. Four states in one region: loading `role="status"` with `messages.state.loading`; empty text naming the next action; error `role="alert"` with `errorText` and a Retry button (5A-53, 5A-68); data rows plus "Load more" while `nextCursor` is present. Every page request uses `limit=50` and the `cursor` of the previous answer (5A-41). 404 and 403 from the list request render `NotFoundState` and `NotAllowedState` instead (5A-39, 5A-40, 5A-67).
- `CreateDialog` (`create-dialog.tsx`): a modal form opened by a button; submit is disabled while pending and a second activation sends nothing (5A-23); a 400 or 409 with `field` sets `aria-invalid` and the described-by message on that field and focuses the first invalid field (5A-35, 5A-36); a 403 shows one `role="alert"` with `messages.errors["auth.forbidden"]` (5A-37); success closes the dialog, writes `messages.done.created` into the live region (5A-58), refetches the list; Escape closes and returns focus to the opener (5A-56).
- `LiveRegion` (`live-region.tsx`): one persistent `aria-live="polite"` region in the layout; `announce(text)`.
- `NotFoundState`, `NotAllowedState` (`states.tsx`): same text for "does not exist" and "no access" (5A-39).

Page rules: exactly one `h1` per page and `document.title` containing the page name (5A-57); no horizontal scroll at 320 px, long names wrap (`break-words`, `min-w-0`) and the full name is the accessible name (5A-42); user text is always rendered as text, never as HTML (5A-43).

### 2.6 Design system exports (F-02; PM-15 (b))

`packages/ui/src/index.ts` exports, each built on React Aria Components, styled with Tailwind v4 semantic tokens from `packages/ui/src/styles.css`, no raw hex outside that file: `Button` (`variant?: "primary" | "secondary" | "danger"`, RAC `ButtonProps`), `TextField` (`label`, `type?`, `autoComplete?`, `description?`, `errorMessage?`, `isInvalid?`, RAC `TextFieldProps`), `Select` (`label`, `items: { id: string; label: string }[]`, `selectedKey`, `onSelectionChange`), `Modal` and `Dialog` (title required), `ConfirmDialog` (`title`, `children`, `confirmLabel`, `onConfirm`, `variant`), `Table`, `Column`, `Row`, `Cell`, `TableHeader`, `TableBody` (RAC re-exports with styling), `Alert` (`role="alert"`), `Status` (`role="status"`), `PageHeader` (renders the one `h1`), `Breadcrumbs`, `Breadcrumb`, `TabLinks` (navigation links styled as tabs, `aria-current`), `Spinner` (decorative, `aria-hidden`). `styles.css` starts with these lines, in this order (R-01: Tailwind's default scan starts at the build's working directory and skips `node_modules`, where the workspace link of `packages/ui` resolves, so the sources are named explicitly; `@source` paths are relative to the stylesheet):

```css
@import "tailwindcss" source(none);
@source "./";
@source "../../../apps/web/src";
@import "@fontsource-variable/inter";
```

then the tokens of the `ui-screen` list as CSS variables with light and dark values, `color-scheme: light dark`, the font token `--font-sans: "Inter Variable", ui-sans-serif, system-ui, sans-serif` (the fontsource family is `"Inter Variable"`, not `"Inter"`; seven woff2 subsets, `font-display: swap`, weights 100 to 900), and the pressable rule of 2.1 (`@layer { [data-react-aria-pressable] { touch-action: pan-x pan-y pinch-zoom; } }`). F-02 also writes `packages/ui/src/pressable-style.test.ts` (2.1). Whether the order of `@import` and `@source` lines must differ for Tailwind 4.3.5 is F-02's to prove by the build check of 2.1 (classes used only in `packages/ui/src` and only in `apps/web/src` both appear in the built CSS). `packages/ui/PROVENANCE.md`: "Not copied from Test Bench (WB-005 PM-15 (b), 2026-12-16)"; carried over: the stack and the token approach. `apps/web/public/assets/inter-ofl.txt`: the OFL text of the shipped font, copied from `node_modules/@fontsource-variable/inter/LICENSE` (licence obligation; PM-14 exception scope `dist`).

### 2.7 E2E launcher (Q-02; T-W12 (a))

Files: `apps/web/e2e/playwright.config.ts`, `apps/web/e2e/global-setup.ts`, `apps/web/e2e/global-teardown.ts`, `apps/web/e2e/support/api.ts`, `apps/web/e2e/support/fixtures.ts`.

Inputs (environment; any missing fails `globalSetup` with the variable named and, for the binary, the build command `cargo build -p wb-server --features failpoints --target-dir target/wb-acceptance`): `WB_SERVER_BIN`, `WB_TEST_OWNER_DATABASE_URL`, `WB_TEST_APP_DATABASE_URL`; `WB_PG_BIN` defaults to `/opt/homebrew/opt/postgresql@17/bin` as in `scripts/pg-test-cluster.sh`. The launcher never runs cargo, never runs alongside `cargo test`, never touches port 5432 (it refuses an owner URL whose port is 5432) and never migrates the base database `wb_owner` (a `wb-server` unit test relies on it having no schema).

`globalSetup`:
1. Database: with `$WB_PG_BIN/psql` and the owner URL, drop any leftover `wb_e2e_%` database (`DROP DATABASE ... WITH (FORCE)`), then `CREATE DATABASE wb_e2e_<pid> OWNER wb_owner`, as `TestDb::create` does (`crates/wb-store/tests/common/mod.rs`, `create_gated`: the owner role creates, no extra grant; migration 0001 grants `wb_app`). Derive the owner and app URLs by replacing the database name in each base URL, and refuse a host other than `127.0.0.1` or `localhost`. The launcher does not take the cluster gate (`pg_advisory_lock_shared`) of `TestDb`: it never runs while `cargo test` runs (`check-web.sh` order), so the exclusive store tests never see its database. Run `$WB_SERVER_BIN migrate` with `WB_MIGRATION_DATABASE_URL` = owner URL.
2. Admin: generate a password (24 random bytes, base64url); `$WB_SERVER_BIN admin create --email admin@e2e.test --display-name "E2E Admin"` with `WB_DATABASE_URL` = app URL, password on stdin.
3. Two servers, each on a free loopback port picked by binding port 0 and closing it, `WB_HTTP_ADDR=127.0.0.1:<port>`, `WB_PUBLIC_URL=http://127.0.0.1:<port>`, `WB_DATABASE_URL` = app URL, `WB_WEB_DIR=<repo>/apps/web/dist`, `WB_LOG_FORMAT=json`, stdout and stderr to `target/e2e/logs/<name>/`:
   - `main`: `WB_LOGIN_FAIL_LIMIT=1000000`, `WB_LOGIN_ADDR_PER_MINUTE=1000000`.
   - `throttle`: `WB_LOGIN_FAIL_LIMIT=2`, `WB_LOGIN_ADDR_PER_MINUTE=1000000` (5A-22 only).
   Wait for `GET /healthz` (with `Host: 127.0.0.1:<port>`) on each. No `WB_FAILPOINTS` (5A-44 is stubbed). One server serves both host forms: the Host and Origin rules accept `127.0.0.1:<port>` and `localhost:<port>` (5A-62, 5A-63 need no third server).
4. Export to the workers through `process.env`: `WB_E2E_URL`, `WB_E2E_THROTTLE_URL`, `WB_E2E_ADMIN_EMAIL`, `WB_E2E_ADMIN_PASSWORD`, `WB_E2E_SEEDS` (path `target/e2e/seeds.txt`, created mode 600, first line the admin password). Nothing else is written to disk. These values exist only inside tests and fixtures (worker side): `playwright.config.ts` is evaluated before `globalSetup` runs, so the config never reads them (R-01 finding 5).

`globalTeardown`: SIGTERM both servers and wait; `$WB_PG_BIN/pg_dump --data-only` of the e2e database into `target/e2e/db.sql` (mode 600); drop the database.

`support/api.ts`: an API helper on Playwright's `request.newContext({ baseURL, extraHTTPHeaders: { Origin: baseURL } })`; creates users (`POST /users` as the admin), organizations, workspaces, projects and memberships; every password it generates and every `wb_session` value it sees is appended to the seeds file. `support/fixtures.ts` exports `test` and `expect`, and every spec imports them from there, never from `@playwright/test`. `test` = `base.extend` with: the built-in option `baseURL` overridden as a fixture that reads `process.env.WB_E2E_URL` at test time and fails naming the variable when it is empty; `throttleURL` (from `WB_E2E_THROTTLE_URL`, used only by 5A-22); `hostURL(form: "127.0.0.1" | "localhost")`, the same server with the other host form (5A-62, 5A-63); `admin` (email and password); a `seed(value)` fixture (append to the seeds file) and a `signedIn(page, user)` helper that logs in through the page and records the cookie value from `context.cookies()`. Q-02's smoke run proves that `page.goto("/")` reaches the server through this fixture in all four projects; if the fixture override does not take, the fallback is a `setup` project that starts the servers and every other project `dependencies: ["setup"]`, with the URLs read the same way. Every name, slug and email carries a per-test random suffix (organization slugs are unique per installation); a test that counts rows uses a user created for that test.

`playwright.config.ts`: `testDir: "."`; `outputDir: "../../../target/e2e/results"`; reporters `list` and `json` to `target/e2e/report.json`; `use: { trace: "off", video: "off", screenshot: "off", bypassCSP: false }` (no `baseURL` here: it comes from the fixture); `retries: 0`; projects: `chromium` (every test except `@chrome` and `@axe`), `firefox` and `webkit` (`grep: /@engines/`), `chrome` (`channel: "chrome"`, `grep: /@chrome/`). Tags: `@engines` on 5A-28, 5A-34, 5A-62 and one 5A-61 case (2.1); `@chrome` on 5A-63.

Projects per platform (PM decision 2026-12-16, after the WebKit probe; spec engine note under 5A-62):
- macOS: `chromium`, `firefox`, `webkit`, `chrome`.
- Linux x86_64: `chromium`, `firefox`, `chrome`; `webkit` NOT RUN.
- Linux other CPUs (arm64): `chromium`, `firefox`; `webkit` and `chrome` NOT RUN.
- Note 2026-12-22 (PM "ok"): `webkit` runs on Linux (x86_64 and arm64) again; read the two Linux lines above without "`webkit` NOT RUN". Hosted run 51001933837: WebKit on Linux x86_64, 8/8. The arm64 Linux run is not yet proven here.
- Reason for `webkit` (2026-12-16): Playwright's Linux WebKit 27.2 (WebKitGTK) discards `Secure` cookies on plain-http `127.0.0.1` and `localhost`, so no signed-in flow can run; the product keeps the `Secure` cookie. Reason for `chrome`: no Google Chrome build for Linux arm64. (Since 2026-12-22, WB-003 amendment D-3: over http on loopback the cookie has no `Secure`.)
- The config leaves a project out only when `scripts/check-web.sh` sets the matching variable (`WB_NO_CHROME`, `WB_NO_WEBKIT`); the script sets each from `uname`, never from the caller. A left-out project is never counted as a pass: `summary.mjs` counts a criterion as covered when it has at least one passing test and no failing test for that id, and every required project passed at least one test (required: `chromium`, `firefox`, plus `webkit` and `chrome` unless left out; a required project with no passing test fails the gate and is named); the NOT RUN line names what was skipped.

Accessibility checker under the CSP (R-01 Q15: `@axe-core/playwright` injects axe with `page.evaluate`, never `addScriptTag`; whether the CSP blocks it is unverified). Tags for 5A-54: `wcag2a`, `wcag2aa`, `wcag21a`, `wcag21aa`, `wcag22aa` (there is no `wcag22a`). Probe: the first test of `a11y.spec.ts` is `5A-54 probe: axe runs under the CSP`, in the `chromium` project with `bypassCSP: false`; it runs `new AxeBuilder({ page }).analyze()` on the login page and asserts that it returns results and that no `securitypolicyviolation` was recorded. If the probe fails at W3b, Q-04 applies the fallback and records it in section 3.1: the 5A-54 tests get the tag `@axe`, a fifth project `axe` (`grep: /@axe/`, `use: { bypassCSP: true }`) runs only them, and the probe is removed. 5A-61 never runs in that project, so the CSP proof is unaffected. Test titles start with the criterion id (`5A-28 sign-out shows the login page @engines`). No hard-coded sleeps.

Discovery cases (5A-62, 5A-63): a case that fails is a finding, not a flake. QA records it in section 7 and the EM reports it (PM-13 (a)); the case is then annotated `test.fail(<condition>, "ĐX-58 finding <date>")`, so the run stays green and turns red if the browser changes behaviour.

### 2.8 Rust test names (Q-03)

`crates/wb-acceptance/tests/w_static.rs`: tests `t5a11_*` to `t5a19_*` on the fixture directory `crates/wb-acceptance/tests/fixtures/web/` (`index.html` with a marker text, `assets/app-AbCd1234.js`, `assets/readme.txt`), started through `support::Server` with `ServerOpts.env` holding `WB_WEB_DIR` (no harness change). 5A-16: `t5a16_*` repeats the 401 sweep of mounted session routes and the 404 sweep of planned routes of `b_routes.rs` with `WB_WEB_DIR` set (the rows come from the committed `openapi.json`, as there), and the original `t3b24`, `t3b26`, `t3b27` stay unchanged. 5A-19 uses a temp directory without `index.html`, and a path that does not exist; it runs `serve` the way `t3a01` and `t3a02` of `a_startup.rs` run a refused start (non-zero exit, no `kind: startup` line), not through `Server::start`, which waits for `/healthz`. 5A-69 (added 2026-12-16, M-1): `t5a69_*`, one parameterised test in `w_static.rs`: `GET /healthz` (200), `GET /api/v1/me` without a cookie (401), `GET /api/v1/does-not-exist` (404), `GET /` with a bad `Host` (421) and `POST /api/v1/auth/login` with a wrong password (401, a POST) each carry exactly one `Cache-Control` value, `no-store`; `GET /` carries `no-cache`; `GET /assets/app-AbCd1234.js` carries `public, max-age=31536000, immutable` (the fixture name matches the hashed rule of 2.3).

`crates/wb-acceptance/tests/w_node_check.rs`: `t5a09_*` runs `bash scripts/check-web.sh` with an environment of only `PATH=/usr/bin:/bin`, `HOME=<temp>`, `NVM_DIR=<temp>/nvm` (no node anywhere): exit non-zero, stderr names `.nvmrc`; a second case puts a fake `node` that prints `v0.0.1` first on `PATH`: exit non-zero with the same message. It needs no Node.

`crates/wb-acceptance/tests/w_e2e_scan.rs`: `#[ignore]` test `t5a64_*` (run only by `check-web.sh` step 11). Reads `WB_E2E_DIR` (missing: fail). Seeds from `seeds.txt` into `support::scan::Seeds`; scans every file under `WB_E2E_DIR` except `seeds.txt` (logs, `results/`, `report.json`) with `support::scan::scan_dir`, and `db.sql` with `scan_dump` (all encodings of WB-003 2.17; no `Server` needed); a found seed fails naming the place. Second case: copies one log file to a temp directory, appends a seed, and asserts the scan names it.

### 2.9 W0 questions for the tech-researcher (R-01)

Answered 2026-12-16 (tech-researcher report, WebFetch of registry, GitHub and docs pages; the researcher ran no command). Answers per question, as folded into the contracts above:

| Q | Answer | Folded into | Confidence |
|---|---|---|---|
| 1 | Node 26 LTS since 2026-10-28 (to 2029-04-30); newest 26.15.0 (2026-12-07, security). 20.20.2 end of life and fails engines; 22.12.0 fails eslint 10 and react-router 8; 26.8.1 passes but lacks three security releases | 2.1 Node; N-1 | H |
| 2 | Pin table of 2.1. Outside PM-7 (a): `lightningcss` and its platform packages MPL-2.0 (through Vite 8 itself), `axe-core` and `@axe-core/playwright` MPL-2.0, `elkjs` `EPL-2.0 OR GPL-3.0-or-later` (through `mermaid`), `@fontsource-variable/inter` OFL-1.1, `minimatch` 11 and `@isaacs/nonrecursive-glob-match` BlueOak-1.0.0, `robust-predicates` Unlicense, `caniuse-lite` CC-BY-4.0, `argparse` 2 Python-2.0 (L), `tslib` 0BSD probably absent (L); `dompurify` `(MPL-2.0 OR Apache-2.0)` passes | 2.1, 2.2, L-1, L-2 | H (licences), M (paths and dev scope) |
| 3 | `license` is copied from each package's `package.json`; missing when the package has none; legacy object form not documented. Flags: `dev`, `optional`, `devOptional`, `hasInstallScript`, `link`, `inBundle`; no `peer` | 2.2 parser | M, H for flags |
| 4 | Vite 8 builds with Rolldown: no `esbuild` or `rollup` in the tree. Native code comes from optional platform packages (`@rolldown/binding-*`, `@tailwindcss/oxide-*`, `lightningcss-*`); no top-level install script; the platform packages' own scripts were not read | 2.1 Vite note; F-01 proves `npm ci --ignore-scripts && npm run build` | M |
| 5 | React Aria `usePress` injects `<style id="react-aria-pressable-style">` on mount (blocked by the CSP); `usePreventScroll` injects one on iOS WebKit only; React Aria sets styles through CSSOM (allowed). Vite options not verified under Vite 8 | 2.1 pressable guard and build check | H for the source, L for the guard in a browser |
| 6 | `dist/mermaid.min.js` and `dist/mermaid.esm.min.mjs` exist; global not confirmed; `parse` is async and throws on error. 33 blocks under `docs/p0` (10 flowchart, 19 sequence, 3 state, 1 er) | 2.2 `check-mermaid.mjs` | H, L for the global |
| 7 | 1.64.0 wants chromium 1248, headless shell 1248, firefox 1555, webkit 2370 (cached except Firefox); 1.66.0 wants 1259, 1586, 2405 (nothing cached). `channel: "chrome"` uses the installed Chrome. Env from `globalSetup` reaches tests only, not the config. JSON report shape `suites[].specs[].tests[]` with `status` = outcome. Old revisions: `npx playwright uninstall --all`, automatic garbage collection | 2.1, 2.7, section 9 | H, M for `test.fail` |
| 8 | Node API `openapiTS()` plus `astToString()`; determinism and 3.1 nullable not verified. `openapi-fetch`: no `Content-Type` without a body (`wb-server` accepts that), no `credentials` default, `onResponse` middleware sees the status, `response.headers` readable, `onError` not called for 4xx/5xx | 2.2, 2.4 | H, L for determinism |
| 9 | `test.projects`; `--outputFile.json` not documented, set `outputFile` in the config; shape `testResults[].assertionResults[]` | 2.1, 2.2 | H |
| 10 | Both MPL-2.0; tags `wcag2a`, `wcag2aa`, `wcag21a`, `wcag21aa`, `wcag22aa` | 2.7 | H |
| 11 | MDN: `Secure` cookies from `http://localhost` are accepted; nothing primary for `127.0.0.1` or per browser; secondary claims (Chrome excludes `127.0.0.1`, Safari historically refused, Safari 27 accepts) unverified. The tests decide | none (5A-62, 5A-63, 5B) | H for MDN, L for the rest |
| 12 | `@fontsource-variable/inter` 5.3.2: licence field OFL-1.1 only; family `"Inter Variable"`; seven woff2 subsets; `font-display: swap`; `./LICENSE` exported | 2.6 | H |
| 13 | `react-router` 8.5.4 (MIT, Node `>=22.22.0`, React `>=19.2.7`, `BrowserRouter` kept); `@tanstack/react-query` 5.108.7 (MIT) | 2.1 | H |
| 14 | Default scan skips `node_modules` and starts at the working directory; explicit `@source` lines needed | 2.6 | H for the rules, L for the plugin's module graph |
| 15 | axe injected by `page.evaluate`; CSP effect unverified | 2.7 probe and fallback | L |

The original questions follow. Each answer: exact version, publish date, licence string as the registry gives it, `engines`, whether it has an install script, source URL.
1. Node: support status today (2026-12-16) of the 22, 24 and 26 lines (nodejs.org release schedule); which installed version (22.12.0 or 26.8.1) to pin in `.nvmrc`, given the minimums of the pinned Vite, Playwright, TypeScript, ESLint and Vitest. Recommend one.
2. Pins and licences of every package of 2.1, and the transitive licences that fall outside the PM-7 (a) list (expected from memory, unverified: `lightningcss` MPL-2.0, `axe-core` MPL-2.0, Inter OFL-1.1, `caniuse-lite` CC-BY-4.0, `argparse` Python-2.0, 0BSD, BlueOak-1.0.0, `dompurify` `(MPL-2.0 OR Apache-2.0)`).
3. Does `package-lock.json` v3 carry a `license` string for every package entry? When is it missing or an object? Meaning of `dev`, `devOptional`, `optional`, `peer` flags.
4. Native binaries under `npm ci --ignore-scripts`: `esbuild`, `rollup`, `lightningcss`, `@tailwindcss/oxide` on macOS arm64 (optional platform packages): do Vite build and Tailwind work without install scripts?
5. CSP of `docs/p0/08` §11 against React Aria Components, Vite build output and Tailwind v4: any inline `<script>` or `<style>` element, `style` attribute set by markup (not CSSOM), `data:` font or script, `eval` or `new Function`. Which settings avoid them (`assetsInlineLimit`, `modulePreload.polyfill`).
6. `mermaid`: the browser bundle path in the package, whether `mermaid.parse` rejects syntax errors for the diagram types used under `docs/` (flowchart, sequence, state, er; count them), and the licence of its dependency tree.
7. Playwright: the browser revisions the pinned version wants (compare with the cache: `chromium-1248`, `chromium-1243`, `chromium_headless_shell-1248`, `-1243`, `webkit-2370`), download sizes of chromium, headless shell, firefox, webkit; `channel: "chrome"` with the installed Chrome; whether env vars set in `globalSetup` reach workers; the JSON reporter shape and the status of a `test.fail` that fails; how to remove old revisions.
8. `openapi-typescript`: OpenAPI 3.1 input with `type: ["string", "null"]`; the programmatic API and whether output is deterministic. `openapi-fetch`: `Content-Type` on a bodiless POST, default `credentials`, middleware for 401, reading response headers.
9. Vitest: the config key for projects in the pinned version; JSON reporter flag and shape.
10. `@axe-core/playwright` and `axe-core`: licences; tag names for WCAG 2.0, 2.1, 2.2 A and AA.
11. Official sources for Chrome, Firefox and Safari on a `Secure` cookie set over `http://localhost` and `http://127.0.0.1` (for the expectations of ĐX-58; the tests still decide).
12. `@fontsource-variable/inter`: licence fields (font OFL-1.1, CSS MIT?), which files Vite will emit, `font-display`.
13. React Router (library mode, `BrowserRouter`) and TanStack Query: versions, licences, React version they require.
14. Tailwind v4 source detection across the workspace: does `@tailwindcss/vite` in `apps/web` see the classes used in `packages/ui/src` (imported as TS source), or is an `@source` line needed in `packages/ui/src/styles.css`?
15. Does `@axe-core/playwright` run under the CSP of `docs/p0/08` §11 without `bypassCSP` (it injects a script)? If not, what is the least change (for example a separate axe-only Playwright project with `bypassCSP: true`, while 5A-61 keeps the CSP on)?

## 3. Tasks

**R-01 Pins and facts**
- Owner: tech-researcher. Tier: standard. securityReview: false.
- Files: none (report to the EM).
- Do: answer 2.9 with sources; flag any answer that changes a contract of section 2. The architect folds the answers into 2.1 and section 6 before W1.
- Covers: inputs for F-01, D-01, Q-02; PM-14 exception list (preliminary).
- Status: done 2026-12-16; folded into 2.1, 2.2, 2.3, 2.6, 2.7, 2.9, sections 5, 6, 9 and 10 by the solution-architect.

**F-01 JS toolchain skeleton**
- Owner: frontend-engineer. Tier: standard. securityReview: true (new dependencies, supply chain).
- Files: `.nvmrc`, `package.json`, `package-lock.json`, `tsconfig.base.json`, `eslint.config.js`, `.prettierrc.json`, `.prettierignore`, `vitest.config.ts`, `apps/web/package.json`, `apps/web/tsconfig.json`, `apps/web/vite.config.ts`, `apps/web/index.html`, `apps/web/README.md`, `apps/web/src/main.tsx` (placeholder), `packages/ui/package.json`, `packages/ui/tsconfig.json`, `packages/ui/src/index.ts` (placeholder).
- Do: 2.1 exactly, with the pin table (exact versions, no ranges in `package.json`; the Vite rule of the table). `npm install --ignore-scripts` once with the network to write the lockfile, under the Node of `.nvmrc`, then prove `npm ci --ignore-scripts`, `npm run build`, `npm run lint`, `npm run format:check`, `npm run typecheck` on the placeholder, and the Vite 8 build check (a) to (f) of 2.1. `apps/web/index.html` already carries the `<template id="react-aria-pressable-style">` element. Report: the lockfile's package count, every entry with `hasInstallScript`, every entry whose `license` is not a string, the licences outside PM-7 (a) with their `dev`, `optional`, `devOptional` flags and the path that pulls them (`npm ls <name>`), `npm ls esbuild rollup` (expected empty), the Vite version chosen and why, and `du -sh node_modules`. Any package outside the pin table that a peer requires: stop and report. `.nvmrc` is listed as devops-owned in `.claude/README.md` (R-10); it is here so the lockfile is made with the pinned Node; EM confirms (section 10).
- Covers: 5A-03 (config), 5A-05, 5A-06 (base).

**D-01 Web check scripts**
- Owner: devops-engineer. Tier: standard. securityReview: true (CI, supply chain).
- Files: `scripts/check-web.sh`, `scripts/web/check-api-types.mjs`, `scripts/web/check-licences.mjs`, `scripts/web/check-mermaid.mjs`, `scripts/web/summary.mjs`, `scripts/web/licence-policy.json`.
- Do: 2.2. `shellcheck`-clean if available (report skipped if not). Do not edit `scripts/check.sh` (D-02). The scripts run once F-01 is merged; until then D-01 proves them on a copy of F-01's working tree or waits.
- Covers: 5A-01, 5A-02, 5A-03, 5A-05 to 5A-09 (mechanisms), CI-04 TS, CI-12 JS, CI-15.

**F-02 Design system**
- Owner: frontend-engineer. Tier: standard. securityReview: false.
- Files: `packages/ui/src/index.ts`, `packages/ui/src/styles.css`, `packages/ui/src/*.tsx` (one file per component of 2.6), `packages/ui/src/pressable-style.test.ts`, `packages/ui/PROVENANCE.md`, `apps/web/public/assets/inter-ofl.txt`.
- Do: 2.6 and the pressable rule and tripwire test of 2.1; the `ui-screen` checklist items (labels, focus ring, contrast, 24 px targets); no inline `style` attribute in markup, no injected `<style>`; styles set from code go through React's `style` prop (CSSOM), never `setAttribute("style")` or `cssText`.
- Covers: base for 5A-54 to 5A-56, 5A-60, 5A-61.

**F-03 App shell, API layer, login, session**
- Owner: frontend-engineer. Tier: standard. securityReview: true (session handling, open redirect, client secrets).
- Files: `apps/web/src/main.tsx`, `apps/web/src/app.tsx`, `apps/web/src/messages.ts`, `apps/web/src/session.ts`, `apps/web/src/api/schema.d.ts`, `apps/web/src/api/client.ts`, `apps/web/src/api/errors.ts`, `apps/web/src/routing/next.ts`, `apps/web/src/routing/next.test.ts`, `apps/web/src/components/list-region.tsx`, `apps/web/src/components/create-dialog.tsx`, `apps/web/src/components/live-region.tsx`, `apps/web/src/components/states.tsx`, `apps/web/src/pages/login.tsx`, `apps/web/src/pages/not-found.tsx`, and placeholders of `apps/web/src/pages/organizations.tsx`, `organization.tsx`, `workspace.tsx`, `project.tsx`, `members.tsx`, `users.tsx`.
- Do: 2.4, 2.5 (routes, guard, shared components, layout with header and Sign out). Uses F-02's exports of 2.6 (same owner and wave: build F-02 first). Generate `schema.d.ts` with `npm run gen:api` (D-01) and commit it.
- Covers: 5A-20 to 5A-32, 5A-70, 5A-44, 5A-51 to 5A-53, 5A-56 to 5A-58, 5A-68 (mechanisms); 5A-26 also by its unit test.

**Q-01 Check self-tests and 5A-04**
- Owner: qa-engineer. Tier: standard. securityReview: false.
- Files: `scripts/web/tests/t5a01-api-types.test.ts`, `scripts/web/tests/t5a02-lint.test.ts`, `scripts/web/tests/t5a03-typecheck.test.ts`, `scripts/web/tests/t5a07-licences.test.ts`, `scripts/web/tests/t5a08-mermaid.test.ts`, `apps/web/src/api/errors.test.ts`.
- Do: each test copies what it mutates into a temp directory and runs the script or tool of 2.2 there (never edits the tree). 5A-01: three cases (field added, field removed, route added) plus the clean tree. 5A-02: five scratch files plus the clean tree; ESLint and Prettier run on the scratch file with the repository configs. 5A-03: a scratch file with an implicit `any` under a temp tsconfig that extends `apps/web/tsconfig.json`, and one that extends `packages/ui/tsconfig.json`; and `tsc --showConfig` of both real tsconfigs shows `strict: true`. 5A-07: a scratch lockfile with one added entry per case (GPL-3.0-only, AGPL-3.0-only, no licence, MPL-2.0 not excepted, an excepted `dev` package that is not `dev`) plus the real lockfile and policy. 5A-08: a scratch `docs/` copy with one broken block (names file and line) and the real `docs/` (exits 0; the test prints the block count). 5A-04: one case per DEP-6 code and one unknown code, comparing with `messages`.
- Covers: 5A-01 to 5A-04, 5A-07, 5A-08.

**Q-02 E2E launcher**
- Owner: qa-engineer. Tier: critical. securityReview: true (process spawning, database creation, secrets in the seeds file).
- Files: `apps/web/e2e/playwright.config.ts`, `apps/web/e2e/global-setup.ts`, `apps/web/e2e/global-teardown.ts`, `apps/web/e2e/support/api.ts`, `apps/web/e2e/support/fixtures.ts`.
- Do: 2.7. Prove it with one smoke spec kept in Q-04's `login.spec.ts` later (here: a temporary local run, not committed): `baseURL` through the fixture in the `chromium`, `firefox`, `webkit` and `chrome` projects, and a `test.fail` that fails shows `status: "expected"` in `report.json` (both R-01 items left unverified). Report which way works; apply the `setup`-project fallback of 2.7 if the fixture does not.
- Covers: base for 5A-20 to 5A-68.

**B-01 Static serving**
- Owner: backend-engineer. Tier: critical. securityReview: true (new public surface, path handling, CSP).
- Files: `crates/wb-server/src/api/web.rs` (new), `crates/wb-server/src/api/mod.rs` (one line), `crates/wb-server/src/api/router.rs`, `crates/wb-server/src/api/state.rs`, `crates/wb-server/src/api/serve.rs`, `crates/wb-server/src/config.rs`.
- Do: 2.3 with its unit tests. No change to `Cargo.toml`, `Cargo.lock`, `routes.rs`, `openapi.rs`, `openapi.json`, `mounts.rs`, `planned-routes.txt`. Run `cargo run -q -p wb-server -- openapi | diff -u crates/wb-server/openapi.json -` and the freeze test (`cargo test -p wb-acceptance --test freeze`) and report both unchanged. Starts after WB-004 part A is merged.
- Covers: 5A-11 to 5A-19 (code), 5A-12 and 5A-13 (headers), 5A-61 (server half).

**Q-03 Rust tests for the web part**
- Owner: qa-engineer. Tier: critical. securityReview: true (path traversal tests, seed scan).
- Files: `crates/wb-acceptance/tests/w_static.rs`, `crates/wb-acceptance/tests/w_node_check.rs`, `crates/wb-acceptance/tests/w_e2e_scan.rs`, `crates/wb-acceptance/tests/fixtures/web/index.html`, `crates/wb-acceptance/tests/fixtures/web/assets/app-AbCd1234.js`, `crates/wb-acceptance/tests/fixtures/web/assets/readme.txt`.
- Do: 2.8. One test per criterion, parameterised per case; `Server::finish()` at the end of every server test, as WB-003 2.17 requires. Written in parallel with B-01 against 2.3; run after B-01 is merged.
- Covers: 5A-09, 5A-11 to 5A-19, 5A-64, 5A-69.

**F-04 Tree pages**
- Owner: frontend-engineer. Tier: standard. securityReview: false.
- Files: `apps/web/src/pages/organizations.tsx`, `apps/web/src/pages/organization.tsx`, `apps/web/src/pages/workspace.tsx`, `apps/web/src/pages/project.tsx`, `apps/web/src/api/lookup.ts` (name walks of DEP-4).
- Do: 2.5 for these routes, with `ListRegion` and `CreateDialog` of F-03 and `MembersTab` of F-05 (same wave and owner; contract props in 2.5).
- Covers: 5A-33 to 5A-43, 5A-52, 5A-57 (pages), 5A-55 (organization create).

**F-05 Members tab and Users page**
- Owner: frontend-engineer. Tier: standard. securityReview: true (role-dependent controls, password field).
- Files: `apps/web/src/pages/members.tsx`, `apps/web/src/pages/users.tsx`.
- Do: 2.5 for `MembersTab` and `UsersPage`. Password field `type="password"`, `autocomplete="new-password"`, never prefilled, cleared after submit and never shown (5A-65, 5A-66).
- Covers: 5A-45 to 5A-50, 5A-65 to 5A-67, the members and users cases of 5A-23, 5A-38, 5A-41, 5A-51 to 5A-54, 5A-68.

**Q-04 E2E specs**
- Owner: qa-engineer. Tier: critical. securityReview: true (client anti-patterns, cookie discovery).
- Files: `apps/web/e2e/login.spec.ts` (5A-20 to 5A-32, 5A-70), `apps/web/e2e/tree.spec.ts` (5A-33 to 5A-44), `apps/web/e2e/members.spec.ts` (5A-45 to 5A-50), `apps/web/e2e/users.spec.ts` (5A-65 to 5A-67), `apps/web/e2e/states.spec.ts` (5A-51 to 5A-53, 5A-68), `apps/web/e2e/a11y.spec.ts` (5A-54 to 5A-61), `apps/web/e2e/cookie.spec.ts` (5A-62, 5A-63).
- Do: one test per criterion, parameterised per case, titles of 2.7; queries by role and label with texts from `messages.ts`; `page.route` only for the stubbed cases (5A-44, 5A-51, 5A-53, 5A-68); 5A-30 records page text with a `MutationObserver` from an init script; 5A-31 reads `localStorage`, `sessionStorage`, history and console; 5A-61 listens to `securitypolicyviolation` from an init script, with one case tagged `@engines` (2.1); 5A-54 starts with the axe probe of 2.7 and applies its fallback if needed; specs import `test` from `support/fixtures.ts`; 5A-62 asserts the signed-in header after `page.reload()`, never `Set-Cookie` or `page.request`; 5A-41 users case asserts all 120 seeded users appear once (the user list is installation-wide and other tests add users).
- Covers: 5A-20 to 5A-63, 5A-65 to 5A-68, 5A-70.

**D-02 `scripts/check.sh` integration and CI setup**
- Owner: devops-engineer. Tier: standard. securityReview: true (CI, downloads with pinned hashes).
- Files: `scripts/check.sh`, `scripts/ci-linux-setup.sh`, `.github/workflows/ci.yml` (job `macos` only), `scripts/check-web.sh` (step 8b only).
- Do: the D-02 paragraphs of 2.2 ("D-02 changes in `scripts/check.sh`" and "D-02 CI setup"). `scripts/check.sh` after WB-004's 4B-20 run is green (WB-004-tasks section 7 rule 1) and after B-01, Q-03 and W3 are merged; the CI setup after WB-004 part B is accepted (rule 3), then the 4B-20 rerun. Every existing step and the 3C-09 keys stay. `ci-linux-setup.sh` and `ci.yml` are WB-004's files until then; D-02 edits only the lines named in 2.2.
- Covers: 5A-10; the hosted runs of the web steps (WB-004 4B-20, part C).

**A-1 Fold into `docs/p0`**
- Owner: solution-architect. Tier: standard. securityReview: true (security sections).
- Files: `docs/p0/01-system-context-deployment.md` (§9.1: `WB_WEB_DIR`; §6.1: one line pointing to ADR-0024), `docs/p0/08-security-sandbox.md` (§11: the static header list of 2.3; §2: the static fallback is `public`, outside CI-08, ADR-0024 point 5), `docs/p0/02-component-module-boundary.md` (§6.4: tool chosen, ADR-0023), `docs/adr/0006-repo-layout-and-design-system-carryover.md` (status line only: point 5 answered by ADR-0023, point 2 by WB-005 PM-15 (b)). Added 2026-12-16 (review amendments): `docs/p0/08` §11 also gets the API `Cache-Control: no-store` line (M-1) and the HSTS line (a TLS front adds it); `docs/p0/08` §16 gets the loopback cookie limit and the FIFO ceiling of `WebRoot::load`; ADR-0024 gets point 4a (M-1) and the load notes (L-1); `docs/p0/00-gaps.md` gets "Duyệt lần 13". Done 2026-12-16; the CSP line of §11 is unchanged byte for byte.
- Do: after the WB-004 architect's edits to `docs/p0/01` and `docs/p0/08` are merged (the working tree holds uncommitted changes to 08 now). `docs/p0/10` (CI-15 tool line) and `docs/p0/00-gaps.md` are the WB-004 architect's files: the EM routes those two lines (section 10).
- Covers: documentation; no criterion.

## 4. Coverage

| Criterion | Built by | Proved by (file) |
|---|---|---|
| 5A-01 | D-01, F-03 (`schema.d.ts`) | Q-01 `t5a01-api-types.test.ts` |
| 5A-02 | F-01 (configs) | Q-01 `t5a02-lint.test.ts` |
| 5A-03 | F-01 | Q-01 `t5a03-typecheck.test.ts` |
| 5A-04 | F-03 `errors.ts` | Q-01 `apps/web/src/api/errors.test.ts` |
| 5A-05, 5A-06 | F-01, D-01 | `check-web.sh` steps 2 and 8 (`==>` lines) |
| 5A-07 | D-01; the EM writes the approved policy | Q-01 `t5a07-licences.test.ts`; step 6 on the real tree. Real-tree case green only when: after D-01 returns, the EM moves the L-1 ids into `allow` and the approved L-2 entries (`lightningcss`, `lightningcss-*`, `axe-core`, `@axe-core/playwright`, `elkjs`, `@fontsource-variable/inter`, and `khroma`, approved 2026-12-16) from `pending_pm` into `exceptions`, each with the PM reply in `approval` (section 10). Until then this case is the one expected red |
| 5A-08 | D-01 | Q-01 `t5a08-mermaid.test.ts`; step 9 on the real tree |
| 5A-09 | D-01 | Q-03 `w_node_check.rs` |
| 5A-10 | D-02 | the `scripts/check.sh` run itself (EM, W5) |
| 5A-11 to 5A-19 | B-01 | Q-03 `w_static.rs` |
| 5A-20 to 5A-32 | F-03 | Q-04 `login.spec.ts` |
| 5A-33 to 5A-44 | F-04 (5A-44 also F-03) | Q-04 `tree.spec.ts` |
| 5A-45 to 5A-50 | F-05 | Q-04 `members.spec.ts` |
| 5A-51 to 5A-53, 5A-68 | F-03 `ListRegion`, F-04, F-05 | Q-04 `states.spec.ts` |
| 5A-54 to 5A-61 | F-02, F-03, F-04, F-05; B-01 (CSP); F-01 (pressable guard in `index.html`) | Q-04 `a11y.spec.ts`; tripwire for 5A-61: F-02 `pressable-style.test.ts` |
| 5A-62, 5A-63 | F-03 (login page), B-01 (serving) | Q-04 `cookie.spec.ts` |
| 5A-64 | Q-02 (seeds file, dump) | Q-03 `w_e2e_scan.rs` |
| 5A-65 to 5A-67 | F-05 | Q-04 `users.spec.ts` |
| 5A-69 (added 2026-12-16, M-1) | B-01 (`router.rs` outer `no-store` layer) | Q-03 `w_static.rs` `t5a69_*` |
| 5A-70 (added 2026-12-16, M-2) | F-03 `session.ts`, `pages/login.tsx` | Q-04 `login.spec.ts` |
| 5B-01 to 5B-03 | - | PM, section 7 |
| 5B-04 | - | EM records; security-reviewer reads |

Counts (2026-12-16): part A 70 criteria (5A-01 to 5A-70), part B 4, total 74. Automated by Vitest 6 (5A-01 to 5A-04, 5A-07, 5A-08), by Rust tests 12 (5A-09, 5A-11 to 5A-19, 5A-64, 5A-69), by Playwright 49 (5A-20 to 5A-63, 5A-65 to 5A-68, 5A-70), by `check-web.sh` steps 2 (5A-05, 5A-06), by the `scripts/check.sh` run 1 (5A-10).

## 5. Risks and who verifies them

| Risk | Where | Verifies |
|---|---|---|
| The static fallback swallows an API 404 or runs without the Host rule | B-01 `fallback`, `router.rs` | security-reviewer (the `/api` prefix rule, layer order); Q-03 5A-14, 5A-15, 5A-16 |
| Path traversal or a symlink in the web directory serves a file outside it | B-01 `WebRoot::load` | security-reviewer (no request-time disk access, `symlink_metadata`, name pattern); Q-03 5A-17, 5A-19 |
| CSP string drifts from `docs/p0/08` §11, or a library needs `unsafe-inline` | B-01 constant, F-01 Vite config, F-02 | security-reviewer (byte compare); Q-04 5A-61; R-01 question 5. If a library cannot work under the CSP, the PM decides; nobody loosens it |
| Session or user data survives sign-out or user switch in the client cache | F-03 `session.ts`, client middleware | security-reviewer and code-reviewer; Q-04 5A-27 to 5A-30 |
| Open redirect through `next` | F-03 `next.ts` | security-reviewer; unit test; Q-04 5A-26 |
| Password or cookie in storage, URL, console, logs, Playwright artifacts or the dump | F-03, F-05, Q-02 | security-reviewer; Q-04 5A-31, 5A-32; Q-03 5A-64. The seeds file holds throwaway test secrets only, mode 600, deleted by the `EXIT` trap |
| npm supply chain: an install script or a new package slips in | F-01 lockfile, D-01 | security-reviewer (lockfile diff, `hasInstallScript` list, `--ignore-scripts`); 5A-06, 5A-07 |
| Licence outside PM-7 (a) shipped in `dist` | D-01 policy, F-01 placement | PM per exception (PM-14 (a)); `scope: "dev"` proven by the lock's `dev` flag |
| The e2e launcher migrates or drops the wrong database, or touches port 5432 | Q-02 | code-reviewer and security-reviewer (owner URL port check, `wb_e2e_%` names only, never `wb_owner`) |
| A stale `wb-server` binary in e2e (built before B-01) | `scripts/check.sh` order | D-02: `check-web.sh` runs after the failpoints build of the same run |
| Two cargo builds in two target dirs fill the disk | every Rust task | EM (one build at a time; no new target dir) |
| Node mismatch on a machine with four Node installs | D-01 step 1 | Q-03 5A-09 |
| `scripts/check.sh` gets several minutes longer; hosted jobs of WB-004 need Node and browsers | D-02 | EM; WB-004 owns the runner setup (section 10) |
| A browser drops the `Secure` cookie on loopback | 5A-62, 5A-63, 5B | recorded finding, PM-13 (a); security-reviewer reads 5B-04. Found 2026-12-16: Playwright's Linux WebKit 27.2 (WebKitGTK) drops it; PM decision: product unchanged, `webkit` NOT RUN on Linux (2.7), operator note in `deploy/README.md` and `docs/p0/08` §16 |
| A NOT RUN project is read as a pass | `check-web.sh`, `summary.mjs` | the variables come from `uname` only and every skip prints a named NOT RUN line; Q-01 `t5a10-summary.test.ts`; code-reviewer |
| Viewers see buttons that refuse (PM-10 (a)); each refusal audits once per 60 s | F-04, F-05 | accepted (spec R-6) |
| React Aria injects an inline `<style>` (pressable) that the CSP refuses; the guard relies on a React Aria internal id | F-01 `index.html`, F-02 tripwire | security-reviewer (the `<template>` holds no CSS, the CSP string is unchanged); F-02 `pressable-style.test.ts` fails on an upgrade that renames the id; Q-04 5A-61 in three engines. Known limit: `usePreventScroll` injects a `<style>` on iOS WebKit only (no M1 test target; one violation report and a lost scroll-lock style on iPad) |
| Vite 8.4.4 is one day old at R-01 | F-01 | closed: F-01 pinned 8.4.2 (newest 8.x at least 7 days old), `rolldown` 1.4.0 |
| The axe checker may be blocked by the CSP | Q-04 | probe of 2.7; the fallback project uses `bypassCSP` for 5A-54 only, never for 5A-61 (security-reviewer reads the config) |
| `devOptional` entries pass a `dev` exception | D-01 | informational line in the licence check; security-reviewer reads it with the exception list |

Security review points before part A is accepted: the CSP and header list (2.3), the cookie handling (unchanged server code; client never reads it, 5A-32), static serving path handling and the `/api` rule, the licence check and its exception file, the e2e launcher and seeds file, client anti-patterns (5A-26, 5A-30 to 5A-32, 5A-43), `docs/p0/10` §12 item 7 for M1.

## 6. Decisions taken here (differences from the spec)

1. T-W10 (a), refined: the directory is read into memory once at start; nothing is read from disk per request (ADR-0024). A UI change needs a restart of `wb-server`.
2. T-W14: no `mmdc`; the `mermaid` parser runs in Playwright's Chromium (ADR-0023 point 6). Reason: `mmdc` brings Puppeteer and its own Chrome download through an install script, against `--ignore-scripts`.
3. T-W15: a script over `package-lock.json` (Node standard library), not a licence tool; reconsidered if R-01 finds the lockfile lacks `license` fields.
4. T-W12: the seed scan of 5A-64 reuses the Rust scanner through an `#[ignore]` test that `check-web.sh` runs after Playwright, so the scan logic exists once. Two servers suffice (one serves both host forms).
5. T-W3: `.nvmrc` holds an exact version, chosen by R-01 among the installed ones; `check-web.sh` requires an exact match.
6. Unit tests run in Node without a DOM library; component behaviour is proved by Playwright on the real server.
7. Ownership (spec R-10): every `package.json`, the lockfile, `.nvmrc` and the JS configs belong to F-01 (frontend-engineer) in W1, as B-01 owned every `Cargo.toml` in WB-003; later tasks do not edit them. `scripts/` stays devops'. Frontend engineers write unit tests of their own pure helpers (`next.test.ts`); QA writes the criterion tests. The EM confirms both against `.claude/README.md` (section 10).
8. `X-Content-Type-Options: nosniff` and `Referrer-Policy: no-referrer` are sent on static answers only. API answers are unchanged except for one header (M-1, PM approval 2026-12-16): an answer without `Cache-Control` gets `Cache-Control: no-store` (2.3, 5A-69). No accepted test moves: the architect's grep of 2026-12-16 finds `cache-control` under `crates/wb-acceptance/tests` only in `w_static.rs` (the WB-005 tests), so no 3A to 3C test asserts that `Cache-Control` is absent; the code-reviewer confirms on the diff.
9. 5A-09 is proved on `scripts/check-web.sh`, which `scripts/check.sh` calls under `set -e`; the test does not run the whole `scripts/check.sh` (it would need cargo and Postgres to reach the web step).
10. T-W14 and T-W15 differ from the approved defaults (items 2 and 3). The EM reports them to the PM; either reverts if the PM asks or R-01 contradicts it. R-01 contradicts neither: the lockfile carries `license` per package (M), and `mermaid.parse` throws on syntax errors (H).
11. From R-01 (2026-12-16): TypeScript 5.9.3, not the `latest` 7.x (peer ranges); Vite 8 (Rolldown, no esbuild or rollup; `lightningcss` arrives with Vite itself); Playwright 1.64.0 (cached browsers); Node 26.15.0 with the fallback 26.8.1 (N-1).
12. React Aria pressable style (EM decision 2026-12-16, option (a)): a `<template id="react-aria-pressable-style">` in `index.html` stops the injection; the rule ships in `styles.css`; a tripwire unit test guards the id. The CSP string of `docs/p0/08` §11 is unchanged. Rejected: a `<style>` in `index.html` (inline, blocked), a CSP hash (changes the frozen string and every React Aria bump), a nonce (conflicts with the constant CSP and in-memory serving, ADR-0024).
13. Playwright `baseURL` comes from a fixture, not from the config (the config is evaluated before `globalSetup`).
14. `elkjs` (`EPL-2.0 OR GPL-3.0-or-later`) cannot be avoided while CI-15 uses `mermaid`: `elkjs` is a regular dependency of `mermaid`, installed whatever entry point the check loads. It is dev-only (CI-15) and never in `dist`. It needs a named PM exception (L-2), or the PM drops the automated CI-15 check (not recommended).

## 7. Part B: manual checklist and results (5B)

Preparation (EM, once, on this Mac; the throwaway cluster on 54329, never 5432):
1. `scripts/pg-test-cluster.sh start`, then `source` the printed env file.
2. `npm run build` (after part A is green) and the failpoints-free debug build `cargo build -q -p wb-server` (default target directory).
3. Create the database `wb_manual` (owner `wb_owner`) with `$WB_PG_BIN/psql` on the owner URL; run `target/debug/wb-server migrate` with `WB_MIGRATION_DATABASE_URL` pointing at it.
4. The PM runs, in Terminal, `target/debug/wb-server admin create --email pm@local.test --display-name "PM"` with `WB_DATABASE_URL` set to the app URL of `wb_manual`, and types a password of their choice at the prompt (not echoed; the EM never sees it).
5. The EM starts `target/debug/wb-server serve` with `WB_HTTP_ADDR=127.0.0.1:18080`, `WB_PUBLIC_URL=http://127.0.0.1:18080`, `WB_WEB_DIR=<repo>/apps/web/dist` and the app URL. Afterwards: stop the server, drop `wb_manual`.

5B-01 (Safari) and 5B-02 (Firefox release, or "Playwright Firefox stands in" if the PM declines the install), per host form `http://127.0.0.1:18080/` then `http://localhost:18080/`:
1. Record the browser version (Safari: menu Safari, About Safari; Firefox: Help, About Firefox).
2. Use a normal window (not private). Open the URL. The login page must load; if it does not, record "setup error", not "dropped".
3. Log in. The header must show "PM".
4. Reload the page (Cmd-R). Header still shows "PM": result **kept**. Login page shown: result **dropped**.
5. Screenshot the cookie storage panel (Safari: enable Settings, Advanced, "Show features for web developers", then Develop, Show Web Inspector, Storage, Cookies; Firefox: Tools, Browser Tools, Web Developer Tools, Storage, Cookies). The screenshot must not show the cookie value: collapse or crop the Value column.
6. Sign out.

5B-03 (Safari, the PM): log in; create an organization, a workspace in it and a project in that; open Users and create a second user; open the organization's Members tab and add that user with a role; sign out. Each step completes: the PM says so.

Results (the EM fills one row per case; a "dropped" row triggers PM-13 (a)):

| Criterion | Browser and version | Host form | Result | Date | Run by | Evidence |
|---|---|---|---|---|---|---|
| 5B-01 | Safari 27.2 (macOS 27.2.1) | 127.0.0.1 | **kept** | 2026-12-22 | EM through `safaridriver` | header shown after reload; `wb_session` stored with `HttpOnly`, `Secure`, `SameSite=Lax` |
| 5B-01 | Safari 27.2 (macOS 27.2.1) | localhost | **kept** | 2026-12-22 | EM through `safaridriver` | header shown after reload; `wb_session` stored with `HttpOnly`, `Secure`, `SameSite=Lax` |
| 5B-02 | Playwright's Firefox 157 on Linux arm64 stands in (release Firefox NOT RUN) | 127.0.0.1 | **kept** (stand-in) | 2026-12-17 | `scripts/check.sh` in the Colima container (WB-004 4B-20) | 5A-62 Firefox case; the PM declined the install on 2026-12-22 |
| 5B-02 | Playwright's Firefox 157 on Linux arm64 stands in (release Firefox NOT RUN) | localhost | **kept** (stand-in) | 2026-12-17 | `scripts/check.sh` in the Colima container (WB-004 4B-20) | 5A-62 Firefox case; the PM declined the install on 2026-12-22 |
| 5B-03 | Safari 27.2 (macOS 27.2.1) | 127.0.0.1 | every step completed; result accepted by the PM on 2026-12-22 | 2026-12-22 | EM through `safaridriver` | server log: 201 for organization, workspace, project and user, 200 for the member, 204 for sign-out |

Notes on the Safari run (2026-12-22):
- The PM asked the EM to do it ("em dùng agent desktop tự làm đi") and turned on Safari's remote automation. This departs from PM-12 (a) (by hand) and from step 2 (normal window): `safaridriver` uses its own isolated window of the real Safari. No Web Inspector screenshot was taken; the cookie flags come from WebDriver, never the value.
- Final run 19/19 steps. Also checked: Escape closes the create dialog and focus returns to its button; no horizontal scroll at 336 px (Safari's smallest window; 320 px itself was not reached); no CSP violation event between the first load and sign-out. Violations during the first load itself are not observed by this method.
- Keyboard sign-in (Tab, password, Enter) succeeded in one earlier run and was then dropped from the script, because Enter could open Safari's saved-password sheet. No saved account was chosen.
- Earlier runs failed because of the driver, not the product: lost keystrokes, mouse events out of order or missing, and the saved-password sheet covering the page. Buttons were therefore activated with `element.click()`; in a separate trace, real mouse clicks signed in and opened the dialog.
- The demo admin's password was a random one made by the EM's script, not typed by the PM (departs from preparation step 4); it was deleted with the demo database.
- The screenshots, the server log and the demo database were deleted after the run. The evidence that remains is these rows and notes.
- Safari's "Allow remote automation" must be off again after the last run; the PM confirmed on 2026-12-22 that it is off.
- 5B-02 was not run in a release Firefox, on any system: the PM declined the install on 2026-12-22 ("Bỏ Firefox trên Mac"), so 5A-62's Firefox cases stand in, as the criterion allows. They ran on Linux only, so no Firefox result exists for macOS.

5A-62 and 5A-63 rerun on this Mac (macOS 27.2.1) on 2026-12-22, because the Chrome version of the earlier runs was not recorded: `cookie.spec.ts` on both hosts in Chromium 156.0.8078.4 and WebKit 27.2 (Playwright 1.64.0) and in the installed Google Chrome 159.0.8154.113: 6 passed (5A-62 four cases, two each in Chromium and WebKit; 5A-63 two cases). Firefox NOT RUN on macOS: Playwright's build does not start there.

5B-04: the EM copies these rows and the 5A-62 and 5A-63 results into ADR-0010 (dated note) and `docs/p0/00-gaps.md` ĐX-58; the security-reviewer reads them.

## 8. Gates not runnable on the dev machine

- Hosted CI (Linux and macOS jobs of WB-004) running `scripts/check.sh` with the web steps: needs Node per `.nvmrc`, Playwright browsers (Linux also its system packages) and Google Chrome on the runner. WB-005's D-02 adds that setup (2.2, "D-02 CI setup"); the Linux part is proved locally by the 4B-20 rerun, the hosted runs are not provable before a remote exists.
- WB-004 4B-20 (`scripts/check.sh` in a Linux container): after D-02 the container also needs Node and browsers.
- Hosted `https` UI run (TLS front): WB-004 and the hosted deployment (spec "Users and roles").
- Real Safari and release Firefox: part B, the PM's hands.
- The first `npm ci` and `npx playwright install`: need the network once; afterwards the checks run offline.

## 9. Disk budget and cleanup (estimates, not measured)

The architect has no shell; these are estimates. The EM measures before W1 with `df -h /System/Volumes/Data`, `du -sh target target/wb-acceptance ~/Library/Caches/ms-playwright ~/.npm` and tells the architect whether the 20 GB of cargo target is already used (inside the 22 GB free) or still to come.

| Item | Estimate |
|---|---|
| `node_modules` (root hoisted, with `mermaid`, Playwright, TypeScript, Vite, Tailwind) | 0.5 to 0.8 GB |
| npm cache `~/.npm/_cacache` | 0.3 to 0.5 GB |
| Playwright browsers for 1.64.0: chromium 1248, headless shell 1248 and webkit 2370 already cached; only firefox 1555 downloads | about 0.2 to 0.3 GB (1.0 to 1.5 GB if 1.66.0 were pinned) |
| Node 26.15.0 under `~/.nvm` (only under N-1 (a)) | about 0.2 GB |
| `apps/web/dist`, `target/e2e`, `target/web` | under 0.1 GB |
| Cargo: B-01 and Q-03 rebuild incrementally in the existing `target/` and `target/wb-acceptance/` | about 0.5 to 1 GB growth, no new directory |
| Total new | about 1.8 to 2.9 GB |

Cleanup steps (in this order, only what is needed):
1. Old Playwright revisions: 1.64.0 uses `chromium-1248`, `chromium_headless_shell-1248`, `webkit-2370`, `firefox-1555`. `chromium-1243` and `chromium_headless_shell-1243` belong to another install; Playwright garbage-collects revisions no install uses (unless `PLAYWRIGHT_SKIP_BROWSER_GC=1`), else delete those two folders under `~/Library/Caches/ms-playwright/` by hand after `npx playwright install --list` shows they are unused.
2. `rm -rf target/e2e target/web apps/web/dist` (regenerated by the next run).
3. `npm cache clean --force` (the next `npm ci` needs the network again).
4. `cargo clean -p wb-server` or `rm -rf target/wb-acceptance` (rebuilt by `scripts/check.sh`); never create another target directory.
5. `rm -rf node_modules` last (reinstalled by `npm ci`).

## 10. EM actions outside these files, and open items

EM actions (files the architect does not own):
- `.claude/README.md`: confirm the ownership of section 6 item 7 (R-10); mark CI-04 TS, CI-12 JS and CI-15 live once D-02 lands; the Playwright e2e row ("chưa có") becomes yes with npm and `@playwright/test`; the licence-check row names `scripts/web/check-licences.mjs` for the JS tree.
- `.claude/skills/ui-screen/SKILL.md`: rewrite (spec R-9). Done 2026-12-17 by the architect at the EM's request, with `.claude/skills/deploy-change`, `.claude/skills/release`, `.claude/README.md` and the verify prompts of `.claude/workflows/feature.js` and `bugfix.js`.
- `.claude/workflows/feature.js`: the verify prompt says "Playwright e2e (chưa có: M1)" and runs only cargo gates; after D-02 it should run `scripts/check.sh` (which includes the web steps).
- Route to the WB-004 architect: the CI-15 tool line of `docs/p0/10` §6 (mermaid parser in Playwright Chromium, not `mmdc`), and the hosted job needs of section 8.

PM decisions from R-01 (questions as asked; the answers are recorded in the last bullets of this list):
- **N-1 Node.** (a) The EM runs `nvm install 26.15.0` (network download into `~/.nvm`, about 0.2 GB; nothing else changes on the Mac) and `.nvmrc` is `26.15.0`. (b) Use the installed 26.8.1 (no download; misses three security releases of Node 26; a later bump is one line in `.nvmrc` and `engines`). Recommended: (a). Reply: "WB-005 N-1: (a)" or "WB-005 N-1: (b)". W1 waits for this answer.
- **L-1 Allow list for the JS tree.** Add `BlueOak-1.0.0`, `Unlicense`, `0BSD`, `CC-BY-4.0`, `Python-2.0` (all permissive, attribution at most) to the `allow` list of `scripts/web/licence-policy.json` only, instead of one exception per package. `deny.toml` of WB-004 and its PM-7 list are not changed. Options: (a) extend; (b) keep PM-7 (a) strictly and approve each package by name. Recommended: (a). Reply: "WB-005 L-1: (a)" or "WB-005 L-1: (b)".
- **L-2 Named exceptions (preliminary; confirmed against F-01's lockfile before they are written into the policy file).** Each is a separate PM answer (PM-14 (a)):
  - `lightningcss` and `lightningcss-*`: MPL-2.0, scope dev (CSS tool inside Vite and Tailwind; not in `dist`). Reply: "WB-005 L-2 lightningcss: ok".
  - `axe-core` and `@axe-core/playwright`: MPL-2.0, scope dev (accessibility tests). Reply: "WB-005 L-2 axe: ok".
  - `elkjs`: `EPL-2.0 OR GPL-3.0-or-later`, scope dev (layout engine inside `mermaid`, used only by the CI-15 diagram check; section 6 item 14). Reply: "WB-005 L-2 elkjs: ok"; refusing it means "WB-005 L-2 elkjs: no", and CI-15 then has no automated check (5A-08 becomes unprovable).
  - `@fontsource-variable/inter`: OFL-1.1, scope dist (the font files ship in the UI, with the licence text beside them). Reply: "WB-005 L-2 inter: ok"; refusing it means the UI uses the system font stack and 5A-60 drops.
  - Under L-1 (b) also, each by name: `minimatch`, `@isaacs/nonrecursive-glob-match` (BlueOak-1.0.0), `robust-predicates` (Unlicense), `caniuse-lite` (CC-BY-4.0), `argparse` (Python-2.0), plus whatever else F-01's lockfile shows.
- **Answers recorded 2026-12-16** (by the WB-004 architect at the EM's request; `docs/p0/00-gaps.md`, duyệt lần 12). PM reply, verbatim: "ok theo đề xuất của em và advisor đi", mapped by the EM to the proposals "WB-005 L-1: (a), L-2 lightningcss: ok, L-2 axe: ok, L-2 elkjs: ok, L-2 inter: ok". So L-1 is (a), and the four L-2 exceptions `lightningcss` (and `lightningcss-*`), `axe` (`axe-core`, `@axe-core/playwright`), `elkjs` and `inter` (`@fontsource-variable/inter`) are approved with the scopes above, no other package. Each L-2 exception is still checked against F-01's lockfile before it is written into the policy file.
- **N-1 recorded 2026-12-16 (corrected wording).** N-1 (a) was not an answer to the EM's report: it is the PM's own message, verbatim "cho phép cài Node 26.15.0". The EM then installed Node 26.15.0 in `~/.nvm`, default alias unchanged (EM report); `.nvmrc` is `26.15.0`. The fallback 26.8.1 is void.
- **L-2 khroma (approved by the PM on 2026-12-16, per the EM's report; the EM moves the entry from `pending_pm` to `exceptions` with the PM's reply in `approval`).** F-01's lockfile (399 entries, 2026-12-16) holds `khroma` 2.1.0 (dev, through `mermaid`) with no `license` field: its `package.json` declares none. The installed package ships a `license` file that is the MIT text ("The MIT License (MIT)", Copyright 2019-present Fabio Spampinato, Andrew Maney; the architect read `node_modules/khroma/license`). The script cannot read a licence file, so this needs a named exception: package `khroma`, licence string `no licence` (the script's text for a missing field), scope `dev`, reason "MIT by the shipped license file; package.json declares none; used only by mermaid for CI-15". Proposed reply: "WB-005 L-2 khroma: ok". Refusal ("WB-005 L-2 khroma: no") leaves 5A-07 red while `mermaid` is installed, so CI-15 would need another parser (5A-08 unprovable as built). Until the answer, `khroma` stays in `pending_pm` of the policy file.
- **C-1 (only if 5A-61 stays red with the guard).** No CSP-compliant variant remains; the options are a CSP hash for the one rule (changes `docs/p0/08` §11 and 5A-12) or accepting one violation per page with 5A-61 reworded. The EM brings it to the PM with the W3b evidence; nothing is loosened before that.

What makes a criterion unprovable (or red) until resolved:
- 5A-07: L-1, the four L-2 answers and L-2 khroma are given; red until the EM writes them into the policy file.
- 5A-08: provable (`elkjs` and `khroma` approved).
- 5A-69, 5A-70: no passing test yet (2026-12-16); green when Q-03 adds `t5a69_*` and Q-04 the 5A-70 case. 5A-10 stays red until those tests exist and D-01 and D-02 add the ids (2.2).
- 5A-61: red if the pressable guard does not stop the injection in a real engine (C-1).
- 5A-54: provable either way (probe or `bypassCSP` fallback).
- WebKit cases of 5A-28, 5A-34, 5A-61, 5A-62: provable on macOS only; on Linux they are NOT RUN by PM decision (2026-12-16), so a Linux run proves those criteria in chromium and firefox only.
- 5A-63: provable on macOS and x86_64 Linux only; NOT RUN on Linux arm64 (no Google Chrome build).
- N-1 is settled; W1 is done (F-01).

Open items:
- Ordering with WB-004 (section 1): the WB-004 architect decides who touches `scripts/check.sh` first; this plan proposes that D-02 and B-01 wait for WB-004 part A.
- Hosted JS setup: settled by `docs/specs/WB-004-tasks.md` section 7 rule 3 and section 6 item 6 (2026-12-16): there is no JS job; the `linux` and `macos` jobs run exactly `scripts/check.sh`, and WB-005 (D-02, section 3; edits listed in 2.2 "D-02 CI setup") adds Node and the browsers to `scripts/ci-linux-setup.sh` and to the `macos` step of `.github/workflows/ci.yml`, after WB-004 part B is accepted, then reruns `scripts/stack-check.sh linux` (4B-20). Replaces this plan's earlier reading that it was a WB-004 task.
- PM-14: each licence exception found by R-01 and F-01 goes to the PM one by one; none open (L-2 khroma approved 2026-12-16).
- R-01 is folded (2026-12-16). Items still unverified and proved by the build tasks: Vite 8 build options (F-01), Tailwind `@source` order (F-02), `openapi-typescript` determinism and 3.1 nullable (D-01), the `mermaid` global (D-01), `baseURL` by fixture and `test.fail` status (Q-02), axe under the CSP (Q-04 probe), the pressable guard in three engines (Q-04, 5A-61).
- Disk: the EM's measurement of section 9.
