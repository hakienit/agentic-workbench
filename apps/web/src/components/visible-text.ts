// A node's name comes from the machine that registered it: untrusted data (8E-42, docs/p0/08 §2).
// Control, bidirectional and invisible characters are written as `\u{XXXX}` so they cannot hide,
// reorder or imitate the text around them. Markup needs nothing here: React renders a string as text.
const HIDDEN = /[\p{Cc}\p{Bidi_Control}\p{Default_Ignorable_Code_Point}]/gu;

export function visibleText(text: string): string {
  return text.replace(
    HIDDEN,
    (c) => `\\u{${(c.codePointAt(0) ?? 0).toString(16).toUpperCase().padStart(4, "0")}}`,
  );
}
