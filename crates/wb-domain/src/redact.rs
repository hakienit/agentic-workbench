//! Redaction, shared by worker and daemon (docs/specs/WB-010-tasks.md 2.6 and 10.7): the formats of
//! 08 section 9, exact secrets also URL-encoded, and base64 of either. A net against accidents, not
//! against a hostile agent; only the daemon's redaction counts (10-C-7).

use std::borrow::Cow;
use std::io::{self, Write};

use serde_json::Value;

/// A block keeps this much back, so that a secret split over two blocks is seen whole.
const OVERLAP: usize = 4096;
/// Most a stream holds while a secret, or a word without an end, is still open.
const MAX_HOLD: usize = 1024 * 1024;
/// A shorter exact value is not replaced: it would replace ordinary words.
const MIN_SECRET: usize = 8;
/// The shortest run of base64 that is decoded.
const MIN_BASE64: usize = 16;
/// What a stream still sees of what it has written: this many characters of base64, within
/// `MAX_CONTEXT` bytes. A run that was cut in two is decoded from there, with what stood before.
const CONTEXT: usize = 256;
const MAX_CONTEXT: usize = 4096;

pub struct Redactor {
    /// Label and exact value.
    secrets: Vec<(String, Vec<u8>)>,
}

struct Found<'a> {
    start: usize,
    end: usize,
    format: &'a str,
}

impl Redactor {
    /// `key`: the value of `ANTHROPIC_API_KEY`, if set.
    pub fn new(key: Option<String>) -> Self {
        let key = key.filter(|k| k.len() >= MIN_SECRET);
        let secrets = key.map(|k| ("api-key".to_owned(), k.into_bytes()));
        Self {
            secrets: secrets.into_iter().collect(),
        }
    }

    /// `secrets`: label and exact value. Also finds the URL-encoded forms.
    /// `Err` holds the label of a secret that is too short to redact.
    pub fn with_secrets(secrets: Vec<(String, String)>) -> Result<Redactor, String> {
        let secrets = secrets.into_iter().map(|(label, value)| {
            if value.len() < MIN_SECRET {
                Err(label)
            } else {
                Ok((label, value.into_bytes()))
            }
        });
        Ok(Self {
            secrets: secrets.collect::<Result<_, _>>()?,
        })
    }

