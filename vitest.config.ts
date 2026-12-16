import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    reporters: ["default", "json"],
    outputFile: { json: "target/web/vitest.json" },
    projects: [
      {
        extends: true,
        test: { name: "web", environment: "node", include: ["apps/web/src/**/*.test.ts"] },
      },
      {
        extends: true,
        test: { name: "ui", environment: "node", include: ["packages/ui/src/**/*.test.ts"] },
      },
      {
        extends: true,
        test: { name: "checks", environment: "node", include: ["scripts/web/tests/**/*.test.ts"] },
      },
    ],
  },
});
