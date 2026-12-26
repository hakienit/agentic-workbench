//! What git ignores (docs/specs/WB-010-tasks-ignored-files.md). Every `.gitignore` and
//! `info/exclude` is opened by the caller; the user's files are read here, and nothing else.
//!
//! The crate matches one pattern at a time. By itself it says "not ignored" where git ignores, so
//! the guards G1 to G6, G8 and G9 of section 3 stand in front of it: each hands over the same rule or ends
//! the attempt, none drops a line.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::FileTypeExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gix_ignore::glob::Pattern;
use gix_ignore::glob::pattern::{Case, Mode};
use gix_ignore::glob::wildmatch;
use rustix::io::Errno;

pub type Env<'a> = &'a dyn Fn(&str) -> Option<OsString>;

/// Of one ignore or configuration file.
pub const FILE_BYTES: usize = 256 * 1024;
const FILE_LINES: usize = 10_000;
/// Of one line of an ignore file.
const LINE_BYTES: usize = 1024;
/// Of the rules of one copy.
const COPY_BYTES: usize = 4 * 1024 * 1024;
const COPY_LINES: usize = 100_000;
const LEVELS: usize = 100;
/// G5: groups of `*` in one line. The work doubles with each, and at 64 the crate says "no match".
const STARS: usize = 12;

/// The configuration of the system. Unit tests do not read the one of this machine.
const SYSTEM_CONFIG: &str = if cfg!(test) {
    "/nonexistent/gitconfig"
} else {
    "/etc/gitconfig"
};

fn refused(what: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.into())
}

/// `e` with the file or folder that it is about, control characters escaped.
pub fn about(what: &Path, e: io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{what:?}: {e}"))
}

/// The content of an ignore or configuration file, inside the limit of one file.
pub fn read_file(from: File) -> io::Result<Vec<u8>> {
    let mut text = Vec::new();
    from.take(FILE_BYTES as u64 + 1).read_to_end(&mut text)?;
    if text.len() > FILE_BYTES {
        return Err(refused("a file of more than 256 KiB"));
    }
    Ok(text)
}

/// The lines of a file, inside the two limits that hold for every file.
fn lines(text: &[u8]) -> io::Result<Vec<&[u8]>> {
    if text.len() > FILE_BYTES {
        return Err(refused("a file of more than 256 KiB"));
    }
    let mut lines: Vec<&[u8]> = text.split(|&b| b == b'\n').collect();
    lines.pop_if(|last| last.is_empty());
    if lines.len() > FILE_LINES {
        return Err(refused("a file of more than 10,000 lines"));
    }
    Ok(lines)
}

/// G4, G5, G8 and G9: a line that the crate reads wrongly, too slowly, or not as every git does.
fn refused_line(line: &[u8]) -> Option<&'static str> {
    let stars = line
        .chunk_by(|a, b| (*a == b'*') == (*b == b'*'))
        .filter(|run| run[0] == b'*')
        .count();
    if stars > STARS {
        return Some("more than 12 groups of `*`");
    }
    // G8: after an escaped character in a set the crate forgets it as the start of a range.
    if line.windows(3).any(|w| w == b"-[:") {
        return Some("`-[:` is not supported");
    }
    if crosses_in_old_git(line) {
        return Some("`**` after another character is read differently by versions of git");
    }
    // G4: `[:` whose next `]` does not close a `:]`.
    let unclosed = line.windows(2).enumerate().any(|(at, w)| {
        let rest = &line[at + 2..];
        let closed = rest.iter().position(|&b| b == b']');
        w == b"[:" && !closed.is_some_and(|end| end > 0 && rest[end - 1] == b':')
    });
    unclosed.then_some("`[:` without `:]` is not supported")
}

/// G9: before 2.52, git matches a pattern with a slash from its first wildcard on. A `**` there
/// crosses folders although a literal character stands before it; newer git reads plain stars.
fn crosses_in_old_git(line: &[u8]) -> bool {
    // As git cuts it: no `!`, one CR at the end, then the spaces.
    let line = line.strip_prefix(b"!").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let end = line.iter().rposition(|&b| b != b' ').map_or(0, |at| at + 1);
    let line = &line[..end];
    // A slash at the end only says "folders": git compares the name alone then, in all versions.
    let has_slash = line.strip_suffix(b"/").unwrap_or(line).contains(&b'/');
    let line = line.strip_prefix(b"/").unwrap_or(line);
    let first = line.iter().position(|b| b"*?[\\".contains(b));
    has_slash
        && first.is_some_and(|at| {
            let stars = line[at..].iter().take_while(|&&b| b == b'*').count();
            let after = &line[at + stars..];
            stars > 1
                && at > 0
                && line[at - 1] != b'/'
                && (after.is_empty() || after.starts_with(b"/") || after.starts_with(b"\\/"))
        })
}

/// G3: a line of white space only is a name for git, and the crate drops it.
fn white_name(line: &[u8]) -> Option<Pattern> {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let end = line.iter().rposition(|&b| b != b' ').map_or(0, |at| at + 1);
    let (name, negated) = match line[..end].strip_prefix(b"!") {
        Some(name) => (name, Mode::NEGATIVE),
        None => (&line[..end], Mode::empty()),
    };
    (!name.is_empty() && name.iter().all(u8::is_ascii_whitespace)).then(|| Pattern {
        text: name.into(),
        mode: Mode::NO_SUB_DIR | negated,
        first_wildcard_pos: None,
    })
}

/// The patterns of an ignore file, and its number of lines.
fn patterns(text: &[u8]) -> io::Result<(Vec<Pattern>, usize)> {
    // G6.
    if text.contains(&0) {
        return Err(refused("a NUL byte"));
    }
    // G2: only the UTF-8 mark goes, once. The `\n` before every line keeps the crate from taking
    // other marks off.
    let lines = lines(text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(text))?;
    // A long token stands in a configuration file, and no line of one is matched.
    if lines.iter().any(|line| line.len() > LINE_BYTES) {
        return Err(refused("a line of more than 1 KiB"));
    }
    let mut found = Vec::new();
    for (number, &line) in (1..).zip(&lines) {
        if line.is_empty() || line.starts_with(b"#") {
            continue;
        }
        if let Some(why) = refused_line(line) {
            return Err(refused(format!("line {number}: {why}")));
        }
        match white_name(line) {
            Some(pattern) => found.push(pattern),
            None => {
                // G1: with `\n` behind it, a CR at the end of the file goes too.
                let one = [b"\n", line, b"\n"].concat();
                found.extend(gix_ignore::parse(&one, false).map(|(pattern, _, _)| pattern));
            }
        }
    }
    Ok((found, lines.len()))
}

