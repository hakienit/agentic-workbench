//! Redaction in the worker (docs/specs/WB-010-tasks.md 2.6): the formats of 08 section 9 and the
//! exact provider key. A net against accidents; only the daemon's redaction counts (10-C-7).

use std::borrow::Cow;
use std::io::{self, Write};

use serde_json::Value;

/// A block keeps this much back, so that a secret split over two blocks is seen whole.
const OVERLAP: usize = 4096;
/// Most a stream holds while a secret, or a word without an end, is still open.
const MAX_HOLD: usize = 1024 * 1024;

pub struct Redactor {
    key: Option<Vec<u8>>,
}

struct Found {
    start: usize,
    end: usize,
    format: &'static str,
}

impl Redactor {
    /// `key`: the value of `ANTHROPIC_API_KEY`, if set.
    pub fn new(key: Option<String>) -> Self {
        // A shorter value is no key, and would replace ordinary words.
        Self {
            key: key.filter(|k| k.len() >= 8).map(String::into_bytes),
        }
    }

    pub fn text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let found = self.find(text.as_bytes());
        if found.is_empty() {
            return Cow::Borrowed(text);
        }
        // A match starts and ends next to ASCII, so the bytes stay UTF-8.
        Cow::Owned(String::from_utf8_lossy(&replaced(text.as_bytes(), &found)).into_owned())
    }

    /// Every string and every key of a parsed document, so that no escape hides a secret.
    pub fn json(&self, value: &mut Value) {
        match value {
            Value::String(s) => {
                if let Cow::Owned(clean) = self.text(s) {
                    *s = clean;
                }
            }
            Value::Array(a) => a.iter_mut().for_each(|v| self.json(v)),
            Value::Object(o) => {
                for (key, mut v) in std::mem::take(o) {
                    self.json(&mut v);
                    o.insert(self.text(&key).into_owned(), v);
                }
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
        }
    }

    pub fn stream(&self) -> Stream<'_> {
        Stream {
            redactor: self,
            held: Vec::new(),
            changed: false,
        }
    }

    fn find(&self, hay: &[u8]) -> Vec<Found> {
        let mut found = Vec::new();
        let mut start = 0;
        while start < hay.len() {
            match self.at(hay, start) {
                Some((len, format)) => {
                    let end = start + len;
                    found.push(Found { start, end, format });
                    start = end;
                }
                None => start += 1,
            }
        }
        found
    }

    /// Length and format of the secret that starts at `i`.
    fn at(&self, hay: &[u8], i: usize) -> Option<(usize, &'static str)> {
        let rest = &hay[i..];
        if let Some(key) = &self.key
            && rest.starts_with(key)
        {
            return Some((key.len(), "api-key"));
        }
        let token = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
        match rest[0] {
            b's' if rest.starts_with(b"sk-ant-") => {
                let n = run(rest, 7, token);
                (n >= 8).then_some((7 + n, "anthropic-key"))
            }
            b's' if rest.starts_with(b"sk-")
                && starts_a_word(hay, i, |b| b.is_ascii_alphanumeric()) =>
            {
                let n = run(rest, 3, token);
                (n >= 20).then_some((3 + n, "provider-key"))
            }
            b'A' if rest.starts_with(b"AKIA") => {
                let n = run(rest, 4, |b| b.is_ascii_uppercase() || b.is_ascii_digit());
                (n >= 16).then_some((4 + n, "aws-key"))
            }
            b'g' if rest.starts_with(b"github_pat_") => {
                let n = run(rest, 11, |b| b.is_ascii_alphanumeric() || b == b'_');
                (n >= 22).then_some((11 + n, "github-token"))
            }
            b'g' if matches!(
                rest.get(..4),
                Some([b'g', b'h', b'p' | b'o' | b'u' | b's' | b'r', b'_'])
            ) =>
            {
                let n = run(rest, 4, |b| b.is_ascii_alphanumeric());
                (n >= 20).then_some((4 + n, "github-token"))
            }
            // Only at the start of its word: a run of `eyJ` without a dot would else be read once
            // per `eyJ`, and a line of the agent could stall the worker.
            b'e' if rest.starts_with(b"eyJ") && starts_a_word(hay, i, token) => {
                let header = run(rest, 0, token);
                if header < 8 || rest.get(header) != Some(&b'.') {
                    return None;
                }
                let claims = run(rest, header + 1, token);
                let dot = header + 1 + claims;
                if claims < 4 || rest.get(dot) != Some(&b'.') {
                    return None;
                }
                Some((dot + 1 + run(rest, dot + 1, token), "jwt"))
            }
            b'-' if rest.starts_with(b"-----BEGIN ") => pem(rest).map(|n| (n, "private-key")),
            _ => None,
        }
    }
}