    pub fn text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let found = self.find(text.as_bytes());
        if found.is_empty() {
            return Cow::Borrowed(text);
        }
        // A match starts and ends next to ASCII, so the bytes stay UTF-8.
        Cow::Owned(String::from_utf8_lossy(&replaced(text.as_bytes(), &found)).into_owned())
    }

    /// Every string and every key of a parsed document, so that no escape hides a secret, and every
    /// number as it is written: a secret can be all digits. Such a number becomes a string.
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
            Value::Number(n) => {
                let written = n.to_string();
                if let Cow::Owned(clean) = self.text(&written) {
                    *value = Value::String(clean);
                }
            }
            Value::Null | Value::Bool(_) => {}
        }
    }

    pub fn stream(&self) -> Stream<'_> {
        // A written form is at most three times as long as the secret, and base64 of it a third more.
        let longest = self.secrets.iter().map(|(_, s)| s.len()).max();
        Stream {
            redactor: self,
            overlap: OVERLAP.max(4 * longest.unwrap_or(0)),
            held: Vec::new(),
            done: 0,
            changed: false,
        }
    }

    /// What is to be replaced, in order and without overlap.
    fn find<'a>(&'a self, hay: &[u8]) -> Vec<Found<'a>> {
        let mut found = self.plain(hay, false);
        found.extend(self.base64_runs(hay));
        found.sort_by_key(|f| f.start);
        let mut merged: Vec<Found<'a>> = Vec::with_capacity(found.len());
        for f in found {
            match merged.last_mut() {
                Some(last) if f.start < last.end => last.end = last.end.max(f.end),
                _ => merged.push(f),
            }
        }
        merged
    }

    /// The secrets and keys that stand in `hay` itself.
    fn plain<'a>(&'a self, hay: &[u8], decoded: bool) -> Vec<Found<'a>> {
        let mut found = Vec::new();
        let mut start = 0;
        // Up to here the key blocks after a cut-off end line are followed.
        let mut followed = 0;
        while start < hay.len() {
            match self.at(hay, start, decoded) {
                Some((len, format)) => {
                    let end = start + len;
                    found.push(Found { start, end, format });
                    // Added to what is found; the scan goes on at `end`, so that nothing found
                    // there before is lost.
                    if format == "private-key" && end > followed {
                        followed = end;
                        while let Some((start, len)) = eaten_block(hay, followed) {
                            followed = start + len;
                            let end = followed;
                            found.push(Found { start, end, format });
                        }
                    }
                    start = end;
                }
                None => start += 1,
            }
        }
        found
    }

    /// The characters of base64, of either alphabet, that encode a secret or a key. A run goes on
    /// over line breaks, and over spaces and tabs right after one.
    fn base64_runs(&self, hay: &[u8]) -> Vec<Found<'static>> {
        let mut found = Vec::new();
        // The six-bit values of a run, and where each one stands in `hay`.
        let (mut sixes, mut places) = (Vec::new(), Vec::new());
        let mut line_start = false;
        // The added byte ends the last run.
        for (i, &b) in hay.iter().chain(b".").enumerate() {
            if let Some(six) = six_bits(b) {
                sixes.push(six);
                places.push(i);
                line_start = false;
            } else if b == b'\n' || b == b'\r' {
                line_start = true;
            } else if !(line_start && (b == b' ' || b == b'\t')) {
                if sixes.len() >= MIN_BASE64 {
                    // Every alignment: a secret can begin at any place of a longer text.
                    for skip in 0..4 {
                        for m in self.plain(&decode(&sixes[skip..]), true) {
                            // Byte `n` stands in the characters `8n / 6` to `(8n + 7) / 6`.
                            found.push(Found {
                                start: places[skip + m.start * 8 / 6],
                                end: places[skip + (m.end * 8 - 1) / 6] + 1,
                                format: "base64",
                            });
                        }
                    }
                }
                sixes.clear();
                places.clear();
                line_start = false;
            }
        }
        found
    }

    /// Length and format of the secret that starts at `i`.
    fn at<'a>(&'a self, hay: &[u8], i: usize, decoded: bool) -> Option<(usize, &'a str)> {
        let rest = &hay[i..];
        let secrets = self.secrets.iter();
        let written =
            secrets.filter_map(|(label, s)| written(rest, s).map(|n| (n, label.as_str())));
        if let Some(longest) = written.max_by_key(|(n, _)| *n) {
            return Some(longest);
        }
        let token = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
        match rest[0] {
            b's' if rest.starts_with(b"sk-ant-") => {
                let n = run(rest, 7, token);
                (n >= 8).then_some((7 + n, "anthropic-key"))
            }
            b's' if rest.starts_with(b"sk-") && starts_a_key(hay, i, decoded) => {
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

/// Length of `secret` at the start of `rest`, written as it is or URL-encoded, in any mix.
fn written(rest: &[u8], secret: &[u8]) -> Option<usize> {
    if rest.starts_with(secret) {
        return Some(secret.len());
    }
    let hex = |b: u8| char::from(b).to_digit(16);
    let mut at = 0;
    for &want in secret {
        let escaped = match rest[at..] {
            [b'%', high, low, ..] => hex(high).zip(hex(low)).map(|(h, l)| h * 16 + l),
            _ => None,
        };
        at += match *rest.get(at)? {
            _ if escaped == Some(u32::from(want)) => 3,
            b if b == want => 1,
            b'+' if want == b' ' => 1,
            _ => return None,
        };
    }
    Some(at)
}

/// The value of a character of base64, in the standard or the URL alphabet.
fn six_bits(b: u8) -> Option<u8> {
    Some(match b {
        b'A'..=b'Z' => b - b'A',
        b'a'..=b'z' => b - b'a' + 26,
        b'0'..=b'9' => b - b'0' + 52,
        b'+' | b'-' => 62,
        b'/' | b'_' => 63,
        _ => return None,
    })
}

/// The whole bytes of these six-bit values.
fn decode(sixes: &[u8]) -> Vec<u8> {
    let (mut bits, mut have) = (0u32, 0);
    let mut out = Vec::with_capacity(sixes.len() * 3 / 4);
    for &six in sixes {
        bits = (bits << 6) | u32::from(six);
        have += 6;
        if have >= 8 {
            have -= 8;
            // The higher bits were taken before.
            out.push((bits >> have) as u8);
        }
    }
    out
}

/// How many bytes from `from` on satisfy `is`.
fn run(bytes: &[u8], from: usize, is: impl Fn(u8) -> bool) -> usize {
    bytes[from..].iter().take_while(|b| is(**b)).count()
}

/// In decoded bytes the byte before can be what another alignment left, so only two letters or
/// digits make `sk-` a part of a word.
fn starts_a_key(hay: &[u8], i: usize, decoded: bool) -> bool {
    if decoded {
        !(i >= 2 && hay[i - 2..i].iter().all(u8::is_ascii_alphanumeric))
    } else {
        starts_a_word(hay, i, |b| b.is_ascii_alphanumeric())
    }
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

/// The private key block that opens inside the dashes which closed another one before `close`: of a
/// cut-off end line, the dashes found are those of the next opening line. Start and length.
fn eaten_block(hay: &[u8], close: usize) -> Option<(usize, usize)> {
    (close.saturating_sub(5)..close).find_map(|at| {
        let rest = &hay[at..];
        let len = rest.starts_with(b"-----BEGIN ").then(|| pem(rest))??;
        Some((at, len))
    })
}

fn replaced(hay: &[u8], found: &[Found<'_>]) -> Vec<u8> {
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
    /// What a block keeps back.
    overlap: usize,
    /// The context, which is written already, and then what is still to be written.
    held: Vec<u8>,
    /// Bytes of `held` that are context.
    done: usize,
    changed: bool,
}

impl Stream<'_> {
    pub fn push(&mut self, block: &[u8], out: &mut impl Write) -> io::Result<()> {
        self.held.extend_from_slice(block);
        if self.held.len() - self.done <= self.overlap {
            return Ok(());
        }
        let limit = self.held.len() - self.overlap;
        let found = self.redactor.find(&self.held);
        // Cut after a byte that no token holds; `\` belongs to the escape that follows it.
        let in_token = |b: &u8| b.is_ascii_alphanumeric() || b"_-.\\".contains(b);
        let mut cut = self.held[self.done..limit]
            .iter()
            .rposition(|b| !in_token(b))
            .map_or(self.done, |i| self.done + i + 1);
        if let Some(open) = found.iter().find(|f| f.start < cut && cut < f.end) {
            cut = open.start.max(self.done);
        }
        if cut == self.done {
            if self.held.len() - self.done < MAX_HOLD {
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

    fn emit(&mut self, cut: usize, found: &[Found<'_>], out: &mut impl Write) -> io::Result<()> {
        // A match inside the context was replaced before. One that reaches out of it, which was too
        // long to be seen then, is replaced from here on.
        let done = self.done;
        let first = found.partition_point(|f| f.end <= done);
        let inside = found.partition_point(|f| f.end <= cut);
        let new: Vec<Found<'_>> = found[first..inside]
            .iter()
            .map(|f| Found {
                start: f.start.saturating_sub(done),
                end: f.end - done,
                format: f.format,
            })
            .collect();
        self.changed |= !new.is_empty();
        out.write_all(&replaced(&self.held[done..cut], &new))?;
        let mut seen = 0;
        self.done = self.held[..cut]
            .iter()
            .rev()
            .take(MAX_CONTEXT)
            .take_while(|b| {
                let more = seen < CONTEXT;
                seen += usize::from(six_bits(**b).is_some());
                more
            })
            .count();
        self.held.drain(..cut - self.done);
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
        let units = [
            "eyJ",
            "eyJ-",
            "sk-",
            "-----BEGIN ",
            // Every block after a cut-off end line.
            concat!("-----BEGIN PRIVATE", " KEY----------END "),
            "github_pat_",
            "AKIA",
            // Runs of base64: one long, one over many lines, many short ones.
            "A",
            "ZXlK",
            "abcd\n",
            "abcdefghijklmnop.",
        ];
        for unit in units {
            redactor.text(&unit.repeat((1 << 20) / unit.len()));
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(20));
    }

    #[test]
    fn a_secret_of_digits_is_no_number_in_a_document() {
        let secret = vec![("pin".into(), "4815162342481516".into())];
        let redactor = Redactor::with_secrets(secret).ok().unwrap();
        let text = r#"{"a":[4815162342481516,-4815162342481516,4815162342481516.0,48151623,2.5]}"#;
        let mut value: Value = serde_json::from_str(text).unwrap();
        redactor.json(&mut value);
        assert_eq!(
            value.to_string(),
            r#"{"a":["[REDACTED:pin]","-[REDACTED:pin]","[REDACTED:pin].0",48151623,2.5]}"#
        );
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

    /// Made here: `wb-domain` has no base64 crate. `wb-daemon` checks the decoder against one.
    fn base64(bytes: &[u8], url: bool) -> String {
        let last: &[u8] = if url { b"-_" } else { b"+/" };
        let alphabet: Vec<u8> = (b'A'..=b'Z')
            .chain(b'a'..=b'z')
            .chain(b'0'..=b'9')
            .chain(last.iter().copied())
            .collect();
        let mut out = String::new();
        for part in bytes.chunks(3) {
            let value = (0..3).fold(0u32, |v, i| v << 8 | u32::from(*part.get(i).unwrap_or(&0)));
            for i in 0..4 {
                if i <= part.len() {
                    out.push(char::from(alphabet[(value >> (18 - 6 * i) & 63) as usize]));
                } else if !url {
                    out.push('=');
                }
            }
        }
        out
    }

    #[test]
    fn base64_of_a_secret_or_a_key_is_replaced_at_every_offset_in_both_alphabets() {
        for (secret, format) in secrets() {
            // Around the secret: bytes that also give `+` and `/`, and a byte that ends a word.
            for (offset, url) in (0..6).flat_map(|o| [(o, false), (o, true)]) {
                let plain = format!("{}{secret} \u{fb}\u{ff}>>>???", ":".repeat(offset));
                let coded = base64(plain.as_bytes(), url);
                let out = redactor().text(&format!("see: {coded} end")).into_owned();
                assert_eq!(
                    out,
                    format!("see: {} end", cut_out(&coded, offset, secret.len())),
                    "{format} {offset} {url}"
                );
            }
        }
    }

    /// `coded` with the characters that encode the bytes `start..start + len` replaced.
    fn cut_out(coded: &str, start: usize, len: usize) -> String {
        let (first, last) = (start * 8 / 6, ((start + len) * 8 - 1) / 6);
        format!("{}[REDACTED:base64]{}", &coded[..first], &coded[last + 1..])
    }

    /// A run can begin before the encoded value: a word on the line before, a path.
    #[test]
    fn base64_glued_to_other_characters_is_still_read() {
        for (secret, format) in secrets() {
            // A JWT is asked for at the start of a word, also in decoded bytes.
            if format == "jwt" {
                continue;
            }
            let coded = base64(format!("{secret};;").as_bytes(), true);
            for glued in 1..=9 {
                let before = &"Pa/th+Ab1"[..glued];
                let out = redactor().text(&format!("{before}{coded}")).into_owned();
                let expected = format!("{before}{}", cut_out(&coded, 0, secret.len()));
                assert_eq!(out, expected, "{format} {glued}");
            }
        }
    }

    #[test]
    fn a_key_and_base64_that_share_characters_are_both_replaced() {
        let key = secrets().remove(0).0;
        let coded = base64(format!(";;{KEY};;").as_bytes(), true);
        let out = redactor()
            .text(&format!("x abc/{key}/{coded} y"))
            .into_owned();
        let expected = format!(
            "x abc/[REDACTED:anthropic-key]/{} y",
            cut_out(&coded, 2, KEY.len())
        );
        assert_eq!(out, expected);
        // A run that is a key from its first character: one match, not two.
        let glued = format!("sk-ant-{}", base64(format!(";;{KEY};;").as_bytes(), true));
        assert_eq!(redactor().text(&glued), "[REDACTED:anthropic-key]");
    }

    #[test]
    fn base64_over_several_lines_is_one_run() {
        for (secret, format) in secrets() {
            let coded = base64(format!("key={secret};").as_bytes(), false);
            for end in ["\n", "\r\n"] {
                let lines: Vec<&str> = coded
                    .as_bytes()
                    .chunks(10)
                    .map(|c| std::str::from_utf8(c).unwrap())
                    .collect();
                let text = format!(".\n{}{end}.", lines.join(end));
                let out = redactor().text(&text).into_owned();
                let out: String = out.chars().filter(|c| !"\r\n".contains(*c)).collect();
                assert_eq!(
                    out,
                    format!(".{}.", cut_out(&coded, 4, secret.len())),
                    "{format}"
                );
            }
        }
    }

    /// Words of the base64 alphabet only, one per line: all of them are one run.
    fn file_list(lines: usize) -> String {
        (0..lines)
            .map(|i| format!("src/module/file{i}\n"))
            .collect()
    }

    #[test]
    fn a_match_takes_no_line_of_its_run_but_its_own_characters() {
        // 24 bytes: no padding, so the list after it is the same run.
        let secret = "planted-value-0123456789";
        let redactor = Redactor::with_secrets(vec![("s".into(), secret.into())])
            .ok()
            .unwrap();
        let coded = base64(secret.as_bytes(), false);
        let (before, after) = (file_list(500), file_list(500));
        let text = format!("{before}{coded}\n{after}");
        assert_eq!(
            redactor.text(&text),
            format!("{before}[REDACTED:base64]\n{after}")
        );
        // Also when the run ends with the line break at the end of the text.
        let out = redactor.text(&format!("{coded}\n")).into_owned();
        assert_eq!(out, "[REDACTED:base64]\n");
    }

    #[test]
    fn an_indented_wrapped_private_key_is_replaced_whole() {
        let pem = secrets().remove(6).0;
        let coded = base64(pem.as_bytes(), false);
        let body = coded.trim_end_matches('=');
        let padding = &coded[body.len()..];
        for indent in ["    ", "\t", "  \t "] {
            for end in ["\n", "\r\n"] {
                let lines: Vec<&str> = coded
                    .as_bytes()
                    .chunks(64)
                    .map(|c| std::str::from_utf8(c).unwrap())
                    .collect();
                let wrapped = lines.join(&format!("{end}{indent}"));
                let text = format!("key: |{end}{indent}{wrapped}{end}next: x");
                let out = redactor().text(&text).into_owned();
                // The padding is no part of a run; a line break may stand before it.
                let kept: String = out.chars().filter(|c| !" \t\r\n".contains(*c)).collect();
                assert_eq!(
                    kept,
                    format!("key:|[REDACTED:base64]{padding}next:x"),
                    "{out}"
                );
            }
        }
    }

    #[test]
    fn base64_of_a_css_class_is_no_key() {
        for offset in 0..6 {
            let css = format!(
                "{}.task-list-item-checkbox-container {{ margin: 0 }}",
                " ".repeat(offset)
            );
            let coded = base64(css.as_bytes(), false);
            assert_eq!(redactor().text(&coded), coded.as_str(), "{offset}");
        }
        // In decoded bytes one letter before `sk-` can be left over; two make a word.
        let key = secrets().remove(1).0;
        for (before, is_key) in [("a", true), ("ab", false), (";b", true), ("a;", true)] {
            let coded = base64(format!("{before}{key};;").as_bytes(), false);
            assert_eq!(
                redactor().text(&coded) != coded.as_str(),
                is_key,
                "{before}"
            );
        }
    }

    /// `text` pushed in blocks of `size`.
    fn in_blocks(redactor: &Redactor, text: &str, size: usize) -> String {
        let mut stream = redactor.stream();
        let mut out = Vec::new();
        for block in text.as_bytes().chunks(size) {
            stream.push(block, &mut out).unwrap();
        }
        stream.finish(&mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    /// Two key blocks, the end line of the first cut off in the ways that make its closing dashes
    /// those of the second.
    fn after_a_cut_off_end_line(body: &str) -> Vec<String> {
        let begin = format!("-----BEGIN {} KEY-----\n", "PRIVATE");
        let end = format!("-----END {} KEY-----", "PRIVATE");
        ["", "PRIVATE \n", "PRIVATE KEY\n", "PRIVATE KEY---", "\n"]
            .iter()
            .map(|cut| format!("{begin}AAAA\n-----END {cut}{begin}{body}{end}\nafter"))
            .collect()
    }

    #[test]
    fn a_key_after_a_cut_off_end_line_is_replaced() {
        for text in after_a_cut_off_end_line("SECONDBODY\n") {
            assert_eq!(
                redactor().text(&text),
                "[REDACTED:private-key]\nafter",
                "{text}"
            );
        }
        // A block that is no private key stays; the cut-off key before it goes.
        let text = format!(
            "-----BEGIN {} KEY-----\nAAAA\n-----END \n-----BEGIN CERTIFICATE-----\nBBBB",
            "PRIVATE"
        );
        assert_eq!(
            redactor().text(&text),
            "[REDACTED:private-key]BEGIN CERTIFICATE-----\nBBBB"
        );
    }

    #[test]
    fn a_key_after_a_cut_off_end_line_is_replaced_in_a_stream() {
        let redactor = redactor();
        for text in after_a_cut_off_end_line(&"SECONDBODY\n".repeat(500)) {
            let text = format!("{}{text}{}", "w ".repeat(3000), " z".repeat(3000));
            // The large blocks cut far behind the second opening line.
            for size in [61, 4097, 9000, 100_000] {
                let out = in_blocks(&redactor, &text, size);
                assert!(!out.contains("SECONDBODY"), "{size}");
                assert_eq!(out, redactor.text(&text).as_ref(), "{size}");
            }
        }
    }

    #[test]
    fn a_text_and_the_same_text_in_small_blocks_give_the_same_result() {
        let redactor = redactor();
        let pem = base64(secrets().remove(6).0.as_bytes(), false);
        let indented: String = pem
            .as_bytes()
            .chunks(64)
            .map(|c| format!("    {}\n", std::str::from_utf8(c).unwrap()))
            .collect();
        let key = base64(format!("key={KEY};").as_bytes(), false);
        let css = base64(b".task-list-item-checkbox-container { margin: 0 }", false);
        let mut text = file_list(300);
        for (secret, _) in secrets() {
            text.push_str(&format!("{secret} and {}\n", file_list(20)));
        }
        text.push_str(&format!("{key}\n{}key: |\n{indented}", file_list(300)));
        text.push_str(&format!("{css}\n{}", "Zm9v+YmFy/".repeat(600)));
        text.push_str(&format!("{key}{}\n", "Zm9v+YmFy/".repeat(600)));
        let expected = redactor.text(&text).into_owned();
        assert!(expected.matches("[REDACTED:").count() >= 10);
        for size in [7, 61, 1000, 4096, 4097, 8000] {
            assert_eq!(in_blocks(&redactor, &text, size), expected, "{size}");
        }
    }

    #[test]
    fn a_short_secret_at_the_end_of_a_long_run_is_found_at_every_cut() {
        let secret = "pw-12345";
        let redactor = Redactor::with_secrets(vec![("s".into(), secret.into())])
            .ok()
            .unwrap();
        let coded = base64(secret.as_bytes(), false);
        let coded = coded.trim_end_matches('=');
        // The characters that stand after it on its line end with a byte the stream may cut after.
        for tail in ["+", "/abc+", "\n"] {
            let head = "Zm9v+YmFy/".repeat(500);
            let text = format!("{head}{coded}{tail} {}", "z ".repeat(3000));
            let expected = redactor.text(&text).into_owned();
            assert!(expected.contains("[REDACTED:base64]"), "{tail:?}");
            // Where the first push ends decides where the stream cuts.
            for end in head.len() - 8..head.len() + coded.len() + tail.len() + 8 {
                let first = end + OVERLAP;
                let mut stream = redactor.stream();
                let mut out = Vec::new();
                stream.push(&text.as_bytes()[..first], &mut out).unwrap();
                stream.push(&text.as_bytes()[first..], &mut out).unwrap();
                stream.finish(&mut out).unwrap();
                assert_eq!(String::from_utf8(out).unwrap(), expected, "{tail:?} {end}");
            }
        }
    }

    #[test]
    fn a_long_unbroken_run_in_small_blocks_takes_no_time() {
        let redactor = redactor();
        let text = "Ab1+Cd2/".repeat(1 << 17);
        let start = std::time::Instant::now();
        assert_eq!(in_blocks(&redactor, &text, 16 * 1024), text);
        assert!(start.elapsed() < std::time::Duration::from_secs(60));
    }

    #[test]
    fn base64_without_a_secret_stays_and_a_run_has_at_least_16_characters() {
        let ordinary = base64(b"just some ordinary text, long enough to be decoded", false);
        assert_eq!(redactor().text(&ordinary), ordinary);
        let redactor = |value: &str| {
            Redactor::with_secrets(vec![("s".into(), value.into())])
                .ok()
                .unwrap()
        };
        // 12 bytes give 16 characters, 11 give 15.
        for (secret, replaced) in [("Ab1.Cd2.Ef3.", true), ("Ab1.Cd2.Ef3", false)] {
            let coded = base64(secret.as_bytes(), true);
            assert_eq!(redactor(secret).text(&coded) != coded.as_str(), replaced);
        }
    }

    #[test]
    fn a_secret_is_replaced_in_every_url_encoded_form() {
        let secret = "p@ss word/+=&%25-é~1";
        let redactor = Redactor::with_secrets(vec![("token".into(), secret.into())])
            .ok()
            .unwrap();
        let encoded = |upper: bool, keep: &str, space: &str| -> String {
            secret
                .bytes()
                .map(|b| match b {
                    b' ' if !space.is_empty() => space.to_owned(),
                    b if b.is_ascii_alphanumeric() || keep.as_bytes().contains(&b) => {
                        char::from(b).to_string()
                    }
                    b if upper => format!("%{b:02X}"),
                    b => format!("%{b:02x}"),
                })
                .collect()
        };
        for form in [
            secret.to_owned(),
            encoded(true, "-~", ""),
            encoded(false, "-~", ""),
            // As a form sends it, and as a part of a URL leaves some marks.
            encoded(true, "-~", "+"),
            encoded(false, "-~!'()*@/+=&", ""),
            encoded(true, "", ""),
        ] {
            let text = format!("?t={form}&n=1");
            assert_eq!(redactor.text(&text), "?t=[REDACTED:token]&n=1", "{form}");
        }
        assert_eq!(redactor.text("p%40ss word"), "p%40ss word");
    }

    #[test]
    fn the_longest_secret_at_a_place_wins_and_a_short_one_is_refused() {
        let pair = |label: &str, value: &str| (label.to_owned(), value.to_owned());
        let redactor = Redactor::with_secrets(vec![
            pair("short", "abcdefgh"),
            pair("long", "abcdefgh-ijkl"),
        ])
        .ok()
        .unwrap();
        assert_eq!(redactor.text("abcdefgh-ijkl"), "[REDACTED:long]");
        let refused = Redactor::with_secrets(vec![pair("a", "12345678"), pair("b", "1234567")]);
        assert_eq!(refused.err(), Some("b".to_owned()));
    }

    #[test]
    fn a_stream_finds_written_forms_across_a_block_border() {
        // Longer than what a block keeps back for the known formats.
        let long = "Ab1+Cd2/".repeat(700);
        let redactor = Redactor::with_secrets(vec![("long".into(), long.clone())])
            .ok()
            .unwrap();
        let wrapped: String = base64(long.as_bytes(), false)
            .as_bytes()
            .chunks(76)
            .map(|c| format!("{}\n", std::str::from_utf8(c).unwrap()))
            .collect();
        let url = long.replace('+', "%2B").replace('/', "%2f");
        for form in [long.clone(), wrapped, url] {
            let text = format!("{} {form} {}", "w ".repeat(3000), "z ".repeat(9000));
            let expected = redactor.text(&text).into_owned();
            assert!(expected.contains("[REDACTED:") && expected.len() < text.len() - 4000);
            // The border of the first block falls on many places of the form.
            for split in (0..form.len()).step_by(97) {
                let first = (6001 + split + OVERLAP).min(text.len());
                let mut stream = redactor.stream();
                let mut out = Vec::new();
                stream.push(&text.as_bytes()[..first], &mut out).unwrap();
                stream.push(&text.as_bytes()[first..], &mut out).unwrap();
                assert!(stream.finish(&mut out).unwrap());
                assert_eq!(String::from_utf8(out).unwrap(), expected, "{split}");
            }
        }
    }

    #[test]
    fn a_stream_finds_base64_inside_a_long_run_at_every_border() {
        let secret = secrets().remove(1).0;
        let coded = base64(format!("key={secret};").as_bytes(), false);
        // Plain data before and after, with the characters a block may be cut after.
        let data = "Zm9v+YmFy/".repeat(600);
        for wrap in ["", "\n"] {
            let coded = coded.replace('c', &format!("c{wrap}"));
            let text = format!("{data}{coded}{data}");
            for split in 0..coded.len() {
                let first = (data.len() + split + OVERLAP).min(text.len());
                let redactor = redactor();
                let mut stream = redactor.stream();
                let mut out = Vec::new();
                stream.push(&text.as_bytes()[..first], &mut out).unwrap();
                stream.push(&text.as_bytes()[first..], &mut out).unwrap();
                assert!(stream.finish(&mut out).unwrap(), "{split}");
                let out = String::from_utf8(out).unwrap();
                assert!(out.contains("[REDACTED:base64]"), "{split}");
                assert!(!out.contains(&coded[..12]), "{split}");
                assert!(!out.contains(&coded[coded.len() - 12..]), "{split}");
            }
        }
    }
}