/// What the last pattern that matches `path` says; `None`: none matches. `path` is relative to the
/// folder of the ignore file.
fn last_match(
    patterns: &[Pattern],
    path: &[u8],
    is_folder: bool,
    stopped: &dyn Fn() -> bool,
) -> io::Result<Option<bool>> {
    // Without it the crate compares a name pattern with the whole path.
    let basename = path.iter().rposition(|&b| b == b'/').map(|at| at + 1);
    for pattern in patterns.iter().rev() {
        // G7: one file of slow patterns against one entry can take minutes.
        if stopped() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if pattern.matches_repo_relative_path(
            path.into(),
            basename,
            Some(is_folder),
            Case::Sensitive,
            wildmatch::Mode::NO_MATCH_SLASH_LITERAL,
        ) {
            return Ok(Some(!pattern.is_negative()));
        }
    }
    Ok(None)
}

/// `place` as the patterns of a file in `folder` see it.
fn below_folder<'a>(place: &'a Path, folder: &Path) -> io::Result<&'a [u8]> {
    let rest = place.strip_prefix(folder);
    let rest = rest.map_err(|_| refused("a path outside the folder of its rules"))?;
    Ok(rest.as_os_str().as_bytes())
}

/// One `.gitignore`, or `info/exclude`.
struct Level {
    folder: PathBuf,
    patterns: Vec<Pattern>,
}

/// The rules of one repository: `info/exclude`, then each `.gitignore` from the top down.
#[derive(Clone)]
struct Set {
    top: PathBuf,
    levels: Vec<Arc<Level>>,
}

/// Bytes and lines of the rules of one copy so far.
#[derive(Default)]
struct Used {
    bytes: AtomicUsize,
    lines: AtomicUsize,
}

/// The rules that hold in one folder: one set for each repository on the way, the last one open.
/// All paths are relative to one folder, the top of the first set.
pub struct Rules {
    user: Arc<Vec<Pattern>>,
    sets: Vec<Set>,
    used: Arc<Used>,
    /// What the files of the user say that is not followed: lines for the log, no value in them.
    notes: Vec<String>,
}

impl Rules {
    /// The user's file of ignore rules, as the configuration of the system and of the user names
    /// it; no repository yet.
    pub fn of_user(env: Env) -> io::Result<Arc<Rules>> {
        Rules::of_files(Path::new(SYSTEM_CONFIG), env)
    }

    fn of_files(system: &Path, env: Env) -> io::Result<Arc<Rules>> {
        let absolute = |name| env(name).map(PathBuf::from).filter(|p| p.is_absolute());
        let home = absolute("HOME");
        let own = absolute("XDG_CONFIG_HOME")
            .or_else(|| home.as_ref().map(|home| home.join(".config")))
            .map(|folder| folder.join("git"));
        // As git: the last value wins.
        let files = [
            Some(system.to_owned()),
            own.as_ref().map(|own| own.join("config")),
            home.as_ref().map(|home| home.join(".gitconfig")),
        ];
        let mut excludes = None;
        let mut notes = Vec::new();
        for file in files.into_iter().flatten() {
            let Some(text) = owners_file(&file).map_err(|e| about(&file, e))? else {
                continue;
            };
            if mentions(&text, "include") {
                notes.push(format!(
                    "{file:?}: an include of git is not followed (the word \"include\")"
                ));
            }
            let keys = config(&text).map_err(|e| about(&file, e))?;
            for key in keys {
                if key.section == "core" && !key.sub && key.name == "excludesfile" {
                    excludes = Some((key.raw, file.clone()));
                }
            }
        }
        let named = match &excludes {
            Some((raw, from)) => {
                let path = excludes_path(raw.as_deref(), home.as_deref());
                Some((
                    path.map_err(|e| about(from, e))?,
                    // The path is a value of that file: it is not written.
                    format!("the ignore file that core.excludesFile of {from:?} names"),
                ))
            }
            None => own.map(|own| {
                let path = own.join("ignore");
                let called = format!("{path:?}");
                (path, called)
            }),
        };
        let mut rules = Rules {
            user: Arc::default(),
            sets: Vec::new(),
            used: Arc::default(),
            notes,
        };
        if let Some((path, called)) = named {
            let failed = |e: io::Error| io::Error::new(e.kind(), format!("{called}: {e}"));
            if let Some(text) = owners_file(&path).map_err(failed)? {
                rules.user = Arc::new(rules.counted(&text).map_err(failed)?);
            }
        }
        Ok(Arc::new(rules))
    }

    /// Of `of_user`: the lines that its caller logs.
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// The patterns of `text`, counted against the limits of one copy.
    fn counted(&self, text: &[u8]) -> io::Result<Vec<Pattern>> {
        let (found, lines) = patterns(text)?;
        let over = |used: &AtomicUsize, more: usize, max: usize| {
            used.fetch_add(more, Ordering::Relaxed) + more > max
        };
        if over(&self.used.bytes, text.len(), COPY_BYTES)
            || over(&self.used.lines, lines, COPY_LINES)
        {
            return Err(refused(
                "more than 4 MiB or 100,000 lines of ignore rules in one copy",
            ));
        }
        Ok(found)
    }

    /// `None`: the file has no pattern.
    fn level(&self, folder: &Path, text: &[u8]) -> io::Result<Option<Arc<Level>>> {
        if folder.components().count() > LEVELS {
            return Err(refused("ignore rules more than 100 folders deep"));
        }
        let patterns = self.counted(text)?;
        Ok((!patterns.is_empty()).then(|| {
            Arc::new(Level {
                folder: folder.to_owned(),
                patterns,
            })
        }))
    }

    fn with(&self, sets: Vec<Set>) -> Arc<Rules> {
        Arc::new(Rules {
            user: Arc::clone(&self.user),
            sets,
            used: Arc::clone(&self.used),
            notes: Vec::new(),
        })
    }

