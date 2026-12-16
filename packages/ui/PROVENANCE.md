# Provenance of `packages/ui`

Not copied from Test Bench (WB-005 PM-15 (b), PM approval of 2026-12-16).

Every component, token and test in this package was written new for this repository on
2026-12-16 (WB-005 task F-02). No file, class list or test was taken from the earlier Test
Bench product, from `hba-fe-works`, or from any other repository. The colour values in
`src/styles.css` are picked from the Tailwind CSS default palette (a public colour scale), not
from Test Bench. ADR-0006 point 2 (copy once, record the Test Bench commit SHA) therefore does
not apply: there is no source commit to record.

Carried over from the earlier product, as an idea and not as code (ADR-0006):

- the stack: React Aria Components, Tailwind CSS v4, Lucide icons, Inter;
- the token approach: semantic colour tokens (`canvas`, `surface`, `fg`, `accent`, `danger`, ...)
  defined once as CSS variables with light and dark values, and components that use only the
  token names.

Third-party material that ships with the UI:

- Inter (variable font, seven woff2 subsets) through `@fontsource-variable/inter`, licence
  SIL OFL-1.1; the licence text is served at `/assets/inter-ofl.txt` (source:
  `apps/web/public/assets/inter-ofl.txt`, a copy of the package's `LICENSE`). Licence
  exception approved by the PM, scope `dist`: see `docs/specs/WB-005-tasks.md` section 10
  (L-2, answers recorded 2026-12-16).
- Lucide icons (`lucide-react`, ISC) and React Aria Components (Apache-2.0), bundled by Vite.
