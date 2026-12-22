// WB-003 amendment D-3: the dev proxy rewrites Host and Origin for a loopback page only, or
// wb-server's Host and Origin rules, which protect the cookie without `Secure`, are defeated.
import { EventEmitter } from "node:events";
import { describe, expect, it } from "vitest";
import config from "../vite.config";

const api = config.server?.proxy?.["/api"];
if (typeof api !== "object") throw new Error("no /api proxy options");
const options = api; // narrowed for the function below

/** The Host and Origin that reach wb-server for a request the dev server got with these. */
function forwarded(host: string, origin: string) {
  const headers: Record<string, string> = { host, origin };
  const emitter = new EventEmitter();
  options.configure?.(emitter as never, options);
  emitter.emit(
    "proxyReq",
    { setHeader: (name: string, value: string) => (headers[name.toLowerCase()] = value) },
    { headers: { host, origin } },
  );
  return headers;
}

const SERVER = { host: "127.0.0.1:8080", origin: "http://127.0.0.1:8080" };

describe("dev proxy", () => {
  it.each(["127.0.0.1:5173", "localhost:5173"])("rewrites a page opened on %s", (host) => {
    expect(forwarded(host, `http://${host}`)).toEqual(SERVER);
  });

  it.each(["192.168.1.5:5173", "localhost.evil.example", "127.0.0.1.evil.example"])(
    "leaves %s as sent",
    (host) => {
      expect(forwarded(host, `http://${host}`)).toEqual({ host, origin: `http://${host}` });
    },
  );

  it("keeps a foreign Origin sent with a loopback Host", () => {
    expect(forwarded("localhost:5173", "http://evil.example")).toEqual({
      host: SERVER.host,
      origin: "http://evil.example",
    });
  });

  it("does not set changeOrigin, which rewrites Host for every page", () => {
    expect(options.changeOrigin).toBeUndefined();
  });
});