    /// A repository starts at `folder`. `exclude`: its `info/exclude`, empty if there is none.
    pub fn repository(self: &Arc<Rules>, folder: &Path, exclude: &[u8]) -> io::Result<Arc<Rules>> {
        let mut sets = self.sets.clone();
        sets.push(Set {
            top: folder.to_owned(),
            levels: self.level(folder, exclude)?.into_iter().collect(),
        });
        Ok(self.with(sets))
    }

    /// The `.gitignore` of `folder`.
    pub fn below(self: &Arc<Rules>, folder: &Path, text: &[u8]) -> io::Result<Arc<Rules>> {
        let Some(level) = self.level(folder, text)? else {
            return Ok(Arc::clone(self));
        };
        let mut sets = self.sets.clone();
        let open = sets.last_mut();
        open.ok_or_else(|| refused("ignore rules outside a repository"))?
            .levels
            .push(level);
        Ok(self.with(sets))
    }

    /// Whether one set says that `place` is ignored. In a set the nearest file with a match
    /// decides, the user's file last. `stopped` is asked before every pattern.
    pub fn ignored(
        &self,
        place: &Path,
        is_folder: bool,
        stopped: &dyn Fn() -> bool,
    ) -> io::Result<bool> {
        for set in &self.sets {
            let mut decided = None;
            for level in set.levels.iter().rev() {
                let path = below_folder(place, &level.folder)?;
                decided = last_match(&level.patterns, path, is_folder, stopped)?;
                if decided.is_some() {
                    break;
                }
            }
            if decided.is_none() {
                let path = below_folder(place, &set.top)?;
                decided = last_match(&self.user, path, is_folder, stopped)?;
            }
            if decided == Some(true) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// A file of the owner of the daemon: links are followed. `None`: it is not there.
fn owners_file(path: &Path) -> io::Result<Option<Vec<u8>>> {
    use rustix::fs::{Mode, OFlags};
    // `NONBLOCK`: a FIFO at the path opens at once, and is refused below.
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
    let file = match rustix::fs::open(path, flags, Mode::empty()) {
        Err(Errno::NOENT | Errno::NOTDIR) => return Ok(None),
        other => File::from(other?),
    };
    let kind = file.metadata()?.file_type();
    // A character device: `/dev/null` turns a file off.
    if !(kind.is_file() || kind.is_char_device()) {
        return Err(refused("not a file"));
    }
    read_file(file).map(Some)
}

/// `word` anywhere in `text`, in upper or lower case.
pub fn mentions(text: &[u8], word: &str) -> bool {
    text.windows(word.len())
        .any(|found| found.eq_ignore_ascii_case(word.as_bytes()))
}

/// One key of a configuration file of git.
struct Key {
    /// In lower case.
    section: String,
    /// The section has a subsection.
    sub: bool,
    /// In lower case.
    name: String,
    /// What stands behind `=`, without comment and outer white space; `None`: no `=`.
    raw: Option<Vec<u8>>,
}

/// The keys of a configuration file, read as git reads it. `Err`: what git would refuse, a header
/// that is not understood, or one with a key behind it.
fn config(text: &[u8]) -> io::Result<Vec<Key>> {
    lines(text)?;
    let text = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(text);
    let mut bytes = Vec::with_capacity(text.len() + 1);
    for (at, &b) in text.iter().enumerate() {
        if b != b'\r' || text.get(at + 1) != Some(&b'\n') {
            bytes.push(b);
        }
    }
    bytes.push(b'\n');
    let mut rest = bytes.iter().copied().peekable();
    let mut line = 1;
    let (mut section, mut sub) = (String::new(), false);
    let mut keys = Vec::new();
    while let Some(c) = rest.next() {
        let bad = || refused(format!("line {line}: not understood"));
        match c {
            b'\n' => line += 1,
            b' ' | b'\t' | b'\r' => {}
            b'#' | b';' => while rest.next_if(|&c| c != b'\n').is_some() {},
            b'[' => {
                section.clear();
                sub = false;
                let mut close = loop {
                    match rest.next().ok_or_else(bad)? {
                        c if c.is_ascii_alphanumeric() || c == b'-' => {
                            section.push(char::from(c.to_ascii_lowercase()));
                        }
                        // The old form `[name.sub]`.
                        b'.' => {
                            sub = true;
                            section.push('.');
                        }
                        c => break c,
                    }
                };
                if let Some(at) = section.find('.') {
                    section.truncate(at);
                }
                // `[name "sub"]`.
                if matches!(close, b' ' | b'\t') {
                    while rest.next_if(|&c| c == b' ' || c == b'\t').is_some() {}
                    if rest.next() != Some(b'"') {
                        return Err(bad());
                    }
                    loop {
                        match rest.next().ok_or_else(bad)? {
                            b'"' => break,
                            b'\n' => return Err(bad()),
                            b'\\' => {
                                rest.next_if(|&c| c != b'\n').ok_or_else(bad)?;
                            }
                            _ => {}
                        }
                    }
                    sub = true;
                    close = rest.next().ok_or_else(bad)?;
                }
                if close != b']' || section.is_empty() {
                    return Err(bad());
                }
                while rest
                    .next_if(|&c| matches!(c, b' ' | b'\t' | b'\r'))
                    .is_some()
                {}
                if !matches!(rest.peek(), Some(b'\n' | b'#' | b';')) {
                    return Err(bad());
                }
            }
            c if c.is_ascii_alphabetic() => {
                let mut name = String::from(char::from(c.to_ascii_lowercase()));
                while let Some(c) = rest.next_if(|&c| c.is_ascii_alphanumeric() || c == b'-') {
                    name.push(char::from(c.to_ascii_lowercase()));
                }
                while rest.next_if(|&c| c == b' ' || c == b'\t').is_some() {}
                let raw = match rest.next() {
                    Some(b'\n') | None => {
                        line += 1;
                        None
                    }
                    Some(b'=') => Some(value(&mut rest, &mut line)?),
                    Some(_) => return Err(bad()),
                };
                keys.push(Key {
                    section: section.clone(),
                    sub,
                    name,
                    raw,
                });
            }
            _ => return Err(bad()),
        }
    }
    Ok(keys)
}

/// What stands behind a `=`, up to the end of its last line.
fn value(
    rest: &mut std::iter::Peekable<impl Iterator<Item = u8>>,
    line: &mut usize,
) -> io::Result<Vec<u8>> {
    while rest
        .next_if(|&c| matches!(c, b' ' | b'\t' | b'\r'))
        .is_some()
    {}
    let (mut raw, mut quoted) = (Vec::new(), false);
    while let Some(c) = rest.next() {
        let bad = || refused(format!("line {line}: not understood"));
        match c {
            b'\n' if quoted => return Err(bad()),
            b'\n' => break,
            // A backslash at the end of a comment does not continue it.
            b'#' | b';' if !quoted => while rest.next_if(|&c| c != b'\n').is_some() {},
            b'\\' => match rest.next() {
                Some(b'\n') => {
                    raw.extend_from_slice(b"\\\n");
                    *line += 1;
                }
                Some(c @ (b't' | b'b' | b'n' | b'\\' | b'"')) => raw.extend([b'\\', c]),
                _ => return Err(bad()),
            },
            c => {
                quoted ^= c == b'"';
                raw.push(c);
            }
        }
    }
    *line += 1;
    if quoted {
        return Err(refused("a quote that is not closed"));
    }
    raw.truncate(raw.trim_ascii_end().len());
    Ok(raw)
}

/// A value without quotes, or with one pair around it, and nothing that changes it. Versions of
/// git read a tab and a CR differently.
fn plain(raw: &[u8]) -> Option<&[u8]> {
    let inner = raw.strip_prefix(b"\"").and_then(|v| v.strip_suffix(b"\""));
    let value = inner.unwrap_or(raw);
    (!value.iter().any(|b| b"\"\\\t\r".contains(b))).then_some(value)
}

fn excludes_path(raw: Option<&[u8]>, home: Option<&Path>) -> io::Result<PathBuf> {
    let bad = || refused("core.excludesFile: the form of the value is not supported");
    let value = raw.and_then(plain).ok_or_else(bad)?;
    if value.starts_with(b"/") {
        return Ok(OsString::from_vec(value.to_vec()).into());
    }
    let below = value.strip_prefix(b"~/").ok_or_else(bad)?;
    // `join` of an absolute path would leave the home folder behind.
    let slashes = below.iter().take_while(|&&b| b == b'/').count();
    Ok(home
        .ok_or_else(bad)?
        .join(OsStr::from_bytes(&below[slashes..])))
}

/// The storage format of a repository that the daemon can write a configuration for.
pub struct Format {
    pub sha256: bool,
    /// It has an extension of git that is not carried.
    pub dropped: bool,
}

/// `None`: the repository cannot be carried: a configuration that is not understood or passes a
/// limit of one configuration file, or a storage of refs or objects that the closed list does not fit.
pub fn format(text: &[u8]) -> Option<Format> {
    let keys = config(text).ok()?;
    let mut format = Format {
        sha256: false,
        dropped: false,
    };
    for key in keys.iter().filter(|k| k.section == "extensions" && !k.sub) {
        let value = key.raw.as_deref().and_then(plain);
        match (key.name.as_str(), value) {
            ("objectformat", Some(b"sha1")) => format.sha256 = false,
            ("objectformat", Some(b"sha256")) => format.sha256 = true,
            ("refstorage", Some(b"files")) => {}
            ("objectformat" | "refstorage", _) => return None,
            _ => format.dropped = true,
        }
    }
    Some(format)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::safe_fs::testing::Temp;

    fn go() -> bool {
        false
    }

    /// No file of this machine: neither a system configuration nor a home folder.
    fn empty() -> Arc<Rules> {
        Rules::of_files(Path::new("/nonexistent"), &|_| None).unwrap()
    }

    /// One repository with `text` as its `.gitignore`.
    fn with(text: impl AsRef<[u8]>) -> io::Result<Arc<Rules>> {
        let root = empty().repository(Path::new(""), b"")?;
        root.below(Path::new(""), text.as_ref())
    }

    /// Of `paths`, those that `text` ignores. `name/`: a folder.
    fn ignores<'a>(text: impl AsRef<[u8]>, paths: &[&'a str]) -> Vec<&'a str> {
        let rules = with(text).unwrap();
        let ignored = |path: &str| {
            let folder = path.ends_with('/');
            let path = Path::new(path.trim_end_matches('/'));
            rules.ignored(path, folder, &go).unwrap()
        };
        paths.iter().copied().filter(|p| ignored(p)).collect()
    }

