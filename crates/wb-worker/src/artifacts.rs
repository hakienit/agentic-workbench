//! Evidence (docs/specs/WB-010-tasks.md 2.7). The agent chose what is in `out/`: every step starts
//! from the descriptor opened before it ran, follows no link, and takes only regular files with one
//! link.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use crate::redact::Redactor;

pub const RESULT: &str = "result.json";
pub const TRANSCRIPT: &str = "transcript.ndjson";

/// What `redact` and the text check look at first.
const HEAD: usize = 8 * 1024;
/// How `replace` names what it moves aside: such a name in `out/` itself is never evidence.
const MOVED: &str = ".wb-removed-";
/// Most entries of `out/` that the scan looks at, directories and empty files too.
const MAX_ENTRIES: usize = 10_000;
/// A larger file is not read.
const MAX_FILE: u64 = 100 << 20;

const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
/// `NONBLOCK`: a FIFO opens at once and is then refused.
const READ: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);
const CREATE: OFlags = OFlags::WRONLY
    .union(OFlags::CREATE)
    .union(OFlags::EXCL)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// The lines of the agent's stdout. A file of `run/` whose name is removed at once, so the agent
/// cannot open it.
pub struct Transcript {
    file: File,
    written: u64,
    limit: u64,
    /// Lines were left out.
    cut: bool,
}

impl Transcript {
    /// `limit`: `maxArtifactBytes`; what is above it could never become evidence.
    pub fn create(run: &Path, limit: u64) -> io::Result<Self> {
        let path = run.join(format!(".transcript-{}", Uuid::now_v7()));
        let file = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)?;
        std::fs::remove_file(&path)?;
        Ok(Self {
            file,
            written: 0,
            limit,
            cut: false,
        })
    }

    /// Whole lines only.
    pub fn line(&mut self, line: &[u8]) {
        let len = line.len() as u64 + 1;
        if self.cut || len > self.limit - self.written {
            self.cut = true;
            return;
        }
        let written = self
            .file
            .write_all(line)
            .and_then(|()| self.file.write_all(b"\n"));
        match written {
            Ok(()) => self.written += len,
            Err(_) => self.cut = true,
        }
    }

    /// The first lines that fit in `budget`, from the start, and whether any is left out.
    pub fn within(&mut self, budget: u64) -> io::Result<(impl Read + '_, bool)> {
        let mut end = self.written.min(budget);
        if end < self.written {
            // Back to the last whole line.
            let mut block = [0; 8192];
            loop {
                let from = end.saturating_sub(block.len() as u64);
                let part = &mut block[..(end - from) as usize];
                self.file.seek(SeekFrom::Start(from))?;
                self.file.read_exact(part)?;
                if let Some(at) = part.iter().rposition(|b| *b == b'\n') {
                    end = from + at as u64 + 1;
                    break;
                }
                end = from;
                if end == 0 {
                    break;
                }
            }
        }
        self.file.seek(SeekFrom::Start(0))?;
        let cut = self.cut || end < self.written;
        Ok(((&mut self.file).take(end), cut))
    }
}

pub struct Evidence {
    pub logical_path: String,
    pub sha256: String,
    pub size: u64,
    pub media_type: &'static str,
}

/// Hashes and counts what is written to it.
#[derive(Default)]
struct Measure {
    hash: Sha256,
    size: u64,
}

