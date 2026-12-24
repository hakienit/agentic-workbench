//! The copies of the announced files (docs/specs/WB-010-tasks.md 10.7). Built in B-04. A copy of
//! JSON or NDJSON is written as the serialised parsed value, never as the original bytes.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::fs::{DirBuilder, File};
use std::io::{self, BufRead as _, BufReader, BufWriter, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::Path;
use std::sync::Arc;

use rustix::fs::{AtFlags, FileType, Mode};
use rustix::io::Errno;
use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;
use wb_domain::event::EvidenceCreatedPayload;
use wb_domain::redact::{Redactor, Stream};

use crate::safe_fs::{self, CREATE, DIRECTORY, READ, device, kind, names, stat};
use crate::workspace::Attempt;

/// A larger file is not read.
const MAX_FILE: u64 = 100 << 20;
/// A longer line, or a larger `*.json` file, is refused: as text an escape could hide a key.
const MAX_PARSED: u64 = 16 << 20;
const BLOCK: usize = 256 * 1024;
/// How the name of a copy that is not yet complete starts. No hash does.
const PART: &str = ".part-";
/// What stands for a line of NDJSON that is nested deeper than the parser reads.
const TOO_DEEP: &str = "\"[REDACTED:nested-too-deep]\"";
/// The same for a line with a number out of range, or a surrogate that `mend` left.
const UNREADABLE: &str = "\"[REDACTED:unreadable-json]\"";

/// Descriptor of `out/`, target, redactor, bytes left.
pub struct Evidence {
    out: OwnedFd,
    dev: u64,
    /// `<artifacts>/<execution>/`.
    store: OwnedFd,
    redactor: Arc<Redactor>,
    left: u64,
}

impl Evidence {
    /// Makes `<artifacts>/<execution>/`. `max_bytes`: `limits.maxArtifactBytes`.
    pub fn open(
        attempt: &Attempt,
        artifacts: &Path,
        execution: Uuid,
        redactor: Arc<Redactor>,
        max_bytes: u64,
    ) -> io::Result<Evidence> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(artifacts)?;
        // So that `artifacts/` itself is still there after a power cut.
        if let Some(parent) = artifacts.parent().filter(|p| !p.as_os_str().is_empty()) {
            File::open(parent)?.sync_all()?;
        }
        let artifacts = rustix::fs::open(artifacts, DIRECTORY, Mode::empty())?;
        let dev = device(&rustix::fs::fstat(&artifacts)?);
        let name = execution.to_string();
        match rustix::fs::mkdirat(&artifacts, &name, Mode::RWXU) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(e) => return Err(e.into()),
        }
        let store = safe_fs::open_dir(&artifacts, OsStr::new(&name), dev)?;
        File::from(artifacts).sync_all()?;
        let out = attempt.out().try_clone()?;
        Ok(Evidence {
            dev: device(&rustix::fs::fstat(&out)?),
            out,
            store,
            redactor,
            left: max_bytes,
        })
    }

    /// Copies one announced file. `stopped` as in `Attempt::copy_repo`.
    pub fn collect(
        &mut self,
        declared: &EvidenceCreatedPayload,
        stopped: &dyn Fn() -> bool,
    ) -> Result<(), Refused> {
        let parts = parts(&declared.logical_path).ok_or(Refused::Name)?;
        let format = Format::of(&declared.logical_path);
        let (file, size) = self.open_file(&parts)?;
        // The most that is read, and that is written.
        let cap = MAX_FILE.min(self.left);
        let mut most = cap;
        if format == Format::Value {
            most = most.min(MAX_PARSED);
        }
        if size > most {
            return Err(Refused::TooLarge);
        }

        let part = Part::create(&self.store)?;
        let mut source = Source {
            // One byte more than declared tells that the file is larger.
            file: file.take(declared.size_bytes.min(most).saturating_add(1)),
            hash: Sha256::new(),
            read: 0,
            stopped,
            was_stopped: false,
        };
        let mut target = BufWriter::new(Target {
            file: &part.file,
            hash: Sha256::new(),
            written: 0,
            cap,
            over: false,
        });
        let copied = copy(format, &mut source, &self.redactor, &mut target)
            .and_then(|()| target.flush().map_err(Refused::Disk));
        // What was read or written, whichever is more, is spent, also when the file is refused.
        let over = target.get_ref().over;
        let written = if over { cap } else { target.get_ref().written };
        self.left = self.left.saturating_sub(source.read.max(written));
        if over {
            return Err(Refused::TooLarge);
        }
        if source.was_stopped {
            return Err(Refused::Stopped);
        }
        copied?;
        if source.read != declared.size_bytes || hex(source.hash) != declared.sha256 {
            return Err(Refused::Changed);
        }
        let (target, _) = target.into_parts();
        // The name of the copy is the hash of what it holds.
        let name = hex(target.hash);
        part.keep(&name)?;
        Ok(())
    }

    /// The announced file, opened from `out/`, and its size: a regular file with one link, and no
    /// link on the way to it.
    fn open_file(&self, parts: &[&str]) -> Result<(File, u64), Refused> {
        let (name, folders) = parts.split_last().ok_or(Refused::Name)?;
        let name = OsStr::new(name);
        let mut folder = self.out.try_clone()?;
        for part in folders {
            folder = safe_fs::open_dir(&folder, OsStr::new(part), self.dev).map_err(missing)?;
        }
        let plain = |s: &rustix::fs::Stat| {
            kind(s) == FileType::RegularFile && s.st_nlink == 1 && device(s) == self.dev
        };
        // Asked first, so that a FIFO or a device is never opened.
        if !plain(&stat(&folder, name).map_err(missing)?) {
            return Err(Refused::NotPlain);
        }
        safe_fs::step(name);
        let file = rustix::fs::openat(&folder, name, READ, Mode::empty()).map_err(|e| match e {
            Errno::LOOP => Refused::NotPlain,
            other => missing(other.into()),
        })?;
        // Asked again: the name may stand for something else by now.
        let found = rustix::fs::fstat(&file).map_err(io::Error::from)?;
        if !plain(&found) {
            return Err(Refused::NotPlain);
        }
        Ok((File::from(file), found.st_size.unsigned_abs()))
    }
}

