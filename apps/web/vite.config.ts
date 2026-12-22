import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

const API = "http://127.0.0.1:8080";
// The whole Host header, so "localhost.evil.example" does not match.
const LOOPBACK_HOST = /^(127\.0\.0\.1|localhost)(:\d+)?$/;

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
        target: API,
        // No changeOrigin: Host is rewritten below, for a loopback page only.
        configure: (proxy) => {
          proxy.on("proxyReq", (proxyReq, req) => {
            // wb-server's Host and Origin rules protect a cookie without `Secure` (WB-003 D-3):
            // for a page opened on any other host both reach it as sent, and it refuses (421).
            const host = req.headers.host ?? "";
            if (!LOOPBACK_HOST.test(host)) return;
            proxyReq.setHeader("Host", new URL(API).host);
            // Origin is rewritten only when it is the dev server's own (a browser POST from this
            // page); an Origin from anywhere else reaches wb-server as sent and is refused there.
            if (req.headers.origin === `http://${host}`) proxyReq.setHeader("Origin", API);
          });
        },
      },
    },
  },
});