    fn bytes(text: &[u8], path: &[u8]) -> bool {
        let path = Path::new(OsStr::from_bytes(path));
        with(text).unwrap().ignored(path, false, &go).unwrap()
    }

    fn why(text: impl AsRef<[u8]>) -> String {
        match with(text) {
            Ok(_) => "taken".to_owned(),
            Err(e) => e.to_string(),
        }
    }

    /// Section 3: each row, with the answer of git 2.54.
    #[test]
    fn the_forms_of_the_design_answer_as_git() {
        let table: &[(&str, &[&str], &[&str])] = &[
            ("{a,b}\n", &["{a,b}"], &["a", "b"]),
            ("$name\n", &["$name"], &["name"]),
            ("x\t\n", &["x\t"], &["x"]),
            ("x[[:digit:]]\n", &["x1"], &["xa", "x["]),
            ("q[\\]]\n", &["q]"], &["q\\", "q"]),
            ("q[a\\-c]\n", &["qa", "q-", "qc"], &["qb"]),
            // Unclosed: matches nothing, and the next line still works.
            ("a[b\n*.log\n", &["k.log"], &["a[b", "ab"]),
            ("x[]\n", &[], &["x[]", "x"]),
            ("**/a\n", &["a", "q/r/a"], &["qa"]),
            ("a/**\n", &["a/b", "a/x/y"], &["q/a/b"]),
            ("a/**/b\n", &["a/b", "a/x/y/b"], &["q/a/b"]),
            ("/a\n", &["a"], &["q/a"]),
            ("a/b\n", &["a/b"], &["q/a/b"]),
            ("name/\n", &["name/", "q/name/"], &["name", "lnk/name"]),
            ("*\n!*/\n!keep\n", &["x", "d/x"], &["keep", "d/", "d/keep"]),
            ("\\#x\n#y\n", &["#x"], &["#y", "x"]),
            ("*\n!!z\n", &["z"], &["!z"]),
            ("x   \n", &["x"], &["x "]),
            ("y\\ \n", &["y "], &["y"]),
            (".env\r\nfoo\r\n", &[".env", "foo"], &[".env\r"]),
            ("ABC\n", &["ABC"], &["abc"]),
            ("*.env\n!keep.env\n", &["a.env"], &["keep.env"]),
        ];
        for (text, yes, no) in table {
            assert_eq!(&ignores(text, yes), yes, "{text:?}");
            assert_eq!(ignores(text, no), Vec::<&str>::new(), "{text:?}");
        }
        // Bytes that are not UTF-8, compared as bytes.
        assert!(bytes(b"k\xff\n", b"k\xff"));
        assert!(!bytes(b"k\xff\n", b"k\xfe"));
        assert!(bytes(b"k?\n", b"k\xff"));
        assert!(!bytes(b"k?\n", b"k\xc3\xa9"));
    }