impl Write for Measure {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.hash.update(bytes);
        self.size += bytes.len() as u64;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Copies `from` to `to`, redacted when `redactor` is given. True when anything was replaced. Fails
/// as soon as `stop` says so.
fn copy(
    mut from: impl Read,
    redactor: Option<&Redactor>,
    to: &mut impl Write,
    stop: &dyn Fn() -> bool,
) -> io::Result<bool> {
    let mut stream = redactor.map(Redactor::stream);
    let mut block = vec![0; 64 * 1024];
    loop {
        if stop() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let n = from.read(&mut block)?;
        if n == 0 {
            break;
        }
        match &mut stream {
            Some(stream) => stream.push(&block[..n], to)?,
            None => to.write_all(&block[..n])?,
        }
    }
    match stream {
        Some(stream) => stream.finish(to),
        None => Ok(false),
    }
}

/// UTF-8 without a NUL byte in the first 8 KiB.
fn is_text(file: &mut File) -> io::Result<bool> {
    let mut head = Vec::with_capacity(HEAD);
    file.take(HEAD as u64).read_to_end(&mut head)?;
    file.seek(SeekFrom::Start(0))?;
    let utf8 = match std::str::from_utf8(&head) {
        Ok(_) => true,
        // A character cut in two by the 8 KiB border.
        Err(e) => head.len() == HEAD && e.error_len().is_none(),
    };
    Ok(utf8 && !head.contains(&0))
}

fn media_type(path: &str, text: bool) -> &'static str {
    match path.rsplit_once('.').map_or("", |(_, ext)| ext) {
        "json" => "application/json",
        "ndjson" => "application/x-ndjson",
        "md" => "text/markdown",
        "html" => "text/html",
        "xml" => "application/xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        _ if text => "text/plain",
        _ => "application/octet-stream",
    }
}

/// The rules of 06 section 2.1; `_daemon/` is the daemon's, and `MOVED` what `replace` moved aside.
fn valid_name(path: &str) -> bool {
    path.len() <= 1024
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|s| (1..=255).contains(&s.len()) && s != "." && s != "..")
        && path
            .split('/')
            .next()
            .is_some_and(|top| top != "_daemon" && !top.starts_with(MOVED))
}

/// A name of the agent's, fit for a log line.
fn shown(redactor: &Redactor, name: &str) -> String {
    redactor.text(name).escape_debug().to_string()
}

pub struct OutDir(OwnedFd);

impl OutDir {
    pub fn open(path: &Path) -> io::Result<Self> {
        Ok(Self(rustix::fs::open(path, DIRECTORY, Mode::empty())?))
    }

    /// Moves whatever stands at `name` aside inside `out/`, neither opened nor followed, and writes a
    /// new file there. Deleting it would need permissions the agent may have taken away.
    pub fn replace(&self, name: &str, content: &mut impl Read) -> io::Result<()> {
        // The agent may have taken the write permission away.
        rustix::fs::fchmod(&self.0, Mode::RWXU)?;
        let moved = format!("{MOVED}{}", Uuid::now_v7());
        match rustix::fs::renameat(&self.0, name, &self.0, &moved) {
            Ok(()) | Err(rustix::io::Errno::NOENT) => {}
            Err(e) => return Err(e.into()),
        }
        let file = rustix::fs::openat(&self.0, name, CREATE, Mode::RUSR | Mode::WUSR)?;
        let copied = io::copy(content, &mut File::from(file));
        if copied.is_err() {
            // Half a file is not evidence.
            let _ = rustix::fs::unlinkat(&self.0, name, AtFlags::empty());
        }
        copied?;
        Ok(())
    }

    /// Opens `path` below `out/`, one segment at a time, so that no segment is followed as a link.
    fn open_at(&self, path: &str, last: OFlags) -> io::Result<OwnedFd> {
        let mut segments = path.split('/').peekable();
        let mut fd = self.0.try_clone()?;
        while let Some(segment) = segments.next() {
            let flags = if segments.peek().is_some() {
                DIRECTORY
            } else {
                last
            };
            fd = rustix::fs::openat(&fd, segment, flags, Mode::empty())?;
        }
        Ok(fd)
    }