/// What no name of a folder on the way can explain is a failure of the disk.
fn missing(e: io::Error) -> Refused {
    let not_there = [Errno::NOENT, Errno::NOTDIR, Errno::LOOP, Errno::NAMETOOLONG];
    match Errno::from_io_error(&e) {
        Some(errno) if not_there.contains(&errno) => Refused::Missing,
        _ => Refused::Disk(e),
    }
}

/// The names of a logical path below `out/`.
fn parts(path: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = path.split('/').collect();
    let starts = |name: &str, with: &str| {
        name.get(..with.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(with))
    };
    let relative = parts
        .iter()
        .all(|p| !matches!(*p, "" | "." | "..") && !p.contains('\0'));
    // Names of the worker and of the daemon; macOS finds them in any case of their letters.
    let ours = starts(parts[0], ".wb-removed-") || parts[0].eq_ignore_ascii_case("_daemon");
    (relative && !ours).then_some(parts)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    /// NDJSON.
    Lines,
    /// One JSON value.
    Value,
    Other,
}

impl Format {
    fn of(path: &str) -> Format {
        match path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()) {
            Some(e) if e == "ndjson" || e == "jsonl" => Format::Lines,
            Some(e) if e == "json" => Format::Value,
            _ => Format::Other,
        }
    }
}

/// The announced file: hashed and counted as it is read.
struct Source<'a> {
    file: io::Take<File>,
    hash: Sha256,
    read: u64,
    stopped: &'a dyn Fn() -> bool,
    was_stopped: bool,
}

impl Read for Source<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if (self.stopped)() {
            self.was_stopped = true;
            return Err(io::Error::other("stopped"));
        }
        let n = self.file.read(buffer)?;
        self.hash.update(&buffer[..n]);
        self.read += n as u64;
        Ok(n)
    }
}

/// The copy: hashed as it is written, and never longer than `cap`.
struct Target<'a> {
    file: &'a File,
    hash: Sha256,
    written: u64,
    cap: u64,
    /// More was to be written.
    over: bool,
}

impl Write for Target<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if buffer.len() as u64 > self.cap - self.written {
            self.over = true;
            return Err(io::Error::other("over the limit"));
        }
        let n = self.file.write(buffer)?;
        self.hash.update(&buffer[..n]);
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Removes the copies of one execution that a daemon which died left unfinished. No folder, no
/// work.
pub fn delete_parts(artifacts: &Path, execution: Uuid) -> io::Result<()> {
    let artifacts = match rustix::fs::open(artifacts, DIRECTORY, Mode::empty()) {
        Err(Errno::NOENT) => return Ok(()),
        other => other?,
    };
    let dev = device(&rustix::fs::fstat(&artifacts)?);
    let name = execution.to_string();
    let store = match safe_fs::open_dir(&artifacts, OsStr::new(&name), dev) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    // The folder holds what the daemon wrote: one file per copy.
    for name in names(&store, usize::MAX)? {
        if name.as_encoded_bytes().starts_with(PART.as_bytes()) {
            rustix::fs::unlinkat(&store, &name, AtFlags::empty())?;
        }
    }
    Ok(())
}

/// A copy that is not yet complete, removed unless `keep` names it.
struct Part<'a> {
    store: &'a OwnedFd,
    /// No hash starts with a dot.
    name: String,
    file: File,
    kept: bool,
}

impl<'a> Part<'a> {
    fn create(store: &'a OwnedFd) -> io::Result<Self> {
        let name = format!("{PART}{}", Uuid::now_v7());
        let mode = Mode::RUSR | Mode::WUSR;
        let file = File::from(rustix::fs::openat(store, &name, CREATE, mode)?);
        Ok(Self {
            store,
            name,
            file,
            kept: false,
        })
    }

    fn keep(mut self, as_name: &str) -> io::Result<()> {
        self.file.sync_all()?;
        rustix::fs::renameat(self.store, &self.name, self.store, as_name)?;
        self.kept = true;
        File::from(self.store.try_clone()?).sync_all()
    }
}

impl Drop for Part<'_> {
    fn drop(&mut self) {
        if !self.kept {
            let _ = rustix::fs::unlinkat(self.store, &self.name, AtFlags::empty());
        }
    }
}

/// Whether what went by is text: UTF-8 without a NUL.
#[derive(Default)]
struct Text {
    /// The start of a character that a block cut in two.
    carry: Vec<u8>,
    binary: bool,
}

impl Text {
    fn push(&mut self, block: &[u8]) {
        if self.binary || block.contains(&0) {
            self.binary = true;
            return;
        }
        self.carry.extend_from_slice(block);
        match std::str::from_utf8(&self.carry) {
            Ok(_) => self.carry.clear(),
            Err(e) if e.error_len().is_none() => {
                self.carry.drain(..e.valid_up_to());
            }
            Err(_) => self.binary = true,
        }
    }

    fn is_text(&self) -> bool {
        !self.binary && self.carry.is_empty()
    }
}