    #[test]
    fn g1_a_cr_at_the_end_of_the_last_line_goes() {
        assert_eq!(ignores(".env\r", &[".env", ".env\r"]), [".env"]);
        assert_eq!(ignores(".env", &[".env"]), [".env"]);
    }

    #[test]
    fn g2_only_one_utf8_mark_is_taken_off() {
        assert!(bytes(b"\xef\xbb\xbf.env\n", b".env"));
        assert!(!bytes(b"\xef\xbb\xbf\xef\xbb\xbf.env\n", b".env"));
        // The crate by itself would take these for marks of UTF-7 and UTF-16.
        assert_eq!(
            ignores("+/v8secret\n", &["+/v8secret", "secret"]),
            ["+/v8secret"]
        );
        for mark in [&b"\xff\xfe.env"[..], b"\xfe\xff.env"] {
            assert!(!bytes(mark, b".env"), "{mark:?}");
            assert!(bytes(mark, mark), "{mark:?}");
        }
    }

    #[test]
    fn g3_a_line_of_white_space_is_a_name() {
        assert_eq!(ignores("\t\n", &["\t", "d/\t", "a"]), ["\t", "d/\t"]);
        assert_eq!(ignores("\x0c\n", &["\x0c"]), ["\x0c"]);
        assert_eq!(ignores("\r\r\n", &["\r", "\r\r"]), ["\r"]);
        assert_eq!(ignores("  \t  \r\n", &["  \t", "\t"]), ["  \t"]);
        assert_eq!(ignores("*\n!\t\n", &["\t", "a"]), ["a"]);
        // Blank lines stay blank.
        assert_eq!(
            ignores("   \n\r\n!\n!  \n", &["   ", "a"]),
            Vec::<&str>::new()
        );
    }

    /// The crate alone, without any guard.
    fn alone(line: &str, path: &str) -> bool {
        let one = format!("\n{line}\n");
        let patterns: Vec<Pattern> = gix_ignore::parse(one.as_bytes(), false)
            .map(|(p, _, _)| p)
            .collect();
        last_match(&patterns, path.as_bytes(), false, &go).unwrap() == Some(true)
    }

    #[test]
    fn g4_a_class_name_that_is_not_closed_ends_the_attempt() {
        // Git ignores each of these paths.
        for (line, path) in [("q[[:]", "q:"), ("q[[:a]", "q:"), ("q[[:]*y", "q[y")] {
            assert!(!alone(line, path), "{line}: the guard is for a fault");
            assert_eq!(
                why(line),
                "line 1: `[:` without `:]` is not supported",
                "{line}"
            );
        }
        for line in ["q[[:", "q[:]", "[[:]]", "a\n[:digit]"] {
            assert!(why(line).contains("`[:`"), "{line}");
        }
        for line in ["x[[:digit:]]", "x[[::]]", "# q[[:]", "[:digit:]"] {
            assert_eq!(why(line), "taken", "{line}");
        }
    }

    #[test]
    fn g5_more_than_12_groups_of_stars_end_the_attempt() {
        for stars in ["*a", "**/", "\\*a"] {
            assert_eq!(why(stars.repeat(12)), "taken", "{stars}");
            assert_eq!(
                why(format!("x\n{}", stars.repeat(13))),
                "line 2: more than 12 groups of `*`",
                "{stars}"
            );
        }
        // One group: stars side by side.
        assert_eq!(why("**********".repeat(3)), "taken");
        assert_eq!(why(format!("#{}", "*a".repeat(13))), "taken");
    }

    #[test]
    fn g6_a_nul_byte_ends_the_attempt() {
        assert_eq!(why(b".env\0junk\n"), "a NUL byte");
        assert_eq!(why(b"# a\0\n"), "a NUL byte");
    }

    #[test]
    fn g8_a_range_before_a_class_ends_the_attempt() {
        // Git ignores both.
        for (line, path) in [("[\\a-[:digit:]]", "a]"), ("[\\a-b-[:digit:]]", "a")] {
            assert!(!alone(line, path), "{line}: the guard is for a fault");
            assert_eq!(why(line), "line 1: `-[:` is not supported", "{line}");
        }
        assert_eq!(why("# -[:"), "taken");
    }

    #[test]
    fn g9_stars_that_old_git_lets_cross_folders_end_the_attempt() {
        let refused = [
            // One CR goes, then the spaces: the other CR stays behind the slash.
            "a**/\r\r",
            "a**/\r ",
            "x/a** ",
            // Before `/`.
            "a**/b",
            "b**/*a*",
            "/1**/x",
            "$****//",
            "aa***/$",
            "!a**/b",
            "!/a**/b",
            "x/a**/b",
            "x/a**/",
            " **/b",
            "]**/b",
            // Before `\/`.
            "a**\\/b",
            "a***/**\\/x**",
            // At the end of a pattern with a slash, as git cuts the line.
            "x/a**",
            "/a**",
            "!x/a**",
            "/a** ",
            "x/a**\r",
        ];
        for line in refused {
            let why = why(format!("x\n{line}\n"));
            let wanted =
                "line 2: `**` after another character is read differently by versions of git";
            assert_eq!(why, wanted, "{line:?}");
        }
        let taken = [
            "a**/ \r",
            "a**",
            "!a**",
            "a**/",
            "cmake-build-**/",
            "a**b",
            "x/a**b",
            "x/a*",
            "**/b",
            "/**/b",
            "!**/b",
            "!/**/b",
            "***/b",
            "a/**/b",
            "a/**",
            "/**",
            "a/***/b",
            "a*/b",
            "a*/**/b",
            // Another wildcard stands first.
            "a\\**/b",
            "?**/b",
            "#a**/b",
        ];
        for line in taken {
            assert_eq!(why(line), "taken", "{line:?}");
        }
    }

