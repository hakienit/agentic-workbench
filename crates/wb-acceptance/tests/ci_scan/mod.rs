//! Shared by `ci02_modules.rs` and `ci03_writers.rs` (WB-003 Q-05): a small Rust lexer and the
//! walk of the real tree. A test file includes it with `mod ci_scan;`. Not a test target.
//!
//! The checks are text checks (docs/p0/02 section 4: "grep"). `mask` blanks comments (and, on
//! request, string contents; a raw identifier `r#name` reads as `name`) so a doc comment that names `axum` or `wb_store::projects::...` never
//! counts, and every byte keeps its line, so a violation names the right line.
#![allow(
    dead_code,
    reason = "each test file that includes this module uses a subset"
)]

use std::path::{Path, PathBuf};

/// The repository root.
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Every `.rs` file under `crates/` as (repo-relative path with `/`, text), sorted by path. That
/// includes `build.rs`, `benches/` and `examples/`. Only the cargo output directory
/// `crates/<crate>/target` is skipped, never another directory that happens to be named `target`
/// (a `src/target/` module is source). Unreadable input fails the test: scanning nothing must
/// never pass.
pub fn rust_files(root: &Path) -> Vec<(String, String)> {
    // `depth` 0 lists `crates/`, so its entries are the crates and `depth` 1 lists one crate.
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
            .map(|e| e.expect("directory entry").path())
            .collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                let cargo_output = depth == 1 && p.file_name().is_some_and(|n| n == "target");
                if !cargo_output {
                    walk(&p, depth + 1, out);
                }
            } else if p.extension().is_some_and(|e| e == "rs") {
                out.push(p);
            }
        }
    }
    let mut paths = Vec::new();
    walk(&root.join("crates"), 0, &mut paths);
    assert!(!paths.is_empty(), "no .rs file under crates/");
    paths
        .iter()
        .map(|p| {
            let rel = p
                .strip_prefix(root)
                .expect("under root")
                .to_string_lossy()
                .replace('\\', "/");
            let text = std::fs::read_to_string(p)
                .unwrap_or_else(|e| panic!("cannot read {}: {e}", p.display()));
            (rel, text)
        })
        .collect()
}

/// A copy of `files` with `text` put before the first line of `path` (a new file when absent), so
/// line `n` of `text` is line `n` of the result.
pub fn with_text(files: &[(String, String)], path: &str, text: &str) -> Vec<(String, String)> {
    let mut out = files.to_vec();
    match out.iter_mut().find(|(p, _)| p == path) {
        Some((_, t)) => *t = format!("{text}\n{t}"),
        None => out.push((path.to_string(), text.to_string())),
    }
    out
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn blank(c: char) -> char {
    if c == '\n' { '\n' } else { ' ' }
}

/// `src` with comments blanked. String and char literal contents are blanked too unless
/// `keep_strings`. Newlines stay, so line numbers are unchanged.
pub fn mask(src: &str, keep_strings: bool) -> String {
    let c: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        let next = c.get(i + 1).copied();
        if ch == '/' && next == Some('/') {
            while i < c.len() && c[i] != '\n' {
                out.push(' ');
                i += 1;
            }
        } else if ch == '/' && next == Some('*') {
            let mut depth = 0;
            while i < c.len() {
                if c[i] == '/' && c.get(i + 1) == Some(&'*') {
                    depth += 1;
                    out.push_str("  ");
                    i += 2;
                } else if c[i] == '*' && c.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    out.push_str("  ");
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    out.push(blank(c[i]));
                    i += 1;
                }
            }
        } else if is_ident_start(ch) {
            let start = i;
            while i < c.len() && is_ident_char(c[i]) {
                i += 1;
            }
            let word: String = c[start..i].iter().collect();
            // A raw identifier `r#name` is the identifier `name`: blank the `r#`.
            if word == "r"
                && c.get(i) == Some(&'#')
                && c.get(i + 1).copied().is_some_and(is_ident_start)
            {
                out.push_str("  ");
                i += 1;
                continue;
            }
            out.push_str(&word);
            // A string prefix: r"..", r#".."#, b"..", br"..", c"..", cr"..".
            if matches!(word.as_str(), "r" | "b" | "br" | "c" | "cr") {
                let raw = word.ends_with('r');
                let mut hashes = 0;
                let mut j = i;
                while raw && c.get(j) == Some(&'#') {
                    hashes += 1;
                    j += 1;
                }
                if c.get(j) == Some(&'"') {
                    for ch in &c[i..j] {
                        out.push(*ch);
                    }
                    i = string_body(&c, j, raw, hashes, keep_strings, &mut out);
                }
            }
        } else if ch == '"' {
            i = string_body(&c, i, false, 0, keep_strings, &mut out);
        } else if ch == '\'' {
            // A char literal ('a', '\n', '\u{..}', '"') or a lifetime ('a). After a backslash the
            // closing quote is at `i + 3` or later: `i + 2` is the escaped char, which may be `'`.
            let close = if next == Some('\\') {
                (i + 3..c.len().min(i + 12)).find(|&k| c[k] == '\'')
            } else if c.get(i + 2) == Some(&'\'') {
                Some(i + 2)
            } else {
                None
            };
            match close {
                Some(k) => {
                    out.push('\'');
                    for ch in &c[i + 1..k] {
                        out.push(if keep_strings { *ch } else { blank(*ch) });
                    }
                    out.push('\'');
                    i = k + 1;
                }
                None => {
                    out.push('\'');
                    i += 1;
                }
            }
        } else {
            out.push(ch);
            i += 1;
        }
    }
    out
}