/// Reads `source` to its end and writes it redacted.
fn copy(
    format: Format,
    source: &mut impl Read,
    redactor: &Redactor,
    out: &mut impl Write,
) -> Result<(), Refused> {
    match format {
        Format::Lines => lines(source, redactor, out),
        Format::Value => {
            // The size was checked before: the whole file fits.
            let mut bytes = Vec::new();
            source.read_to_end(&mut bytes)?;
            match parsed(&bytes, redactor) {
                Ok(json) => Ok(out.write_all(&json)?),
                Err(e) if beyond_the_parser(&bytes, &e).is_some() => Err(Refused::TooLarge),
                Err(_) => stream(&mut bytes.as_slice(), redactor, out),
            }
        }
        Format::Other => stream(source, redactor, out),
    }
}

/// The value that `json` holds, written as it is parsed, every string and key redacted: what is
/// written is never the bytes that were read. No tree is built, so the memory does not grow with
/// the number of values.
fn rewrite(json: &[u8], redactor: &Redactor) -> serde_json::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(json.len());
    let mut parser = serde_json::Deserializer::from_slice(json);
    Rewrite {
        redactor,
        out: &mut out,
    }
    .deserialize(&mut parser)?;
    parser.end()?;
    Ok(out)
}

/// `rewrite`, and once more for a text that `mend` changes.
fn parsed(json: &[u8], redactor: &Redactor) -> serde_json::Result<Vec<u8>> {
    rewrite(json, redactor).or_else(|e| match mend(json) {
        Some(mended) => rewrite(&mended, redactor),
        None => Err(e),
    })
}

/// `json` with each escape of half a surrogate pair (JavaScript writes a cut emoji so) made
/// `\ufffd`, of the same length. `None`: there is none.
fn mend(json: &[u8]) -> Option<Vec<u8>> {
    let unit = |at: usize| {
        let escape = json.get(at..at + 6)?.strip_prefix(b"\\u")?;
        u16::from_str_radix(std::str::from_utf8(escape).ok()?, 16).ok()
    };
    let mut mended = None;
    let mut at = 0;
    while at < json.len() {
        if json[at] != b'\\' {
            at += 1;
            continue;
        }
        match unit(at) {
            Some(0xd800..=0xdbff) if matches!(unit(at + 6), Some(0xdc00..=0xdfff)) => at += 12,
            Some(0xd800..=0xdfff) => {
                mended.get_or_insert_with(|| json.to_vec())[at + 2..at + 6]
                    .copy_from_slice(b"fffd");
                at += 6;
            }
            // Any escape: the second backslash of `\\` begins none.
            _ => at += 2,
        }
    }
    mended
}

/// What stands for a text that is JSON beyond what the parser reads: as text an escape would hide
/// a key. `None`: it is no JSON, so it is text.
fn beyond_the_parser(json: &[u8], e: &serde_json::Error) -> Option<&'static str> {
    let e = e.to_string();
    // The limit of nesting of `serde_json`, 127 levels.
    if e.starts_with("recursion limit exceeded") {
        return Some(TOO_DEEP);
    }
    let holds_more = matches!(json.trim_ascii_start().first(), Some(b'{' | b'['));
    let limits = [
        "number out of range",
        "lone leading surrogate",
        "unexpected end of hex escape",
    ];
    (holds_more && limits.iter().any(|l| e.starts_with(l))).then_some(UNREADABLE)
}

struct Rewrite<'a> {
    redactor: &'a Redactor,
    out: &'a mut Vec<u8>,
}

impl Rewrite<'_> {
    fn inner(&mut self) -> Rewrite<'_> {
        Rewrite {
            redactor: self.redactor,
            out: self.out,
        }
    }

    /// One string, number, `true`, `false` or `null`, as `serde_json` writes it.
    fn put<E: serde::de::Error>(&mut self, value: impl serde::Serialize) -> Result<(), E> {
        serde_json::to_writer(&mut *self.out, &value).map_err(E::custom)
    }

    /// A number, redacted as it is written: a secret can be all digits. Then it is a string.
    fn number<E: serde::de::Error>(&mut self, value: impl serde::Serialize) -> Result<(), E> {
        let start = self.out.len();
        self.put(value)?;
        let written = std::str::from_utf8(&self.out[start..]).map_err(E::custom)?;
        match self.redactor.text(written) {
            Cow::Borrowed(_) => Ok(()),
            Cow::Owned(clean) => {
                self.out.truncate(start);
                self.put(clean)
            }
        }
    }
}

impl<'de> DeserializeSeed<'de> for Rewrite<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, from: D) -> Result<(), D::Error> {
        from.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Rewrite<'_> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_unit<E: serde::de::Error>(mut self) -> Result<(), E> {
        self.put(())
    }

    fn visit_bool<E: serde::de::Error>(mut self, value: bool) -> Result<(), E> {
        self.put(value)
    }

    fn visit_i64<E: serde::de::Error>(mut self, value: i64) -> Result<(), E> {
        self.number(value)
    }

    fn visit_u64<E: serde::de::Error>(mut self, value: u64) -> Result<(), E> {
        self.number(value)
    }

    fn visit_f64<E: serde::de::Error>(mut self, value: f64) -> Result<(), E> {
        self.number(value)
    }

    /// Also every key.
    fn visit_str<E: serde::de::Error>(mut self, value: &str) -> Result<(), E> {
        let clean = self.redactor.text(value);
        self.put(clean.as_ref())
    }

    fn visit_seq<A: SeqAccess<'de>>(mut self, mut items: A) -> Result<(), A::Error> {
        self.out.push(b'[');
        let first = self.out.len();
        loop {
            let end = self.out.len();
            if end > first {
                self.out.push(b',');
            }
            if items.next_element_seed(self.inner())?.is_none() {
                self.out.truncate(end);
                break;
            }
        }
        self.out.push(b']');
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(mut self, mut entries: A) -> Result<(), A::Error> {
        self.out.push(b'{');
        let first = self.out.len();
        loop {
            let end = self.out.len();
            if end > first {
                self.out.push(b',');
            }
            if entries.next_key_seed(self.inner())?.is_none() {
                self.out.truncate(end);
                break;
            }
            self.out.push(b':');
            entries.next_value_seed(self.inner())?;
        }
        self.out.push(b'}');
        Ok(())
    }
}