    /// The names of the regular files with one link, by path, without our two in `out/` itself.
    fn files(&self, redactor: &Redactor, stop: &dyn Fn() -> bool) -> Vec<String> {
        let ours = [RESULT, TRANSCRIPT];
        let mut found = Vec::new();
        let mut dirs = vec![String::new()];
        let mut left = MAX_ENTRIES;
        'walk: while let Some(prefix) = dirs.pop() {
            if stop() {
                break;
            }
            let dir = if prefix.is_empty() {
                self.0.try_clone()
            } else {
                self.open_at(&prefix, DIRECTORY)
            };
            // One entry more than what is left tells that there is more.
            let max = left + ours.len() + 1;
            let Ok((dir, entries)) = dir.and_then(|d| names(&d, max).map(|n| (d, n))) else {
                crate::log(&format!(
                    "evidence: cannot read the directory {}",
                    shown(redactor, &prefix)
                ));
                continue;
            };
            for name in entries {
                if prefix.is_empty() && ours.iter().any(|s| name.to_str() == Some(*s)) {
                    continue;
                }
                if left == 0 {
                    crate::log(&format!(
                        "evidence: out/ holds more than {MAX_ENTRIES} entries; the rest is left out"
                    ));
                    break 'walk;
                }
                left -= 1;
                let Some(text) = name.to_str() else {
                    crate::log("evidence: a name that is not UTF-8 is skipped");
                    continue;
                };
                let path = match prefix.as_str() {
                    "" => text.to_owned(),
                    _ => format!("{prefix}/{text}"),
                };
                // A name that holds a secret would be changed by redaction and name no file.
                if !valid_name(&path) || redactor.text(&path) != path.as_str() {
                    crate::log(&format!(
                        "evidence: the name {} is skipped",
                        shown(redactor, &path)
                    ));
                    continue;
                }
                let stat = rustix::fs::statat(&dir, &name, AtFlags::SYMLINK_NOFOLLOW);
                match stat.map(|s| (FileType::from_raw_mode(s.st_mode), s.st_nlink)) {
                    Ok((FileType::Directory, _)) => dirs.push(path),
                    Ok((FileType::RegularFile, 1)) => found.push(path),
                    _ => crate::log(&format!(
                        "evidence: {} is no regular file with one link",
                        shown(redactor, &path)
                    )),
                }
            }
        }
        found.sort();
        found
    }

    /// One file: redacted if it is text, replaced by a new file if that changed it. `None`: above
    /// `room`.
    fn take(
        &self,
        path: &str,
        redactor: Option<&Redactor>,
        room: &mut u64,
        stop: &dyn Fn() -> bool,
    ) -> io::Result<Option<Evidence>> {
        let mut file = File::from(self.open_at(path, READ)?);
        // Asked again on the open file: the name may stand for something else by now.
        let stat = rustix::fs::fstat(&file)?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile || stat.st_nlink != 1 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // Above this nothing is read, and what is appended meanwhile is not read either.
        let size = stat.st_size.unsigned_abs();
        if size > (*room).min(MAX_FILE) {
            return Ok(None);
        }
        // What is read is spent, also when the file is then refused: files that grow by redaction,
        // or cannot be rewritten, are not read without end.
        let before = *room;
        *room -= size;
        let text = is_text(&mut file)?;
        let redactor = redactor.filter(|_| text);
        let mut measure = Measure::default();
        let changed = copy((&mut file).take(size), redactor, &mut measure, stop)?;
        if measure.size > before {
            return Ok(None);
        }
        if changed {
            file.seek(SeekFrom::Start(0))?;
            let (parent, name) = match path.rsplit_once('/') {
                Some((parent, name)) => (self.open_at(parent, DIRECTORY)?, name),
                None => (self.0.try_clone()?, path),
            };
            let new = format!(".wb-redacted-{}", Uuid::now_v7());
            let target = rustix::fs::openat(&parent, &new, CREATE, Mode::RUSR | Mode::WUSR)?;
            // Never written through: the new file takes the name.
            let from = (&mut file).take(size);
            let written = copy(from, redactor, &mut File::from(target), stop).and_then(|_| {
                rustix::fs::renameat(&parent, &new, &parent, name).map_err(io::Error::from)
            });
            if let Err(e) = written {
                let _ = rustix::fs::unlinkat(&parent, &new, AtFlags::empty());
                return Err(e);
            }
        }
        let mut sha256 = String::with_capacity(64);
        for byte in measure.hash.finalize() {
            sha256.push_str(&format!("{byte:02x}"));
        }
        *room = before - measure.size;
        Ok(Some(Evidence {
            logical_path: path.to_owned(),
            sha256,
            size: measure.size,
            media_type: media_type(path, text),
        }))
    }

    /// Writes `result.json` and the transcript, then scans `out/` once, until `stop`. What cannot be
    /// written or read is logged and left out. Sorted by path.
    pub fn collect(
        &self,
        result: &[u8],
        transcript: &mut Transcript,
        redactor: &Redactor,
        max_bytes: u64,
        stop: &dyn Fn() -> bool,
    ) -> Vec<Evidence> {
        let mut written = Vec::new();
        match self.replace(RESULT, &mut { result }) {
            Ok(()) => written.push(RESULT),
            Err(_) => crate::log("evidence: cannot write result.json"),
        }
        let budget = max_bytes.saturating_sub(result.len() as u64).min(MAX_FILE);
        let copied = transcript.within(budget).and_then(|(mut lines, cut)| {
            if cut {
                crate::log("evidence: the transcript is cut to what fits");
            }
            self.replace(TRANSCRIPT, &mut lines)
        });
        match copied {
            Ok(()) => written.push(TRANSCRIPT),
            Err(_) => crate::log("evidence: cannot write transcript.ndjson"),
        }
        let others = self.files(redactor, stop);
        let ours = written.iter().map(|name| (name.to_string(), false));
        let mut evidence = Vec::new();
        let mut room = max_bytes;
        // Our two files come first and are always taken.
        for (path, agents) in ours.chain(others.into_iter().map(|path| (path, true))) {
            let taken = if !agents {
                // Filtered string by string when written. A second pass over the whole text could
                // join two strings into one match, and hide what stands between them.
                self.take(&path, None, &mut room, &|| false)
            } else if stop() {
                break;
            } else {
                self.take(&path, Some(redactor), &mut room, stop)
            };
            match taken {
                Ok(Some(file)) => evidence.push(file),
                Ok(None) => crate::log(&format!(
                    "evidence: {} is above maxArtifactBytes or 100 MiB",
                    shown(redactor, &path)
                )),
                Err(_) => crate::log(&format!("evidence: cannot read {}", shown(redactor, &path))),
            }
        }
        if stop() {
            crate::log("evidence: the scan is stopped; the rest is left out");
        }
        evidence.sort_by(|a, b| a.logical_path.cmp(&b.logical_path));
        evidence
    }
}