/// How many bytes from `from` on satisfy `is`.
fn run(bytes: &[u8], from: usize, is: impl Fn(u8) -> bool) -> usize {
    bytes[from..].iter().take_while(|b| is(**b)).count()
}

/// `sk-` inside `task-list-...` is no key. A written escape such as `\n` also ends a word.
fn starts_a_word(hay: &[u8], i: usize, in_word: impl Fn(u8) -> bool) -> bool {
    i == 0
        || !in_word(hay[i - 1])
        || (i >= 2 && hay[i - 2] == b'\\' && matches!(hay[i - 1], b'n' | b'r' | b't'))
}

fn position(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// A private key block. Without its end line it runs to the end of the text.
fn pem(rest: &[u8]) -> Option<usize> {
    let header = &rest[11..rest.len().min(11 + 64)];
    let close = position(header, b"-----")?;
    position(&header[..close], b"PRIVATE KEY")?;
    let body = 11 + close + 5;
    let end = position(&rest[body..], b"-----END ").and_then(|at| {
        let after = body + at + 9;
        position(&rest[after..], b"-----").map(|t| after + t + 5)
    });
    Some(end.unwrap_or(rest.len()))
}

fn replaced(hay: &[u8], found: &[Found]) -> Vec<u8> {
    let mut out = Vec::with_capacity(hay.len());
    let mut last = 0;
    for f in found {
        out.extend_from_slice(&hay[last..f.start]);
        out.extend_from_slice(b"[REDACTED:");
        out.extend_from_slice(f.format.as_bytes());
        out.push(b']');
        last = f.end;
    }
    out.extend_from_slice(&hay[last..]);
    out
}

/// Redaction of bytes that arrive in blocks.
pub struct Stream<'a> {
    redactor: &'a Redactor,
    held: Vec<u8>,
    changed: bool,
}