/// Text, or anything else: replaced as a stream. What is no text is refused if it held a secret.
fn stream(
    source: &mut impl Read,
    redactor: &Redactor,
    out: &mut impl Write,
) -> Result<(), Refused> {
    let mut filter = redactor.stream();
    let mut text = Text::default();
    let mut block = vec![0; BLOCK];
    loop {
        let n = source.read(&mut block)?;
        if n == 0 {
            break;
        }
        text.push(&block[..n]);
        filter.push(&block[..n], out)?;
    }
    if filter.finish(out)? && !text.is_text() {
        return Err(Refused::Secret);
    }
    Ok(())
}

/// Line by line: a line that is JSON is replaced string by string; the lines between such lines are
/// one text, so that a key block over several of them is still found. Never refused as no text: this
/// is the transcript of the agent.
fn lines(source: &mut impl Read, redactor: &Redactor, out: &mut impl Write) -> Result<(), Refused> {
    let mut source = BufReader::with_capacity(BLOCK, source);
    let mut line = Vec::new();
    let mut other: Option<Stream> = None;
    loop {
        line.clear();
        // The line, its end, and one byte that tells that it is longer.
        (&mut source)
            .take(MAX_PARSED + 2)
            .read_until(b'\n', &mut line)?;
        if line.is_empty() {
            break;
        }
        let content = line.strip_suffix(b"\n").unwrap_or(&line);
        if content.len() as u64 > MAX_PARSED {
            return Err(Refused::TooLarge);
        }
        let json = match parsed(content, redactor) {
            Ok(json) => json,
            Err(e) => match beyond_the_parser(content, &e) {
                Some(mark) => mark.into(),
                None => {
                    other
                        .get_or_insert_with(|| redactor.stream())
                        .push(&line, out)?;
                    continue;
                }
            },
        };
        if let Some(filter) = other.take() {
            filter.finish(out)?;
        }
        out.write_all(&json)?;
        out.write_all(&line[content.len()..])?;
    }
    if let Some(filter) = other {
        filter.finish(out)?;
    }
    Ok(())
}

