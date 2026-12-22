// Playwright configuration of the WB-005 e2e run (tasks 2.7).
//
// No `baseURL` here: this file is evaluated before globalSetup runs, so the ports are unknown.
// support/fixtures.ts reads WB_E2E_URL when a test starts. Traces, videos and screenshots are
// off: they would hold the passwords and cookies of the CI-10 scan (5A-64, T-W16).
import { defineConfig, devices } from "@playwright/test";
import { fileURLToPath } from "node:url";

const here = (relative: string) => fileURLToPath(new URL(relative, import.meta.url));

export default defineConfig({
  testDir: ".",
  outputDir: here("../../../target/e2e/results"),
  globalSetup: here("./global-setup.ts"),
  globalTeardown: here("./global-teardown.ts"),
  reporter: [["list"], ["json", { outputFile: here("../../../target/e2e/report.json") }]],
  retries: 0,
  use: { trace: "off", video: "off", screenshot: "off", bypassCSP: false },
  projects: [
    {
      name: "chromium",
      grepInvert: /@chrome|@axe/,
      use: { ...devices["Desktop Chrome"] },
    },
    {
      name: "firefox",
      grep: /@engines/,
      use: { ...devices["Desktop Firefox"] },
    },
    // The webkit project runs on macOS and Linux. It was left out on Linux from 2026-12-16 (WebKitGTK
    // dropped the Secure cookie on plain-http loopback) until 2026-12-22 (WB-003 amendment D-3: no
    // Secure there). scripts/check-web.sh unsets WB_NO_WEBKIT; set to 1 the project is left out, the
    // summary says so and the webkit cases are never counted as passed.
    ...(process.env.WB_NO_WEBKIT === "1"
      ? []
      : [
          {
            name: "webkit",
            grep: /@engines/,
            use: { ...devices["Desktop Safari"] },
          },
        ]),
    // The installed Google Chrome (never `playwright install chrome` on macOS). Google ships no Linux
    // arm64 build: scripts/check-web.sh sets WB_NO_CHROME=1 there only (and says so loudly), and the
    // project is left out, so 5A-63 is reported as not run and never as passed.
    ...(process.env.WB_NO_CHROME === "1"
      ? []
      : [
          {
            name: "chrome",
            grep: /@chrome/,
            use: { ...devices["Desktop Chrome"], channel: "chrome" },
          },
        ]),
    {
      // Fallback of 2.7 for 5A-54 only, used if @axe-core/playwright is blocked by the CSP
      // (the probe of a11y.spec.ts decides). No test carries @axe until then, so it runs nothing.
      // 5A-61 never runs here: the CSP proof keeps bypassCSP false.
      name: "axe",
      grep: /@axe/,
      use: { ...devices["Desktop Chrome"], bypassCSP: true },
    },
  ],
});
