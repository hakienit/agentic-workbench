# apps/web

Workbench web UI: React, React Aria Components, Tailwind v4, built by Vite 8 into static files that
`wb-server` serves (ADR-0024). Tools and decisions: ADR-0023, `docs/specs/WB-005.md`.

## Setup

Node must be the exact version in `/.nvmrc` (26.15.0). `scripts/check-web.sh` looks on `PATH`, then in
`~/.nvm/versions/node/v<version>/bin`; it does not source `nvm.sh`.

```sh
export PATH="$HOME/.nvm/versions/node/v$(cat .nvmrc)/bin:$PATH"
npm ci --ignore-scripts        # from the repository root; this repo has no install scripts
npm run build                  # writes apps/web/dist (index.html and a flat assets/ folder)
```

Everything runs from the repository root (`npm run lint`, `format:check`, `typecheck`, `test`,
`build`). Versions in the `package.json` files are exact; only the root lockfile changes them.

## Dev server caveat

`npm run dev` starts the Vite dev server and proxies `/api` to `http://127.0.0.1:8080` with an
`Origin` header that `wb-server` accepts. It is a convenience, not a gate: it does not send the
Content-Security-Policy of `wb-server`, serves modules and styles inline, and its cookie origin is
the Vite port. Always check a change against the real build served by `wb-server`
(`WB_WEB_DIR=<abs path of apps/web/dist>`).

## Browsers for the e2e tests

Once, with the network: `npx playwright install chromium firefox webkit`. The `chrome` project uses
the Google Chrome already in `/Applications` (never run `npx playwright install chrome`). No
`--with-deps` on macOS.

## Check command

`scripts/check-web.sh` runs every JS step (install, build, lint, format, typecheck, unit tests,
generated API types, licences, mermaid, e2e). `scripts/check.sh` calls it last.