fn hex(hash: Sha256) -> String {
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// No variant holds a path or content.
#[derive(Debug)]
pub enum Refused {
    /// `.wb-removed-*`, `_daemon/`, not relative.
    Name,
    /// Also a link on the way.
    Missing,
    /// No regular file, or more than one link.
    NotPlain,
    /// Above a limit of size, or a `*.json` file beyond what the parser reads.
    TooLarge,
    /// Hash or size is not the declared one.
    Changed,
    /// A known secret in a file that is not text.
    Secret,
    Stopped,
    /// Reading or writing failed.
    Disk(io::Error),
}

impl From<io::Error> for Refused {
    fn from(e: io::Error) -> Refused {
        Refused::Disk(e)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    use base64::Engine as _;
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};

    use super::*;
    use crate::safe_fs::hook;
    use crate::safe_fs::testing::{Temp, mode, tree};

    const SECRET: &str = "planted-secret-0001";
    const LABEL: &str = "[REDACTED:key]";
    /// A secret that is all digits.
    const PIN: &str = "4815162342481516";

    struct Fixture {
        temp: Temp,
        attempt: Attempt,
    }

    fn fixture() -> Fixture {
        let temp = Temp::new();
        let attempt = Attempt::create(&temp.path("data/work"), "e-1").unwrap();
        Fixture { temp, attempt }
    }

    fn sha(bytes: &[u8]) -> String {
        let mut hash = Sha256::new();
        hash.update(bytes);
        hex(hash)
    }

    fn declared(path: &str, content: &[u8]) -> EvidenceCreatedPayload {
        EvidenceCreatedPayload {
            logical_path: path.to_owned(),
            sha256: sha(content),
            size_bytes: content.len() as u64,
            media_type: "text/plain".to_owned(),
        }
    }

    fn go() -> bool {
        false
    }

    impl Fixture {
        fn out(&self, name: &str) -> PathBuf {
            self.temp.path("data/work/e-1/out").join(name)
        }

        fn write(&self, path: &str, content: &[u8]) -> PathBuf {
            self.temp
                .file(&format!("data/work/e-1/out/{path}"), content)
        }

        fn open(&self, max: u64) -> Evidence {
            let secrets = vec![("key".into(), SECRET.into()), ("pin".into(), PIN.into())];
            let redactor = Redactor::with_secrets(secrets).ok().unwrap();
            let artifacts = self.temp.path("data/artifacts");
            let execution = Uuid::nil();
            Evidence::open(
                &self.attempt,
                &artifacts,
                execution,
                Arc::new(redactor),
                max,
            )
            .unwrap()
        }

        /// Name and content of everything stored, parts too.
        fn stored(&self) -> Vec<(String, Vec<u8>)> {
            let store = self
                .temp
                .path("data/artifacts")
                .join(Uuid::nil().to_string());
            let mut found: Vec<_> = fs::read_dir(store)
                .unwrap()
                .map(|e| e.unwrap())
                .map(|e| {
                    let name = e.file_name().into_string().unwrap();
                    (name, fs::read(e.path()).unwrap())
                })
                .collect();
            found.sort();
            found
        }

        /// Writes `content` at `path`, collects it, and gives what was stored for it.
        fn copy(&self, path: &str, content: &[u8]) -> Result<Vec<u8>, Refused> {
            self.write(path, content);
            let mut evidence = self.open(u64::MAX);
            for (name, _) in self.stored() {
                let store = self
                    .temp
                    .path("data/artifacts")
                    .join(Uuid::nil().to_string());
                fs::remove_file(store.join(name)).unwrap();
            }
            evidence.collect(&declared(path, content), &go)?;
            let mut stored = self.stored();
            assert_eq!(stored.len(), 1);
            let (name, bytes) = stored.remove(0);
            assert_eq!(name, sha(&bytes), "the name is the hash of the copy");
            Ok(bytes)
        }
    }

    fn name_of(refused: Result<(), Refused>) -> String {
        match refused {
            Ok(()) => "taken".to_owned(),
            Err(e) => format!("{e:?}"),
        }
    }

    #[test]
    fn a_copy_is_redacted_and_named_by_what_it_holds() {
        let f = fixture();
        let text = format!("a {SECRET} b\n");
        let copy = f.copy("dir/report.md", text.as_bytes()).unwrap();
        assert_eq!(copy, format!("a {LABEL} b\n").as_bytes());
        let store = f.temp.path("data/artifacts").join(Uuid::nil().to_string());
        assert_eq!(mode(&store), 0o700);
        assert_eq!(mode(&store.join(sha(&copy))), 0o600);
        assert_eq!(f.copy("plain.txt", b"clean").unwrap(), b"clean");
        assert_eq!(f.copy("empty", b"").unwrap(), b"");
    }

    #[test]
    fn a_name_of_the_worker_of_the_daemon_or_outside_is_refused() {
        let f = fixture();
        for path in [
            "",
            "/etc/hosts",
            "../x",
            "a/../x",
            "a//b",
            "a/./b",
            "a/",
            "a\0b",
            ".wb-removed-1",
            ".WB-Removed-1",
            ".wb-removed-1/inside",
            "_daemon/execution-log.jsonl",
            "_Daemon/x",
        ] {
            let refused = f.open(u64::MAX).collect(&declared(path, b""), &go);
            assert_eq!(name_of(refused), "Name", "{path:?}");
        }
        // Only the top of `out/` holds such names of the worker.
        f.copy("a/.wb-removed-1", b"x").unwrap();
    }

    #[test]
    fn a_link_at_any_level_is_not_followed() {
        let f = fixture();
        f.temp.file("outside/a/f", "outside");
        let outside = f.temp.path("outside");
        f.temp.dir("data/work/e-1/out/b");
        symlink(outside.join("a"), f.out("a")).unwrap();
        symlink(outside.join("a"), f.out("b/c")).unwrap();
        symlink(outside.join("a/f"), f.out("flink")).unwrap();
        let mut evidence = f.open(u64::MAX);
        for (path, why) in [
            ("a/f", "Missing"),
            ("b/c/f", "Missing"),
            ("flink", "NotPlain"),
            ("none", "Missing"),
            ("none/f", "Missing"),
        ] {
            let refused = evidence.collect(&declared(path, b"outside"), &go);
            assert_eq!(name_of(refused), why, "{path}");
        }
        assert!(f.stored().is_empty());
    }

    #[test]
    fn what_is_no_file_with_one_link_is_never_opened() {
        let f = fixture();
        f.temp.file("outside/f", "outside");
        f.temp.dir("data/work/e-1/out/folder");
        fs::hard_link(f.temp.path("outside/f"), f.out("hard")).unwrap();
        let done = std::process::Command::new("mkfifo")
            .arg(f.out("pipe"))
            .status()
            .unwrap();
        assert!(done.success());
        let opened = std::rc::Rc::new(Cell::new(false));
        let seen = opened.clone();
        let _hook = hook::set(move |_| seen.set(true));
        let mut evidence = f.open(u64::MAX);
        for path in ["pipe", "hard", "folder"] {
            let refused = evidence.collect(&declared(path, b"outside"), &go);
            assert_eq!(name_of(refused), "NotPlain", "{path}");
        }
        // The step before the open was never reached.
        assert!(!opened.get());
        assert!(f.stored().is_empty());
    }

    /// Runs `change` when `f` is about to be opened.
    fn before_open(change: impl Fn() + 'static) -> hook::Guard {
        hook::set(move |name| {
            if name == "f" {
                change();
            }
        })
    }

    #[test]
    fn what_takes_the_place_of_a_file_before_it_is_opened_is_refused() {
        type Put = fn(&Path, &Path);
        let kinds: [(&str, Put); 4] = [
            ("NotPlain", |file, outside| symlink(outside, file).unwrap()),
            ("NotPlain", |file, outside| {
                fs::hard_link(outside, file).unwrap()
            }),
            ("NotPlain", |file, _| {
                let done = std::process::Command::new("mkfifo").arg(file).status();
                assert!(done.unwrap().success());
            }),
            ("Changed", |file, _| fs::write(file, "another").unwrap()),
        ];
        for (why, put) in kinds {
            let f = fixture();
            let outside = f.temp.file("outside", "inside!");
            let file = f.write("f", b"inside!");
            let _hook = before_open(move || {
                fs::remove_file(&file).unwrap();
                put(&file, &outside);
            });
            let refused = f.open(u64::MAX).collect(&declared("f", b"inside!"), &go);
            assert_eq!(name_of(refused), why);
            assert!(f.stored().is_empty());
        }
    }

    #[test]
    fn a_folder_swapped_on_the_way_does_not_move_the_read() {
        let f = fixture();
        f.temp.file("outside/f", "outside");
        f.write("a/f", b"inside!");
        let (folder, away) = (f.out("a"), f.out("away"));
        let outside = f.temp.path("outside");
        let _hook = before_open(move || {
            fs::rename(&folder, &away).unwrap();
            symlink(&outside, &folder).unwrap();
        });
        let mut evidence = f.open(u64::MAX);
        evidence.collect(&declared("a/f", b"inside!"), &go).unwrap();
        assert_eq!(f.stored()[0].1, b"inside!");
    }

    #[test]
    fn out_is_the_folder_from_before_the_agent_ran() {
        let f = fixture();
        f.temp.file("outside/f", "outside");
        f.write("f", b"inside!");
        fs::rename(f.out(""), f.temp.path("away")).unwrap();
        symlink(f.temp.path("outside"), f.temp.path("data/work/e-1/out")).unwrap();
        let mut evidence = f.open(u64::MAX);
        evidence.collect(&declared("f", b"inside!"), &go).unwrap();
        assert_eq!(f.stored()[0].1, b"inside!");
    }

    #[test]
    fn a_hash_or_size_other_than_the_declared_one_is_refused() {
        let f = fixture();
        f.write("f", b"content");
        let mut evidence = f.open(u64::MAX);
        for other in [b"CONTENT".as_slice(), b"conten", b"content!"] {
            let refused = evidence.collect(&declared("f", other), &go);
            assert_eq!(name_of(refused), "Changed");
        }
        let mut wrong_size = declared("f", b"content");
        wrong_size.size_bytes = 8;
        assert_eq!(name_of(evidence.collect(&wrong_size, &go)), "Changed");
        assert!(f.stored().is_empty());
    }

    #[test]
    fn a_file_that_grows_while_it_is_read_is_refused() {
        let f = fixture();
        let file = f.write("f", b"content");
        let asked = Cell::new(0);
        // Asked before each read: the file is open and its size was seen.
        let grow = move || {
            asked.set(asked.get() + 1);
            if asked.get() == 1 {
                let mut more = fs::OpenOptions::new().append(true).open(&file).unwrap();
                more.write_all(b" and more").unwrap();
            }
            false
        };
        let mut evidence = f.open(100);
        let refused = evidence.collect(&declared("f", b"content"), &grow);
        assert_eq!(name_of(refused), "Changed");
        // One byte more than declared was read, and counts.
        assert_eq!(evidence.left, 92);
        assert!(f.stored().is_empty());
    }

    #[test]
    fn bytes_read_count_also_for_a_refused_file() {
        let f = fixture();
        f.write("wrong", b"twelve bytes");
        f.write("good", b"twelve bytes");
        f.write("small", b"8 bytes!");
        let mut evidence = f.open(20);
        let refused = evidence.collect(&declared("wrong", b"TWELVE BYTES"), &go);
        assert_eq!(name_of(refused), "Changed");
        let refused = evidence.collect(&declared("good", b"twelve bytes"), &go);
        assert_eq!(name_of(refused), "TooLarge");
        evidence
            .collect(&declared("small", b"8 bytes!"), &go)
            .unwrap();
        assert_eq!(evidence.left, 0);
        assert_eq!(f.stored().len(), 1);
    }

    #[test]
    fn a_file_above_a_limit_is_not_read() {
        let f = fixture();
        let big = f.write("big", b"");
        let json = f.write("big.json", b"");
        let size = |path: &Path, size: u64| {
            let file = fs::OpenOptions::new().write(true).open(path).unwrap();
            file.set_len(size).unwrap();
        };
        size(&big, MAX_FILE + 1);
        size(&json, MAX_PARSED + 1);
        let mut evidence = f.open(u64::MAX);
        for (path, size) in [("big", MAX_FILE + 1), ("big.json", MAX_PARSED + 1)] {
            let mut payload = declared(path, b"");
            payload.size_bytes = size;
            assert_eq!(name_of(evidence.collect(&payload, &go)), "TooLarge");
            // Also when the announcement says less than the file holds.
            payload.size_bytes = 1;
            assert_eq!(name_of(evidence.collect(&payload, &go)), "TooLarge");
        }
        assert_eq!(evidence.left, u64::MAX);
        assert!(f.stored().is_empty());
    }

    #[test]
    fn a_line_above_the_limit_refuses_the_file() {
        let f = fixture();
        let most = usize::try_from(MAX_PARSED).unwrap();
        let mut content = vec![b'x'; most];
        content.extend_from_slice(b"\nshort\n");
        f.copy("ok.ndjson", &content).unwrap();
        let content = vec![b'x'; most + 1];
        let refused = f.copy("long.ndjson", &content).err().unwrap();
        assert!(matches!(refused, Refused::TooLarge), "{refused:?}");
        assert!(f.stored().is_empty());
    }

    #[test]
    fn a_stop_ends_the_copy_and_leaves_no_part() {
        let f = fixture();
        f.write("f", b"content");
        let mut evidence = f.open(u64::MAX);
        let refused = evidence.collect(&declared("f", b"content"), &|| true);
        assert_eq!(name_of(refused), "Stopped");
        assert!(f.stored().is_empty());
    }

    /// Every character written as `\u00XX`: the bytes hold no secret, the parsed string does.
    fn escaped(text: &str) -> String {
        text.chars()
            .map(|c| format!("\\u{:04x}", c as u32))
            .collect()
    }

    #[test]
    fn ndjson_is_redacted_per_parsed_string_and_written_as_the_value() {
        let f = fixture();
        let key = escaped(SECRET);
        let content = format!(
            "{{ \"{key}\" : [ \"a {key}\" ] }}\r\n{{\"k\": \"{SECRET}\", \"k\": 1}}\nnot json {SECRET}\n\n[\"{key}\"]"
        );
        // Also the value of a key that a second one repeats: each is written, redacted.
        let expected = format!(
            "{{\"{LABEL}\":[\"a {LABEL}\"]}}\n{{\"k\":\"{LABEL}\",\"k\":1}}\nnot json {LABEL}\n\n[\"{LABEL}\"]"
        );
        for path in ["t.ndjson", "t.JSONL"] {
            let copy = f.copy(path, content.as_bytes()).unwrap();
            assert_eq!(String::from_utf8(copy).unwrap(), expected, "{path}");
        }
    }

    #[test]
    fn a_key_block_over_lines_that_are_no_json_is_replaced_whole() {
        let f = fixture();
        let pem = format!(
            "-----BEGIN {0} KEY-----\nc2VjcmV0Ym9keQ\n-----END {0} KEY-----",
            "PRIVATE"
        );
        let content = format!("{{\"a\":1}}\n{pem}\n{{\"b\":2}}\n");
        let copy = f.copy("t.ndjson", content.as_bytes()).unwrap();
        assert_eq!(
            String::from_utf8(copy).unwrap(),
            "{\"a\":1}\n[REDACTED:private-key]\n{\"b\":2}\n"
        );
    }

    #[test]
    fn a_json_file_is_one_value_and_broken_json_is_text() {
        let f = fixture();
        let content = format!("{{\n  \"a\": \"{}\"\n}}\n", escaped(SECRET));
        let copy = f.copy("r.json", content.as_bytes()).unwrap();
        assert_eq!(copy, format!("{{\"a\":\"{LABEL}\"}}").as_bytes());
        let copy = f.copy("r.json", format!("{{ {SECRET}").as_bytes()).unwrap();
        assert_eq!(copy, format!("{{ {LABEL}").as_bytes());
    }

    /// The parser stops at 127 levels, and as text an escape would hide a key.
    #[test]
    fn what_is_nested_deeper_than_the_parser_reads_is_not_copied_as_text() {
        let f = fixture();
        let deep = format!(
            "{}\"{}\"{}",
            "[".repeat(200),
            escaped(SECRET),
            "]".repeat(200)
        );
        let content = format!("{{\"a\":1}}\n{deep}\n{deep}");
        let copy = f.copy("deep.ndjson", content.as_bytes()).unwrap();
        assert_eq!(
            String::from_utf8(copy).unwrap(),
            format!("{{\"a\":1}}\n{TOO_DEEP}\n{TOO_DEEP}")
        );
        let refused = f.copy("deep.json", deep.as_bytes()).err().unwrap();
        assert!(matches!(refused, Refused::TooLarge), "{refused:?}");
        assert!(f.stored().is_empty());
    }

    #[test]
    fn half_a_surrogate_pair_does_not_make_a_line_text() {
        let f = fixture();
        let key = escaped(SECRET);
        // A cut emoji at the end of a string, between two, and the second half alone. A pair and
        // a backslash before `ud83d` stay what they are.
        let content = format!(
            r#"{{"a":"\ud83d","b":"{key}","c":"\uD83D\n","d":"\udc00\ud83d\ude00\\ud83d"}}"#
        );
        let expected = format!(
            "{{\"a\":\"\u{fffd}\",\"b\":\"{LABEL}\",\"c\":\"\u{fffd}\\n\",\"d\":\"\u{fffd}\u{1f600}\\\\ud83d\"}}"
        );
        for path in ["r.ndjson", "r.json"] {
            let copy = f.copy(path, content.as_bytes()).unwrap();
            assert_eq!(String::from_utf8(copy).unwrap(), expected, "{path}");
        }
    }

    #[test]
    fn a_number_out_of_range_does_not_make_a_line_text() {
        let f = fixture();
        let key = escaped(SECRET);
        let line = format!(r#" {{"k":"{key}","n":1e400}}"#);
        // Also behind half a pair, and a line that only looks like the start of a list.
        let content = format!("{line}\n[\"\\ud83d\",-1e400]\n1e400\n[info] 1e400\n");
        let copy = f.copy("r.ndjson", content.as_bytes()).unwrap();
        assert_eq!(
            String::from_utf8(copy).unwrap(),
            format!("{UNREADABLE}\n{UNREADABLE}\n1e400\n[info] 1e400\n")
        );
        for content in [line.as_str(), r#"["\ud83d",1e400]"#] {
            let refused = f.copy("r.json", content.as_bytes()).err().unwrap();
            assert!(matches!(refused, Refused::TooLarge), "{refused:?}");
        }
    }

    #[test]
    fn a_secret_of_digits_is_no_number_in_the_copy() {
        let f = fixture();
        let content = format!(r#"{{"{PIN}":[{PIN},-{PIN},{PIN}.0,48151623,-1,2.5]}}"#);
        let copy = f.copy("r.json", content.as_bytes()).unwrap();
        let copy = String::from_utf8(copy).unwrap();
        assert!(!copy.contains(PIN), "{copy}");
        assert_eq!(
            copy,
            r#"{"[REDACTED:pin]":["[REDACTED:pin]","-[REDACTED:pin]","[REDACTED:pin].0",48151623,-1,2.5]}"#
        );
    }

    #[test]
    fn a_value_is_written_as_it_is_parsed_and_no_tree_is_built() {
        let f = fixture();
        // A tree would sort the keys and keep one of the two.
        let content =
            r#" { "b" : [ 1, -2, 2.5, true, false, null, [ ], { } ], "a": "x\ny", "b": 0 } "#;
        let copy = f.copy("r.json", content.as_bytes()).unwrap();
        assert_eq!(
            String::from_utf8(copy).unwrap(),
            r#"{"b":[1,-2,2.5,true,false,null,[],{}],"a":"x\ny","b":0}"#
        );
        // A value with something behind it is no JSON.
        let copy = f.copy("r.json", b"{} {}").unwrap();
        assert_eq!(copy, b"{} {}");
    }

    #[test]
    fn a_transcript_is_never_refused_as_no_text() {
        let f = fixture();
        // A NUL, and the secret in base64 over two lines.
        let coded = base64::engine::general_purpose::STANDARD.encode(SECRET);
        let (one, two) = coded.split_at(12);
        let content = format!("\0\n{one}\n{two}\n{{\"a\":1}}\n");
        let copy = f.copy("t.ndjson", content.as_bytes()).unwrap();
        let copy = String::from_utf8(copy).unwrap();
        assert!(copy.contains("[REDACTED:base64]") && copy.ends_with("{\"a\":1}\n"));
        assert!(!copy.contains(one) && !copy.contains(two), "{copy}");
    }

    #[test]
    fn what_is_written_counts_and_stops_at_the_limit() {
        let f = fixture();
        // Each number is written longer than it was read: `1000000000000000.0`.
        let content = format!("[{}1e15]", "1e15,".repeat(9));
        f.write("r.json", content.as_bytes());
        let written = content.replace("1e15", "1000000000000000.0").len() as u64;
        let mut evidence = f.open(written + 10);
        evidence
            .collect(&declared("r.json", content.as_bytes()), &go)
            .unwrap();
        assert_eq!(evidence.left, 10);

        let limit = written - 1;
        assert!(limit > content.len() as u64);
        let mut evidence = f.open(limit);
        let refused = evidence.collect(&declared("r.json", content.as_bytes()), &go);
        assert_eq!(name_of(refused), "TooLarge");
        assert_eq!(evidence.left, 0);
        // The one copy of before, and no part.
        assert_eq!(f.stored().len(), 1);
    }

    #[test]
    fn a_stop_in_the_middle_of_a_file_leaves_no_part() {
        let f = fixture();
        let content = b"word ".repeat(BLOCK);
        f.write("f", &content);
        let asked = Cell::new(0);
        // True from the third block on: something is written by then.
        let stop = move || {
            asked.set(asked.get() + 1);
            asked.get() > 2
        };
        let mut evidence = f.open(u64::MAX);
        let refused = evidence.collect(&declared("f", &content), &stop);
        assert_eq!(name_of(refused), "Stopped");
        let read = u64::MAX - evidence.left;
        assert!(0 < read && read < content.len() as u64, "{read}");
        assert!(f.stored().is_empty());
    }

    #[test]
    fn unfinished_copies_of_an_execution_are_deleted() {
        let f = fixture();
        let artifacts = f.temp.path("data/artifacts");
        let other = Uuid::from_u128(1);
        // Neither `artifacts/` nor the folder of the execution: nothing to do.
        delete_parts(&artifacts, Uuid::nil()).unwrap();
        fs::create_dir_all(&artifacts).unwrap();
        delete_parts(&artifacts, Uuid::nil()).unwrap();
        for execution in [Uuid::nil(), other] {
            let folder = format!("data/artifacts/{execution}");
            f.temp.file(&format!("{folder}/.part-1"), "");
            f.temp.file(&format!("{folder}/abc"), "");
        }
        f.temp.file("outside/.part-2", "");
        symlink(
            f.temp.path("outside"),
            artifacts.join(Uuid::from_u128(2).to_string()),
        )
        .unwrap();
        delete_parts(&artifacts, Uuid::nil()).unwrap();
        assert!(delete_parts(&artifacts, Uuid::from_u128(2)).is_err());
        let left = |execution: Uuid| tree(&artifacts.join(execution.to_string()));
        assert_eq!(left(Uuid::nil()), ["abc"]);
        assert_eq!(left(other), [".part-1", "abc"]);
        assert!(f.temp.path("outside/.part-2").exists());
    }

    #[test]
    fn a_known_secret_in_what_is_no_text_is_refused() {
        let f = fixture();
        let late = [vec![b'a'; BLOCK + 100], vec![0xff]].concat();
        for (path, binary) in [
            ("nul", b"\0".to_vec()),
            ("latin1", vec![0xe9, b' ']),
            ("late", late),
            ("cut-character", vec![b'a', 0xc3]),
            ("r.json", b"\0".to_vec()),
        ] {
            // Without a secret it is copied byte for byte.
            assert_eq!(f.copy(path, &binary).unwrap(), binary, "{path}");
            let with = [format!("{SECRET} ").into_bytes(), binary].concat();
            let refused = f.copy(path, &with).err().unwrap();
            assert!(matches!(refused, Refused::Secret), "{path} {refused:?}");
            assert!(f.stored().is_empty(), "{path}");
        }
        // A character that two blocks share is still text.
        let text = format!("a{}{SECRET}", "\u{e9}".repeat(BLOCK));
        let copy = f.copy("long.txt", text.as_bytes()).unwrap();
        assert!(copy.ends_with(LABEL.as_bytes()));
    }

    /// `wb-domain` has its own small decoder: what a real encoder writes, it reads.
    #[test]
    fn the_shared_redaction_reads_what_the_base64_crate_writes() {
        // Its encodings hold the two characters that differ between the alphabets.
        let every: String = (0..=255u8).map(char::from).collect();
        let secret = vec![("s".to_owned(), every.clone())];
        let redactor = Redactor::with_secrets(secret).ok().unwrap();
        for engine in [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD] {
            for before in ["", "a", "ab", "abc"] {
                let coded = engine.encode(format!("{before}{every}"));
                let standard = coded.contains('+') && coded.contains('/');
                assert!(standard || coded.contains('-') && coded.contains('_'));
                let out = redactor.text(&coded);
                // The characters that encode the secret, not those of what stands before it.
                let first = before.len() * 8 / 6;
                let last = ((before.len() + every.len()) * 8 - 1) / 6;
                let (kept, rest) = (&coded[..first], &coded[last + 1..]);
                assert_eq!(out, format!("{kept}[REDACTED:base64]{rest}"), "{before}");
            }
        }
    }
}
