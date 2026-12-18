// WB-007 area D (7A-18, 7A-19): the page names its icon, so the
// browser has no reason to ask for /favicon.ico (which would land on index.html, ADR-0024 point 3).
// Real wb-server, real dist.
import http from "node:http";
import type { AddressInfo } from "node:net";
import { expect, test } from "./support/fixtures";

/** The `href` of every `<link rel="icon">` of an HTML text, in order. */
function iconHrefs(html: string): string[] {
  const hrefs: string[] = [];
  for (const tag of html.match(/<link\b[^>]*>/gi) ?? []) {
    if (!/\brel\s*=\s*["']?icon["'\s>]/i.test(tag)) continue;
    const href = /\bhref\s*=\s*"([^"]*)"/i.exec(tag)?.[1];
    if (href !== undefined) hrefs.push(href);
  }
  return hrefs;
}

test("7A-18 the icon link of the login page is served without a session as an image, cached for a year", async ({
  request,
}) => {
  // The `request` fixture is a plain HTTP client with no cookie: no session.
  const page = await request.get("/login");
  expect(page.status()).toBe(200);
  const hrefs = iconHrefs(await page.text());
  expect(hrefs, "exactly one <link rel=icon>").toHaveLength(1);
  const href = hrefs[0] ?? "";
  expect(href, "the href is a hashed file under /assets/").toMatch(
    /^\/assets\/[^/]+-[\w-]{8}\.\w+$/,
  );

  const icon = await request.get(href);
  expect(icon.status(), `GET ${href}`).toBe(200);
  expect(icon.headers()["content-type"] ?? "", "content type").toMatch(/^image\//);
  expect(icon.headers()["cache-control"], "cache rule of a hashed asset").toBe(
    "public, max-age=31536000, immutable",
  );
});

// 7A-19: the browser's own favicon request is not shown by `page.on("request")`, and the access log
// of wb-server has no static paths. So the page is loaded through a counting pass-through proxy:
// a request the browser makes for /favicon.ico reaches the proxy and is recorded there. Only Google
// Chrome asks for /favicon.ico (probe of 2026-12-18: headless Chromium of Playwright never does, so a
// test in the chromium project cannot go red); the case therefore runs in the chrome project.
test("7A-19 the login page loaded in Google Chrome makes no request to /favicon.ico @chrome", async ({
  page,
  baseURL,
}) => {
  const target = new URL(baseURL ?? "");
  const seen: string[] = [];
  const proxy = http.createServer((inReq, inRes) => {
    seen.push(inReq.url ?? "");
    const out = http.request(
      {
        host: target.hostname,
        port: target.port,
        path: inReq.url,
        method: inReq.method,
        headers: { ...inReq.headers, host: target.host },
      },
      (answer) => {
        inRes.writeHead(answer.statusCode ?? 502, answer.headers);
        answer.on("error", () => {
          inRes.destroy();
        });
        answer.pipe(inRes);
      },
    );
    const refuse = () => {
      if (!inRes.headersSent) inRes.writeHead(502);
      inRes.end();
    };
    out.on("error", refuse);
    inReq.on("error", refuse);
    inReq.pipe(out);
  });
  await new Promise<void>((resolve) => proxy.listen(0, "127.0.0.1", resolve));
  try {
    const origin = `http://127.0.0.1:${String((proxy.address() as AddressInfo).port)}`;
    await page.goto(`${origin}/login`);
    // Wait for the browser to settle its icon: it fetches the icon of the link, or (no link) asks
    // for /favicon.ico. A timeout here means the observation method sees neither: not a pass.
    await expect
      .poll(() => seen.some((u) => u === "/favicon.ico" || /^\/assets\/icon-[^/]+\.svg$/.test(u)), {
        message: "the proxy saw the icon file or /favicon.ico",
      })
      .toBe(true);
    // Absence cannot be awaited on a condition: let the page go idle and give the browser a short
    // settle after it has fetched the icon, then look for a late /favicon.ico.
    await page.waitForLoadState("networkidle");
    await page.waitForTimeout(500);
    expect(seen.filter((u) => u === "/favicon.ico")).toEqual([]);
  } finally {
    proxy.closeAllConnections();
    await new Promise((resolve) => proxy.close(resolve));
  }
});