    /// Rule 1: the nearest file wins, the user's file last.
    #[test]
    fn the_nearest_rules_win() {
        let temp = Temp::new();
        temp.file("home/.config/git/ignore", "user\nall\n");
        let home = temp.path("home").into_os_string();
        let env = |name: &str| (name == "HOME").then(|| home.clone());
        let user = Rules::of_files(Path::new("/nonexistent"), &env).unwrap();
        let top = Path::new("");
        let ignored = |rules: &Rules, path: &str| rules.ignored(Path::new(path), false, &go);
        let only_user = user.repository(top, b"").unwrap();
        assert!(ignored(&only_user, "d/all").unwrap());
        let exclude = user.repository(top, b"!all\nexclude\n").unwrap();
        assert!(!ignored(&exclude, "d/all").unwrap());
        assert!(ignored(&exclude, "d/user").unwrap());
        let ignore = exclude.below(top, b"all\n!exclude\n").unwrap();
        assert!(ignored(&ignore, "d/all").unwrap());
        assert!(!ignored(&ignore, "d/exclude").unwrap());
        let nested = ignore.below(Path::new("d"), b"!all\n/exclude\n").unwrap();
        assert!(!ignored(&nested, "d/all").unwrap());
        assert!(ignored(&nested, "d/exclude").unwrap());
        assert!(!ignored(&nested, "d/e/exclude").unwrap());
    }

    /// Rule 2: an inner repository cannot bring back what an outer one ignores.
    #[test]
    fn each_repository_judges_by_itself() {
        let top = Path::new("");
        let outer = empty().repository(top, b"").unwrap();
        let outer = outer.below(top, b"*.env\n/sub/out\n").unwrap();
        let inner = outer.repository(Path::new("sub"), b"in-exclude\n").unwrap();
        let inner = inner
            .below(Path::new("sub"), b"!*.env\n!out\n/own\n")
            .unwrap();
        let ignored = |rules: &Rules, path: &str| rules.ignored(Path::new(path), false, &go);
        for path in ["sub/a.env", "sub/out", "sub/own", "sub/in-exclude"] {
            assert!(ignored(&inner, path).unwrap(), "{path}");
        }
        // Nothing of the inner one holds outside.
        assert!(!ignored(&outer, "in-exclude").unwrap());
        assert!(!ignored(&inner, "sub/plain").unwrap());
    }

