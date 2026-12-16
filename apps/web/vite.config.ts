import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// Build output is served by wb-server under the CSP of docs/p0/08 section 11:
// no source maps, nothing inlined, no modulepreload polyfill, flat assets/ folder.
export default defineConfig({
  base: "/",
  publicDir: "public",
  plugins: [react(), tailwindcss()],
  build: {
    outDir: "dist",
    assetsDir: "assets",
    sourcemap: false,
    assetsInlineLimit: 0,
    modulePreload: { polyfill: false },
  },
  // Convenience only, not a gate: the real origin, CSP and cookies come from wb-server.
  server: {
    proxy: {
      "/api": {
        target: "http://127.0.0.1:8080",
        // Rewrites Host to the target so wb-server's Host rule passes.
        changeOrigin: true,
        configure: (proxy) => {
          proxy.on("proxyReq", (proxyReq, req) => {
            // Origin is rewritten only when it is the dev server's own (a browser POST from this
            // page); an Origin from anywhere else reaches wb-server as sent and is refused there.
            if (req.headers.origin === `http://${req.headers.host}`) {
              proxyReq.setHeader("Origin", "http://127.0.0.1:8080");
            }
          });
        },
      },
    },
  },
});