/// The first `max` entries of a directory, without `.` and `..`, all read before any is touched.
fn names(dir: &OwnedFd, max: usize) -> io::Result<Vec<std::ffi::OsString>> {
    let mut names = Vec::new();
    for entry in Dir::read_from(dir)? {
        if names.len() == max {
            break;
        }
        let name = entry?.file_name().to_bytes().to_vec();
        if name != b"." && name != b".." {
            names.push(OsStr::from_bytes(&name).to_owned());
        }
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Temp;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    fn sha(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    struct Fixture {
        temp: Temp,
        out: OutDir,
        transcript: Transcript,
    }

    fn fixture() -> Fixture {
        let temp = Temp::new();
        for dir in ["out", "run", "elsewhere"] {
            std::fs::create_dir(temp.path(dir)).unwrap();
        }
        let out = OutDir::open(&temp.path("out")).unwrap();
        let transcript = Transcript::create(&temp.path("run"), u64::MAX).unwrap();
        Fixture {
            temp,
            out,
            transcript,
        }
    }

    impl Fixture {
        fn write(&self, path: &str, content: &[u8]) {
            let path = self.temp.path("out").join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }

        fn collect(&mut self, max: u64) -> Vec<Evidence> {
            let redactor = Redactor::new(None);
            self.out
                .collect(b"{}", &mut self.transcript, &redactor, max, &|| false)
        }
    }

    fn paths(evidence: &[Evidence]) -> Vec<&str> {
        evidence.iter().map(|e| e.logical_path.as_str()).collect()
    }

    #[test]
    fn the_transcript_has_no_name_in_run() {
        let f = fixture();
        assert_eq!(std::fs::read_dir(f.temp.path("run")).unwrap().count(), 0);
    }

    #[test]
    fn the_scan_takes_only_regular_files_with_one_link_and_a_valid_name() {
        let mut f = fixture();
        let secret = f.temp.path("elsewhere/secret");
        std::fs::write(&secret, "outside").unwrap();
        let out = f.temp.path("out");
        f.write("b/report.md", b"# ok");
        f.write("a.bin", &[0, 1, 2]);
        f.write(".wb-removed-x", b"no");
        f.write(".wb-removed-y/z", b"no");
        // Only in `out/` itself is the name ours.
        f.write("d/.wb-removed-x", b"x");
        f.write("_daemon/x", b"no");
        f.write("back\\slash", b"no");
        f.write("new\nline", b"no");
        f.write(&format!("ghp_{}", "x".repeat(36)), b"no");
        symlink(&secret, out.join("link")).unwrap();
        symlink(f.temp.path("elsewhere"), out.join("dirlink")).unwrap();
        std::fs::hard_link(&secret, out.join("hard")).unwrap();
        for fifo in [out.join("fifo"), out.join("b/fifo")] {
            assert!(
                std::process::Command::new("mkfifo")
                    .arg(fifo)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let _socket = std::os::unix::net::UnixListener::bind(out.join("s")).ok();
        let found = f.collect(1 << 20);
        assert_eq!(
            paths(&found),
            [
                "a.bin",
                "b/report.md",
                "d/.wb-removed-x",
                "result.json",
                "transcript.ndjson"
            ]
        );
        assert_eq!(found[0].media_type, "application/octet-stream");
        assert_eq!((found[1].media_type, found[1].size), ("text/markdown", 4));
        assert_eq!(found[1].sha256, sha(b"# ok"));
    }

    #[test]
    fn a_text_file_with_a_key_is_replaced_by_a_new_file_and_a_binary_one_is_not() {
        use std::os::unix::fs::MetadataExt as _;
        let mut f = fixture();
        let key = format!("ghp_{}", "x".repeat(36));
        f.write("d/notes.txt", format!("token {key}\n").as_bytes());
        f.write("blob", format!("\0{key}").as_bytes());
        let path = f.temp.path("out/d/notes.txt");
        let before = std::fs::metadata(&path).unwrap().ino();
        // Held open: a new file cannot get the number of the old one.
        let old = File::open(&path).unwrap();
        let found = f.collect(1 << 20);
        let clean = b"token [REDACTED:github-token]\n";
        assert_eq!(std::fs::read(&path).unwrap(), clean);
        assert_ne!(std::fs::metadata(&path).unwrap().ino(), before);
        drop(old);
        let notes = found
            .iter()
            .find(|e| e.logical_path == "d/notes.txt")
            .unwrap();
        assert_eq!((notes.sha256.as_str(), notes.size), (&*sha(clean), 30));
        let blob = std::fs::read(f.temp.path("out/blob")).unwrap();
        assert!(blob.ends_with(key.as_bytes()));
        assert_eq!(std::fs::read_dir(f.temp.path("out/d")).unwrap().count(), 1);
    }

    #[test]
    fn whatever_stands_at_the_two_names_is_moved_aside_and_no_link_is_followed() {
        let mut f = fixture();
        let kept = f.temp.path("elsewhere/kept");
        std::fs::write(&kept, "kept").unwrap();
        f.write("result.json/a/b/c", b"x");
        f.write("result.json/a/d", b"x");
        symlink(
            f.temp.path("elsewhere"),
            f.temp.path("out/result.json/a/b/link"),
        )
        .unwrap();
        symlink(&kept, f.temp.path("out/transcript.ndjson")).unwrap();
        f.transcript.line(b"line");
        std::fs::set_permissions(f.temp.path("out"), std::fs::Permissions::from_mode(0o500))
            .unwrap();
        let found = f.collect(1 << 20);
        assert_eq!(paths(&found), ["result.json", "transcript.ndjson"]);
        assert_eq!(
            std::fs::read(f.temp.path("out/result.json")).unwrap(),
            b"{}"
        );
        assert_eq!(
            std::fs::read(f.temp.path("out/transcript.ndjson")).unwrap(),
            b"line\n"
        );
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "kept");
        // The two files, and what stood at their names.
        assert_eq!(std::fs::read_dir(f.temp.path("out")).unwrap().count(), 4);
    }

    #[test]
    fn a_locked_directory_at_a_name_is_moved_aside() {
        let mut f = fixture();
        let out = f.temp.path("out");
        let elsewhere = f.temp.path("elsewhere");
        std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o500)).unwrap();
        for name in ["result.json", "transcript.ndjson"] {
            f.write(&format!("{name}/a/b"), b"x");
            symlink(&elsewhere, out.join(name).join("link")).unwrap();
        }
        for (dir, mode) in [
            ("result.json/a", 0o000),
            ("result.json", 0o000),
            ("transcript.ndjson/a", 0o500),
            ("transcript.ndjson", 0o500),
        ] {
            std::fs::set_permissions(out.join(dir), std::fs::Permissions::from_mode(mode)).unwrap();
        }
        let found = f.collect(1 << 20);
        assert_eq!(paths(&found), ["result.json", "transcript.ndjson"]);
        for name in ["result.json", "transcript.ndjson"] {
            assert!(out.join(name).is_file(), "{name}");
        }
        for entry in std::fs::read_dir(&out).unwrap() {
            let entry = entry.unwrap().path();
            if entry.is_dir() {
                // So that the temporary folder can be removed.
                for dir in [entry.clone(), entry.join("a")] {
                    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
                }
            }
        }
        let mode = std::fs::metadata(&elsewhere).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o500, "a link was followed");
        std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn a_write_that_fails_leaves_no_half_file() {
        struct Breaks(bool);
        impl Read for Breaks {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if std::mem::replace(&mut self.0, true) {
                    return Err(io::ErrorKind::Other.into());
                }
                buf[0] = b'x';
                Ok(1)
            }
        }
        let f = fixture();
        let written = f.out.replace(RESULT, &mut Breaks(false));
        assert!(written.is_err());
        assert!(!f.temp.path("out/result.json").exists());
    }

    #[test]
    fn the_scan_looks_at_no_more_than_10_000_entries() {
        let mut f = fixture();
        for n in 0..MAX_ENTRIES + 5 {
            f.write(&format!("e{n}"), b"");
        }
        let found = f.collect(1 << 20);
        assert_eq!(found.len(), MAX_ENTRIES + 2);
        let found = paths(&found);
        assert!(found.contains(&RESULT) && found.contains(&TRANSCRIPT));
    }

    #[test]
    fn our_two_files_are_not_redacted_a_second_time() {
        let mut f = fixture();
        let redactor = Redactor::new(None);
        // An `Edit` call with the two halves of a key header in two strings, in this order.
        let call = r#"{"type":"assistant","name":"Edit","input":{"old_string":"-----BEGIN ","new_string":"PRIVATE KEY-----"}}"#;
        // As one text they would be a match; no string alone is one.
        assert_ne!(redactor.text(call), call);
        let lines = format!("{call}\n{}\n", r#"{"type":"result"}"#);
        for line in lines.lines() {
            f.transcript.line(line.as_bytes());
        }
        f.out.collect(
            call.as_bytes(),
            &mut f.transcript,
            &redactor,
            1 << 20,
            &|| false,
        );
        let read = |name: &str| std::fs::read_to_string(f.temp.path("out").join(name)).unwrap();
        assert_eq!(read(TRANSCRIPT), lines);
        assert_eq!(read(RESULT), call);
    }

    #[test]
    fn a_file_above_100_mib_is_not_read_and_the_transcript_stops_there() {
        let mut f = fixture();
        f.transcript = Transcript::create(&f.temp.path("run"), u64::MAX).unwrap();
        let line = vec![b'x'; (1 << 20) - 1];
        for _ in 0..101 {
            f.transcript.line(&line);
        }
        f.write("kept", b"x");
        let large = File::create(f.temp.path("out/large")).unwrap();
        large.set_len(MAX_FILE + 1).unwrap();
        let found = f.collect(1 << 30);
        assert_eq!(paths(&found), ["kept", RESULT, TRANSCRIPT]);
        assert_eq!(found[2].size, MAX_FILE);
    }

    #[test]
    fn a_file_that_was_read_and_refused_takes_its_room() {
        let mut f = fixture();
        // Redaction makes `a` grow from 8 bytes to 18.
        f.write("a", b"abcdefgh");
        f.write("b", b"bbbb");
        let redactor = Redactor::new(Some("abcdefgh".into()));
        // 10 bytes are left after `result.json`: `a` does not fit, and reading it leaves 2.
        let found = f
            .out
            .collect(b"{}", &mut f.transcript, &redactor, 12, &|| false);
        assert_eq!(paths(&found), [RESULT, TRANSCRIPT]);
    }

    #[test]
    fn a_stopped_scan_keeps_our_two_files_and_leaves_a_file_half_read() {
        let mut f = fixture();
        f.write("big", &vec![b'x'; 4 << 20]);
        let redactor = Redactor::new(None);
        for asked in [0, 8] {
            let calls = std::cell::Cell::new(0);
            // True from the call after the `asked` first ones: at once, or in the middle of `big`.
            let stop = || calls.replace(calls.get() + 1) >= asked;
            let found = f
                .out
                .collect(b"{}", &mut f.transcript, &redactor, 1 << 30, &stop);
            assert_eq!(paths(&found), [RESULT, TRANSCRIPT], "{asked}");
        }
    }

    #[test]
    fn result_and_transcript_count_first_and_the_transcript_is_cut_after_a_line() {
        let mut f = fixture();
        f.write("a", b"12345");
        f.write("b", b"123");
        for line in ["aaaa", "bbbb", "cccc"] {
            f.transcript.line(line.as_bytes());
        }
        // result.json 2, transcript 10 of its 15, then 3 of 4 left: only `b` fits.
        let found = f.collect(16);
        assert_eq!(paths(&found), ["b", "result.json", "transcript.ndjson"]);
        assert_eq!(
            std::fs::read(f.temp.path("out/transcript.ndjson")).unwrap(),
            b"aaaa\nbbbb\n"
        );
        assert!(found.iter().map(|e| e.size).sum::<u64>() <= 16);
        // Not even one line fits.
        f.collect(4);
        let cut = std::fs::read(f.temp.path("out/transcript.ndjson")).unwrap();
        assert!(cut.is_empty());
    }

    #[test]
    fn the_transcript_file_holds_whole_lines_up_to_its_limit() {
        let temp = Temp::new();
        let mut t = Transcript::create(&temp.path(""), 8).unwrap();
        for line in ["abc", "defgh", "i"] {
            t.line(line.as_bytes());
        }
        let (mut lines, cut) = t.within(100).unwrap();
        let mut text = String::new();
        lines.read_to_string(&mut text).unwrap();
        assert_eq!((text.as_str(), cut), ("abc\n", true));
    }

    #[test]
    fn after_out_was_deleted_there_is_no_evidence_and_no_new_out() {
        let mut f = fixture();
        std::fs::remove_dir(f.temp.path("out")).unwrap();
        assert!(f.collect(1 << 20).is_empty());
        assert!(!f.temp.path("out").exists());
    }

    #[test]
    fn a_link_put_where_out_stood_gets_nothing() {
        let mut f = fixture();
        std::fs::remove_dir(f.temp.path("out")).unwrap();
        symlink(f.temp.path("elsewhere"), f.temp.path("out")).unwrap();
        assert!(f.collect(1 << 20).is_empty());
        assert_eq!(
            std::fs::read_dir(f.temp.path("elsewhere")).unwrap().count(),
            0
        );
        assert!(OutDir::open(&f.temp.path("out")).is_err());
    }
}