    #[test]
    fn a_stop_is_asked_before_every_pattern() {
        let rules = with("a\nb\nc\n").unwrap();
        let asked = Cell::new(0);
        let count = |stop_at: u32| {
            asked.set(0);
            rules.ignored(Path::new("x"), false, &|| {
                asked.set(asked.get() + 1);
                asked.get() == stop_at
            })
        };
        assert!(!count(0).unwrap());
        assert_eq!(asked.get(), 3);
        assert_eq!(count(2).unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(asked.get(), 2);
    }

    #[test]
    fn a_file_has_limits() {
        let line = "a".repeat(LINE_BYTES);
        assert_eq!(why(&line), "taken");
        assert_eq!(why(format!("{line}a")), "a line of more than 1 KiB");
        assert_eq!(why("a\n".repeat(FILE_LINES)), "taken");
        assert_eq!(
            why("a\n".repeat(FILE_LINES + 1)),
            "a file of more than 10,000 lines"
        );
        let mut full = format!("{}\n", "#".repeat(1023)).repeat(256);
        assert_eq!(full.len(), FILE_BYTES);
        assert_eq!(why(&full), "taken");
        full.push('a');
        assert_eq!(why(&full), "a file of more than 256 KiB");
        let temp = Temp::new();
        let read = |content: &str| read_file(File::open(temp.file("f", content)).unwrap());
        assert!(read(&full).is_err());
        full.pop();
        assert_eq!(read(&full).unwrap().len(), FILE_BYTES);
    }

    #[test]
    fn the_rules_of_one_copy_have_limits() {
        let too_much = "more than 4 MiB or 100,000 lines of ignore rules in one copy";
        let folder = Path::new("d");
        for (text, fits) in [
            (format!("{}\n", "#".repeat(1023)).repeat(256), 16),
            ("\n".repeat(FILE_LINES), 10),
        ] {
            let mut rules = empty().repository(Path::new(""), b"").unwrap();
            for _ in 0..fits {
                rules = rules.below(folder, text.as_bytes()).unwrap();
            }
            let one_more = rules.below(folder, b"a\n").err().unwrap();
            assert_eq!(one_more.to_string(), too_much);
        }
    }

    #[test]
    fn rules_have_a_limit_of_levels() {
        let rules = empty().repository(Path::new(""), b"").unwrap();
        let deep = |levels| PathBuf::from_iter(std::iter::repeat_n("d", levels));
        assert!(rules.below(&deep(100), b"a\n").is_ok());
        assert!(rules.below(&deep(101), b"a\n").is_err());
        assert!(rules.repository(&deep(101), b"").is_err());
    }

    /// The configuration files of a temporary home and system.
    fn user_of(files: &[(&str, &str)], xdg: bool) -> io::Result<Arc<Rules>> {
        let temp = Temp::new();
        temp.dir("home");
        for (name, content) in files {
            let content = content.replace("$T", temp.path("").to_str().unwrap());
            temp.file(name, content);
        }
        let env = |name: &str| match name {
            "HOME" => Some(temp.path("home").into_os_string()),
            "XDG_CONFIG_HOME" if xdg => Some(temp.path("xdg").into_os_string()),
            _ => None,
        };
        Rules::of_files(&temp.path("etc/gitconfig"), &env)
    }

    /// Which of the names `a` to `d` the user's file ignores.
    fn user_ignores(files: &[(&str, &str)], xdg: bool) -> Result<String, String> {
        let rules = user_of(files, xdg).map_err(|e| e.to_string())?;
        let rules = rules.repository(Path::new(""), b"").unwrap();
        Ok(["a", "b", "c", "d"]
            .into_iter()
            .filter(|name| rules.ignored(Path::new(name), false, &go).unwrap())
            .collect())
    }

    #[test]
    fn the_user_file_is_the_one_that_the_last_configuration_names() {
        let names = [
            ("a", "a\n"),
            ("b", "b\n"),
            ("c", "c\n"),
            ("home/tilde", "d\n"),
        ];
        let answer = |more: &[(&str, &str)], xdg| {
            let files: Vec<_> = names.iter().chain(more).copied().collect();
            user_ignores(&files, xdg).unwrap()
        };
        let system = ("etc/gitconfig", "[core]\n\texcludesFile = $T/a\n");
        let own = ("home/.config/git/config", "[core]\nexcludesfile=$T/b\n");
        let home = ("home/.gitconfig", "[Core]\n\tEXCLUDESFILE = \"$T/c\"\n");
        assert_eq!(answer(&[system], false), "a");
        assert_eq!(answer(&[system, own], false), "b");
        assert_eq!(answer(&[system, own, home], false), "c");
        let tilde = ("home/.gitconfig", "[core]\n excludesfile = ~//tilde # x\n");
        assert_eq!(answer(&[tilde], false), "d");
        // With `XDG_CONFIG_HOME`, `~/.config` is not looked at.
        let xdg = ("xdg/git/config", "[core]\nexcludesfile = $T/a\n");
        assert_eq!(answer(&[own, xdg], true), "a");
        // Without a value: `git/ignore` of that folder.
        let default = [
            ("home/.config/git/ignore", "b\n"),
            ("xdg/git/ignore", "c\n"),
        ];
        assert_eq!(answer(&default, false), "b");
        assert_eq!(answer(&default, true), "c");
        assert_eq!(answer(&[], false), "");
        // A file that is not there, and `/dev/null`, give no rules.
        for value in ["$T/none", "/dev/null"] {
            let config = format!("[core]\nexcludesfile = {value}\n");
            assert_eq!(
                answer(&[("home/.gitconfig", &config)], false),
                "",
                "{value}"
            );
        }
    }

    #[test]
    fn a_configuration_is_read_as_git_reads_it() {
        let answer = |config: &str| {
            let files = [("a", "a\n"), ("#x", "a\n"), ("home/.gitconfig", config)];
            user_ignores(&files, false)
        };
        for config in [
            "# x\n; y\n[core]\nexcludesfile = $T/a ; c\n",
            // After a subsection a plain section counts; the key of another section does not.
            "[a  \"b\"]\n[core]\nexcludesfile = $T/a\n[other]\nexcludesfile = /b\n",
            "[gc-x]\n[a\t\"b\"]\n[core]\na-b = 1\n\t excludesfile\t = $T/a\n",
            // A line that goes on, also with CR before the line end.
            "[core]\nx = y \\\r\nexcludesfile = /b\r\nexcludesfile = $T/a\r\n",
            "[core]\nx = \\t\\b\\n\\\\\nexcludesfile = $T/a\n",
            "[core]\nexcludesfile = \"$T/#x\"\n",
            // A comment that ends in a backslash does not continue.
            "[core]\n# c \\\nexcludesfile = $T/a\n",
            "[core] ; c \\\nexcludesfile = $T/a # d \\\n",
            // Other keys and sections are skipped, with the lines that continue them.
            "[user]\n name = x \\\n[core]\n[core]\nexcludesfile = $T/a\n",
            "[core]\nexcludesfile = $T/a\nx = \"[core] # \\\"\\\n excludesfile = /b\"\n",
            "\u{feff}[core]\r\n excludesfile = $T/a\r\n",
            "[core]\nexcludesfile = $T/a\n[core \"sub\\\"x\"]\nexcludesfile = /b\n",
            "[core]\nexcludesfile = $T/a\n[core.sub]\nexcludesfile = /b\n[a]\nflag\n",
        ] {
            assert_eq!(answer(config).as_deref(), Ok("a"), "{config:?}");
        }
        for config in [
            "[core] excludesfile = $T/a\n",
            "[core\n",
            "[core ]\n",
            "[core \"x]\n",
            "[]\n",
            "[core]\nexcludesfile = a\n",
            "[core]\nexcludesfile = ~user/a\n",
            "[core]\nexcludesfile = %(prefix)/a\n",
            "[core]\nexcludesfile =\n",
            "[core]\nexcludesfile\n",
            "[core]\nexcludesfile = /a\\\n/b\n",
            "[core]\nexcludesfile = /a\"b\"\n",
            "[core]\nexcludesfile = /a\\\\b\n",
            "[core]\nexcludesfile = /a\tb\n",
            "[core]\nexcludesfile = /a\rb\n",
            "[core]\nexcludesfile = \"/a\tb\"\n",
            "[core]\nx = \"open\n",
            "[core]\nx = \\q\n",
            "[core]\nx # c\n",
            "=\n",
            "[core \"x\n\"]\n",
            "[core \"x\\\n\"]\n",
            "[core \"x\" ]\n",
            "[core x]\n",
            "[core x\"]\n",
            "[.a]\n",
        ] {
            let why = answer(config).expect_err(config);
            assert!(why.contains(".gitconfig"), "{config:?}: {why}");
            assert!(
                !why.contains("$T") && !why.contains("/a"),
                "{config:?}: {why}"
            );
        }
    }

    #[test]
    fn a_refused_configuration_names_the_line() {
        let why = |config: &str| {
            let files = [("home/.gitconfig", config)];
            let why = user_ignores(&files, false).expect_err(config);
            why.rsplit_once(": ").unwrap().1.to_owned()
        };
        // A value that goes on and a key without a value end their lines.
        let config = "[a]\nk = 1 \\\n2\nflag\n[core\n";
        assert_eq!(why(config), "not understood");
        let numbered = user_ignores(&[("home/.gitconfig", config)], false).unwrap_err();
        assert!(numbered.ends_with("line 5: not understood"), "{numbered}");
        // A quote that its line does not close names that line.
        let open = user_ignores(&[("home/.gitconfig", "[core]\nx = \"a\n")], false).unwrap_err();
        assert!(open.ends_with("line 2: not understood"), "{open}");
        // A quote that the end of the file leaves open.
        assert_eq!(why("[core]\nx = \"a\\"), "a quote that is not closed");
    }

    /// Only an absolute `HOME` or `XDG_CONFIG_HOME` counts, and a path below a file is no file.
    #[test]
    fn the_folders_of_the_user_are_absolute_paths() {
        let temp = Temp::new();
        temp.file("a", "a\n");
        let content = format!("[core]\nexcludesfile = {}\n", temp.path("a").display());
        temp.file("home/.config/git/config", &content);
        let system = temp.file("gitconfig", "[core]\nexcludesfile = ~/a\n");
        let relative = |name: &str| match name {
            "HOME" => Some(temp.path("home").into_os_string()),
            "XDG_CONFIG_HOME" => Some(OsString::from("xdg")),
            _ => None,
        };
        let rules = Rules::of_files(Path::new("/nonexistent"), &relative).unwrap();
        let top = rules.repository(Path::new(""), b"").unwrap();
        assert!(top.ignored(Path::new("a"), false, &go).unwrap());
        for home in [None, Some("home")] {
            let env = |name: &str| home.filter(|_| name == "HOME").map(OsString::from);
            let why = Rules::of_files(&system, &env).err().unwrap().to_string();
            assert!(why.contains("the form of the value"), "{why}");
        }
        temp.file("flat/.config", "");
        let below_a_file =
            |name: &str| (name == "HOME").then(|| temp.path("flat").into_os_string());
        Rules::of_files(Path::new("/nonexistent"), &below_a_file).unwrap();
    }

    #[test]
    fn the_user_files_are_followed_and_never_waited_on() {
        let temp = Temp::new();
        temp.file("real", "[core]\nexcludesfile = ~/list\n");
        temp.file("home/target", "a\n");
        symlink(temp.path("real"), temp.path("home/.gitconfig")).unwrap();
        symlink(temp.path("home/target"), temp.path("home/list")).unwrap();
        let env = |name: &str| (name == "HOME").then(|| temp.path("home").into_os_string());
        let rules = || Rules::of_files(Path::new("/nonexistent"), &env);
        let top = rules().unwrap().repository(Path::new(""), b"").unwrap();
        assert!(top.ignored(Path::new("a"), false, &go).unwrap());
        // A folder at the place of the ignore file: its path is a value, and stays out of the log.
        fs::remove_file(temp.path("home/list")).unwrap();
        fs::create_dir(temp.path("home/list")).unwrap();
        let why = rules().err().unwrap().to_string();
        assert!(why.contains("core.excludesFile of"), "{why}");
        assert!(!why.contains("list"), "{why}");
    }

    #[test]
    fn the_configuration_of_a_repository_says_what_can_be_carried() {
        let judged = |text: &str| format(text.as_bytes());
        let carried = |text: &str| judged(text).map(|f| (f.sha256, f.dropped));
        assert_eq!(carried(""), Some((false, false)));
        let remote = "[remote \"o\"]\nurl = https://u:t@h/r\n[extensions]\nobjectFormat = sha1\n";
        assert_eq!(carried(remote), Some((false, false)));
        let quoted =
            "[extensions \"x\"]\nrefstorage = reftable\n[extensions]\nobjectformat = \"sha256\"\n";
        assert_eq!(carried(quoted), Some((true, false)));
        let sha256 = "[extensions]\n\tobjectformat = sha256\n\trefStorage = files\n";
        assert_eq!(carried(sha256), Some((true, false)));
        for other in ["worktreeConfig = true", "partialClone = o", "new"] {
            let text = format!("[extensions]\n{other}\n");
            assert_eq!(carried(&text), Some((false, true)), "{other}");
        }
        for text in [
            "[extensions]\nrefStorage = reftable\n",
            "[extensions]\nobjectformat = sha512\n",
            "[extensions]\nobjectformat\n",
            "[extensions] refStorage = reftable\n",
            "[broken\n",
        ] {
            assert_eq!(carried(text), None, "{text:?}");
        }
        assert!(format("\n".repeat(FILE_LINES + 1).as_bytes()).is_none());
        let token = "t".repeat(4 * LINE_BYTES);
        let long = format!("[http]\nextraHeader = {token}\n");
        assert_eq!(carried(&long), Some((false, false)));
    }

    #[test]
    fn random_bytes_as_a_file_end_without_a_panic() {
        let special = b"ab/*?[]!^-:\\$# \t\r\n.{}\"=;\0\xff\xfe\xef\xbb\xbf+v8";
        let mut seed = 0x1a2b_3c4d_5e6f_u64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let top = empty().repository(Path::new(""), b"").unwrap();
        let mut taken = 0;
        for round in 0..20_000 {
            let mut text = if round % 2 == 0 {
                b"[core]\n".to_vec()
            } else {
                Vec::new()
            };
            for _ in 0..next(40) {
                let any = next(256) as u8;
                text.push(if round % 4 < 3 {
                    special[next(special.len())]
                } else {
                    any
                });
            }
            let path: Vec<u8> = (0..1 + next(20))
                .map(|_| b"ab.[]!-: *\xff"[next(11)])
                .collect();
            if let Ok(rules) = top.below(Path::new(""), &text) {
                let path = Path::new(OsStr::from_bytes(&path));
                rules.ignored(path, round % 3 == 0, &go).unwrap();
                taken += 1;
            }
            let _ = config(&text);
            let _ = format(&text);
        }
        assert!(taken > 5_000, "{taken}");
    }

    /// Section 1: no other use of the crate. Some of its functions start git.
    #[test]
    fn the_crate_is_used_through_two_calls_only() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let crate_name = concat!("gi", "x_");
        let mut folders = vec![source.clone()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if path != source.join("ignored.rs") {
                    let text = fs::read_to_string(&path).unwrap();
                    assert!(!text.contains(crate_name), "{path:?}");
                }
            }
        }
        let own = fs::read_to_string(source.join("ignored.rs")).unwrap();
        let (code, _) = own.split_once("#[cfg(test)]\nmod tests").unwrap();
        let allowed = [
            "ignore::parse(",
            "ignore::glob::Pattern;",
            "ignore::glob::pattern::{Case, Mode};",
            "ignore::glob::wildmatch;",
        ];
        for after in code.split(crate_name).skip(1) {
            let start: String = after.chars().take(40).collect();
            assert!(allowed.iter().any(|a| after.starts_with(a)), "{start}");
        }
        for never in [
            ".matches(",
            "from_file",
            "from_git_dir",
            "Pattern::from_bytes",
        ] {
            assert!(!code.contains(never), "{never}");
        }
    }
}