impl Stream<'_> {
    pub fn push(&mut self, block: &[u8], out: &mut impl Write) -> io::Result<()> {
        self.held.extend_from_slice(block);
        if self.held.len() <= OVERLAP {
            return Ok(());
        }
        let limit = self.held.len() - OVERLAP;
        let found = self.redactor.find(&self.held);
        // Cut after a byte that no token holds; `\` belongs to the escape that follows it.
        let in_token = |b: &u8| b.is_ascii_alphanumeric() || b"_-.\\".contains(b);
        let mut cut = self.held[..limit]
            .iter()
            .rposition(|b| !in_token(b))
            .map_or(0, |i| i + 1);
        if let Some(open) = found.iter().find(|f| f.start < cut && cut < f.end) {
            cut = open.start;
        }
        if cut == 0 {
            if self.held.len() < MAX_HOLD {
                return Ok(());
            }
            // ponytail: something above MAX_HOLD is cut in two; no secret is that long.
            cut = found
                .iter()
                .find(|f| f.start < limit && limit < f.end)
                .map_or(limit, |f| f.end);
        }
        self.emit(cut, &found, out)
    }

    /// Writes the rest. True when anything was replaced.
    pub fn finish(mut self, out: &mut impl Write) -> io::Result<bool> {
        let found = self.redactor.find(&self.held);
        self.emit(self.held.len(), &found, out)?;
        Ok(self.changed)
    }

    fn emit(&mut self, cut: usize, found: &[Found], out: &mut impl Write) -> io::Result<()> {
        let inside = found.partition_point(|f| f.end <= cut);
        self.changed |= inside > 0;
        out.write_all(&replaced(&self.held[..cut], &found[..inside]))?;
        self.held.drain(..cut);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "wb-test-api-key-0001";

    /// One made-up value per format, built at run time so that no scanner finds one in the source.
    fn secrets() -> Vec<(String, &'static str)> {
        let a = |n: usize| "a1B2".repeat(n);
        vec![
            (format!("sk-ant-api03-{}", a(8)), "anthropic-key"),
            (format!("sk-proj-{}", a(8)), "provider-key"),
            (format!("AKIA{}", "ABCD1234".repeat(2)), "aws-key"),
            (format!("ghp_{}", a(9)), "github-token"),
            (format!("github_pat_{}", a(8)), "github-token"),
            (format!("eyJ{}.eyJ{}.{}", a(4), a(4), a(4)), "jwt"),
            (
                format!(
                    "-----BEGIN RSA {0} KEY-----\n{1}\n-----END RSA {0} KEY-----",
                    "PRIVATE",
                    a(64)
                ),
                "private-key",
            ),
            (KEY.to_owned(), "api-key"),
        ]
    }

    fn redactor() -> Redactor {
        Redactor::new(Some(KEY.to_owned()))
    }

    #[test]
    fn each_format_is_replaced_whole() {
        for (secret, format) in secrets() {
            let text = format!("before {secret} after");
            assert_eq!(
                redactor().text(&text),
                format!("before [REDACTED:{format}] after")
            );
        }
    }

    #[test]
    fn an_unterminated_private_key_is_replaced_to_the_end() {
        let text = format!("x -----BEGIN {} KEY-----\nabc", "PRIVATE");
        assert_eq!(redactor().text(&text), "x [REDACTED:private-key]");
    }

    #[test]
    fn ordinary_words_and_a_short_key_stay() {
        for text in [
            "task-manager-configuration-file-loader",
            "sk-short",
            "AKIA and ghp_ and eyJ.a.b",
            "-----BEGIN CERTIFICATE-----\nabc\n-----END CERTIFICATE-----",
            "no-secret wb-test",
        ] {
            assert_eq!(Redactor::new(Some("test".into())).text(text), text);
        }
    }

    #[test]
    fn a_line_built_to_be_read_again_and_again_takes_no_time() {
        let redactor = redactor();
        let start = std::time::Instant::now();
        for unit in ["eyJ", "eyJ-", "sk-", "-----BEGIN ", "github_pat_", "AKIA"] {
            redactor.text(&unit.repeat((1 << 20) / unit.len()));
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(20));
    }

    #[test]
    fn json_escapes_hide_nothing_in_strings_and_keys() {
        for (secret, format) in secrets() {
            // Every character written as `\u00XX`: the text holds no secret, the document does.
            let escaped: String = secret
                .chars()
                .map(|c| format!("\\u{:04x}", c as u32))
                .collect();
            let text = format!(r#"{{"{escaped}":["{escaped}",{{"in":"\n{escaped}"}}]}}"#);
            let mut value: Value = serde_json::from_str(&text).unwrap();
            redactor().json(&mut value);
            let out = value.to_string();
            assert!(
                !out.contains(&secret[..secret.len().min(12)]),
                "{format}: {out}"
            );
            assert_eq!(
                out.matches(&format!("[REDACTED:{format}]")).count(),
                3,
                "{out}"
            );
        }
    }

    #[test]
    fn a_secret_across_a_block_border_is_replaced() {
        for (secret, format) in secrets() {
            // The border between what a block emits and what it keeps falls on every byte of the
            // secret, with and without a byte to cut after.
            for filler in ["x ", "x"] {
                for split in 0..secret.len() {
                    let mut text = filler.repeat(5000 / filler.len());
                    text.push(' ');
                    let start = text.len();
                    text.push_str(&secret);
                    text.push(' ');
                    let border = start + split;
                    text.push_str(&"y".repeat(OVERLAP.saturating_sub(text.len() - border)));
                    let redactor = redactor();
                    let mut stream = redactor.stream();
                    let mut out = Vec::new();
                    let first = (border + OVERLAP).min(text.len());
                    stream.push(&text.as_bytes()[..first], &mut out).unwrap();
                    stream.push(&text.as_bytes()[first..], &mut out).unwrap();
                    assert!(stream.finish(&mut out).unwrap(), "{format} {split}");
                    let expected = text.replace(&secret, &format!("[REDACTED:{format}]"));
                    assert_eq!(
                        String::from_utf8(out).unwrap(),
                        expected,
                        "{format} {split}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_stream_gives_back_clean_text_unchanged_and_bounds_what_it_holds() {
        let redactor = redactor();
        let mut stream = redactor.stream();
        let mut out = Vec::new();
        let block = vec![b'a'; 64 * 1024];
        for _ in 0..20 {
            stream.push(&block, &mut out).unwrap();
            assert!(stream.held.len() <= MAX_HOLD + block.len());
        }
        assert!(!out.is_empty(), "a word without an end does not stay held");
        assert!(!stream.finish(&mut out).unwrap());
        assert_eq!(out, block.repeat(20));
    }
}