/// Writes the string that opens with the quote at `c[open]` and returns the index after it.
fn string_body(
    c: &[char],
    open: usize,
    raw: bool,
    hashes: usize,
    keep: bool,
    out: &mut String,
) -> usize {
    out.push('"');
    let mut i = open + 1;
    while i < c.len() {
        if !raw && c[i] == '\\' && i + 1 < c.len() {
            for ch in &c[i..i + 2] {
                out.push(if keep { *ch } else { blank(*ch) });
            }
            i += 2;
        } else if c[i] == '"' && (0..hashes).all(|k| c.get(i + 1 + k) == Some(&'#')) {
            out.push('"');
            for _ in 0..hashes {
                out.push('#');
            }
            return i + 1 + hashes;
        } else {
            out.push(if keep { c[i] } else { blank(c[i]) });
            i += 1;
        }
    }
    i
}

/// One token of masked text: an identifier (or number), `::`, or one other non-space char.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tok {
    pub text: String,
    pub line: usize,
}

pub fn tokens(masked: &str) -> Vec<Tok> {
    let c: Vec<char> = masked.chars().collect();
    let (mut out, mut line, mut i) = (Vec::new(), 1, 0);
    while i < c.len() {
        let ch = c[i];
        if ch == '\n' {
            line += 1;
            i += 1;
        } else if ch.is_whitespace() {
            i += 1;
        } else if is_ident_char(ch) {
            let start = i;
            while i < c.len() && is_ident_char(c[i]) {
                i += 1;
            }
            out.push(Tok {
                text: c[start..i].iter().collect(),
                line,
            });
        } else if ch == ':' && c.get(i + 1) == Some(&':') {
            out.push(Tok {
                text: "::".to_string(),
                line,
            });
            i += 2;
        } else {
            out.push(Tok {
                text: ch.to_string(),
                line,
            });
            i += 1;
        }
    }
    out
}

/// Every path `a::b::c` in the tokens: its segments and the line of the first one. A leading
/// `::` is dropped. A `<...>` turbofish or a call ends the path.
pub fn paths(toks: &[Tok]) -> Vec<(usize, Vec<String>)> {
    let ident = |t: &Tok| t.text.chars().next().is_some_and(is_ident_start);
    let mut out = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        if !ident(&toks[i]) {
            i += 1;
            continue;
        }
        let (line, mut segs) = (toks[i].line, vec![toks[i].text.clone()]);
        i += 1;
        while i + 1 < toks.len() && toks[i].text == "::" && ident(&toks[i + 1]) {
            segs.push(toks[i + 1].text.clone());
            i += 2;
        }
        out.push((line, segs));
    }
    out
}
