// The `next` parameter of the login page: a same-origin relative path or "/" (5A-26, no open redirect).

function hasControlCharacter(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x20 || (c >= 0x7f && c <= 0x9f)) return true;
  }
  return false;
}

export function safeNext(raw: string | null): string {
  if (raw === null || !raw.startsWith("/")) return "/";
  const second = raw.charAt(1);
  if (second === "/" || second === "\\") return "/";
  if (raw.includes("\\") || hasControlCharacter(raw)) return "/";
  try {
    const url = new URL(raw, location.origin);
    // The login page itself is no target: it would show the form to a signed-in user.
    if (url.origin !== location.origin || url.pathname === "/login") return "/";
  } catch {
    return "/";
  }
  return raw;
}
