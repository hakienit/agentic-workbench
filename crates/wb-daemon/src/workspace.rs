//! The folders of an attempt (docs/specs/WB-010-tasks.md 10.7). Built in B-04.

use std::cell::Cell;
use std::collections::{BTreeSet, HashSet};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::{self, DirBuilder, File};
use std::io::{self, Read as _, Write as _};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustix::fs::{AtFlags, FileType, Mode, OFlags};

use crate::failpoint::{self, Stop};
use crate::ignored::{self, Env, Rules, about};
use crate::safe_fs::{self, CREATE, DIRECTORY, READ, device, kind, names, stat};
use crate::{grants, sandbox};

const REPO: &str = "repo";
const CONFIG: &str = "repo-agent-config";
const OUT: &str = "out";
const RUN: &str = "run";
/// What a stop deletes, `run/` first. `repo/` stays: it can be large.
const STOP_FOLDERS: [&str; 4] = [RUN, "home", "tmp", OUT];

/// Most entries of a repository, and most levels below its root.
const MAX_ENTRIES: u64 = 1_000_000;
const MAX_DEPTH: usize = 100;
/// The longest that reading and matching the ignore rules of one copy take, added up.
const RULE_TIME: Duration = Duration::from_secs(60);
/// Lines about the rules and about `.git` that one copy writes; then one with the number of the
/// rest.
const RULE_LINES: usize = 20;
/// The configuration of a repository in a copy (WB-010 tasks-ignored-files, section 5): written by
/// us, never from the bytes of the source.
const CONFIG_SHA1: &str = "[core]\n\trepositoryformatversion = 0\n";
const CONFIG_SHA256: &str =
    "[core]\n\trepositoryformatversion = 1\n[extensions]\n\tobjectformat = sha256\n";
/// Git refuses a repository of version 1 with an extension that it does not know.
const CONFIG_REFUSED: &str =
    "[core]\n\trepositoryformatversion = 1\n[extensions]\n\tnotCopiedByWbDaemon = true\n";
const HEAD_REFUSED: &str = "ref: refs/heads/.invalid\n";
/// Added for a bare folder: git refuses a work tree there, as in the source.
const CONFIG_BARE: &str = "[core]\n\tbare = true\n";
/// What is not followed in the configuration of a repository, and said when it is there.
const NOT_FOLLOWED: [&str; 5] = [
    "excludesfile",
    "include",
    "ignorecase",
    "sparsecheckout",
    "worktreeconfig",
];
/// The longest `delete` and `delete_run` take; what is left goes with a later `delete_leftover`.
pub(crate) const DELETE_LIMIT: Duration = Duration::from_secs(30);

/// Device and inode.
pub type Inode = (u64, u64);

/// What the copy leaves out (WB-010 part C, 3.3). The default leaves out nothing.
#[derive(Debug, Default)]
pub struct Deny {
    /// The places below the repository, relative to it: each becomes an empty file or folder, and
    /// what it has is not read.
    pub places: BTreeSet<PathBuf>,
    /// Another name of one of these ends the copy.
    pub files: HashSet<Inode>,
}

/// A hard link to a denied file, or a folder that is there twice.
#[derive(Debug)]
struct SecondName;

impl std::fmt::Display for SecondName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("another name of a denied file")
    }
}

impl std::error::Error for SecondName {}

pub fn second_name() -> io::Error {
    io::Error::other(SecondName)
}

pub fn is_second_name(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|inner| inner.is::<SecondName>())
}

/// Device and inode of an open file.
fn inode_of(found: &rustix::fs::Stat) -> Inode {
    // The casts: the types differ between Linux and macOS.
    #[allow(clippy::unnecessary_cast, clippy::cast_sign_loss)]
    let inode = (found.st_dev as u64, found.st_ino as u64);
    inode
}

fn refuse_second_name(found: &rustix::fs::Stat, deny: &Deny) -> io::Result<()> {
    if deny.files.contains(&inode_of(found)) {
        return Err(second_name());
    }
    Ok(())
}

/// Descriptors of the attempt directory and of `out/`.
pub struct Attempt {
    work: OwnedFd,
    name: OsString,
    dir: OwnedFd,
    out: OwnedFd,
    dev: u64,
    /// The data directory, resolved: the folder that holds `work/`.
    data: PathBuf,
}

/// Opens `work/`.
fn open_work(work: &Path) -> io::Result<OwnedFd> {
    Ok(rustix::fs::open(work, DIRECTORY, Mode::empty())?)
}

fn invalid(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, what)
}

fn asked(stopped: &dyn Fn() -> bool) -> io::Result<()> {
    if stopped() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Ok(())
}

/// `None` for what is gone.
fn present<T>(found: io::Result<T>) -> io::Result<Option<T>> {
    match found {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        other => other.map(Some),
    }
}

/// One name, no path.
fn plain_name(name: impl AsRef<OsStr>) -> bool {
    let name = name.as_ref();
    let mut parts = Path::new(name).components();
    matches!(parts.next(), Some(Component::Normal(n)) if n == name) && parts.next().is_none()
}

/// Device and inode, however the path is written.
fn inode_at(path: &Path) -> io::Result<Inode> {
    let meta = fs::metadata(path)?;
    Ok((meta.dev(), meta.ino()))
}

/// Refuses a source that is the data directory, lies inside it or holds it. It judges the folder
/// that is open, whatever stands at its path by now.
fn apart(source: &OwnedFd, data: &Path) -> io::Result<()> {
    let data_is = inode_at(data)?;
    let source_is = inode_of(&rustix::fs::fstat(source)?);
    // Upwards by `..` from the descriptor, which needs no right to read a folder. At the root
    // `..` is the root again.
    let (mut up, mut here) = (PathBuf::from("."), source_is);
    loop {
        if here == data_is {
            return Err(invalid("the source lies inside the data directory"));
        }
        up.push("..");
        let above = inode_of(&rustix::fs::statat(source, &up, AtFlags::empty())?);
        if above == here {
            break;
        }
        here = above;
    }
    for above in data.ancestors() {
        if inode_at(above)? == source_is {
            return Err(invalid("the source holds the data directory"));
        }
    }
    Ok(())
}

impl Attempt {
    pub fn create(work: &Path, name: &str) -> io::Result<Attempt> {
        if !plain_name(name) {
            return Err(invalid("the name of an attempt is one name"));
        }
        DirBuilder::new().recursive(true).mode(0o700).create(work)?;
        let work_fd = open_work(work)?;
        let dev = device(&rustix::fs::fstat(&work_fd)?);
        let data = fs::canonicalize(work)?
            .parent()
            .ok_or_else(|| invalid("work/ has no parent"))?
            .to_owned();
        let name = OsString::from(name);
        safe_fs::make_dir(&work_fd, &name)?;
        let dir = safe_fs::open_dir(&work_fd, &name, dev)?;
        for folder in [REPO, "home", "tmp", OUT, RUN] {
            safe_fs::make_dir(&dir, OsStr::new(folder))?;
        }
        let out = safe_fs::open_dir(&dir, OsStr::new(OUT), dev)?;
        Ok(Attempt {
            work: work_fd,
            name,
            dir,
            out,
            dev,
            data,
        })
    }

    /// `home/` with an empty file for each of `files`, before a container is created (WB-010 part D,
    /// 1.3): the runtime then makes nothing.
    pub fn home_files(&self, files: &[PathBuf]) -> io::Result<()> {
        let home = safe_fs::open_dir(&self.dir, OsStr::new("home"), self.dev)?;
        make_files(&home, self.dev, files)
    }

    /// `out/`, as it was made before the agent ran.
    pub fn out(&self) -> &OwnedFd {
        &self.out
    }

    /// `stopped` is asked between entries and blocks; true ends the copy with `Interrupted`.
    /// `held`: the folder that `source` names, open already. Then the path is not resolved again,
    /// and the copy is made from the descriptor.
    ///
    /// What git ignores is left out, and of each `.git` only the closed list comes in. `env`: the
    /// home of the user whose ignore file counts. `log`: the lines of this execution, among them
    /// why the copy ended. The number of entries left out, an ignored folder as one.
    pub fn copy_repo(
        &self,
        source: &Path,
        held: Option<OwnedFd>,
        deny: &Deny,
        env: Env,
        log: &dyn Fn(&str),
        stopped: &dyn Fn() -> bool,
    ) -> io::Result<u64> {
        let run = Run::new(log, RULE_TIME);
        self.copy_run(source, held, deny, env, &run, stopped)
    }

    fn copy_run(
        &self,
        source: &Path,
        held: Option<OwnedFd>,
        deny: &Deny,
        env: Env,
        run: &Run,
        stopped: &dyn Fn() -> bool,
    ) -> io::Result<u64> {
        let copy = || -> io::Result<u64> {
            if !source.is_absolute() {
                return Err(invalid("the source path is not absolute"));
            }
            let from = match held {
                Some(folder) => folder,
                // Resolved once; from here on the descriptor.
                None => rustix::fs::open(fs::canonicalize(source)?, DIRECTORY, Mode::empty())?,
            };
            apart(&from, &self.data)?;
            let to = safe_fs::open_dir(&self.dir, OsStr::new(REPO), self.dev)?;
            let mut clock = Clock {
                left: run.rule_time,
            };
            let (prefix, rules) = clock.run(stopped, |late| {
                let user = Rules::of_user(env)?;
                for line in user.notes() {
                    run.note(format_args!("{line}"));
                }
                let dev = device(&rustix::fs::fstat(&from)?);
                above(&from, &|found| device(found) != dev, user, run, late)
            })?;
            let start = Start {
                prefix,
                rules,
                clock,
            };
            copy_tree(
                &from,
                &to,
                start,
                deny,
                (MAX_ENTRIES, MAX_DEPTH),
                run,
                stopped,
            )
        };
        let done = copy();
        run.rest();
        match &done {
            Ok(left_out) => {
                (run.log)(&format!("{left_out} entries that git ignores are left out"));
            }
            // A stop is no cause, and another name of a denied file has a line of its own.
            Err(e) if e.kind() != io::ErrorKind::Interrupted && !is_second_name(e) => {
                (run.log)(&format!("cannot prepare a workspace from {source:?}: {e}"));
            }
            Err(_) => {}
        }
        done
    }

    /// Moves every entry of `repo/` with one of these names to `repo-agent-config/`.
    pub fn move_config(&self, names: &[String]) -> io::Result<()> {
        let names: Vec<&str> = names.iter().map(|n| n.trim_end_matches('/')).collect();
        if !names.iter().all(plain_name) {
            return Err(invalid("a configuration path is more than one name"));
        }
        let repo = safe_fs::open_dir(&self.dir, OsStr::new(REPO), self.dev)?;
        safe_fs::make_dir(&self.dir, OsStr::new(CONFIG))?;
        let to = safe_fs::open_dir(&self.dir, OsStr::new(CONFIG), self.dev)?;
        move_out(&repo, &to, &names, self.dev)
    }

    /// For a stop: `run/`, `home/`, `tmp/` and `out/`, in this order, until `until` at the latest.
    /// They can hold what the agent wrote, so every one is tried also after an error; the first
    /// error is returned after the last try. What is left stays for the sweep. Copy the evidence
    /// before: `out/` goes.
    pub fn delete_run(&self, until: Instant) -> io::Result<()> {
        // The agent may have taken the write permission away.
        let mut first = rustix::fs::fchmod(&self.dir, Mode::RWXU)
            .err()
            .map(io::Error::from);
        failpoint::stop(Stop::Delete);
        for folder in STOP_FOLDERS {
            if let Err(e) = safe_fs::remove(&self.dir, OsStr::new(folder), self.dev, until) {
                first.get_or_insert(e);
            }
        }
        first.map_or(Ok(()), Err)
    }

    /// `run/` first. After an error `delete_leftover` tries again.
    pub fn delete(self) -> io::Result<()> {
        rustix::fs::fchmod(&self.work, Mode::RWXU)?;
        let until = Instant::now() + DELETE_LIMIT;
        delete_attempt(&self.work, &self.name, self.dev, until)
    }
}

/// Each of `files` as an empty file below `root`, with its folders: one part at a time from the
/// descriptor, and no link is followed. The names come from an image, so all of them are checked
/// before anything is made.
pub fn make_files(root: &OwnedFd, dev: u64, files: &[PathBuf]) -> io::Result<()> {
    if !files
        .iter()
        .all(|file| sandbox::clean_parts(file.as_os_str().as_bytes()))
    {
        return Err(invalid("the name of a file of the home folder"));
    }
    for file in files {
        let folder = made(root, file.parent().unwrap_or(Path::new("")), dev)?;
        let name = file.file_name().ok_or_else(|| invalid("no file name"))?;
        // A folder, a link or a FIFO at the place is an error, and none blocks the open.
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        rustix::fs::openat(&folder, name, flags, Mode::RUSR | Mode::WUSR)?;
    }
    Ok(())
}

/// Removes an entry of `work/`; of a folder, `run/` before the rest.
fn delete_attempt(work: &OwnedFd, name: &OsStr, dev: u64, until: Instant) -> io::Result<()> {
    failpoint::stop(Stop::Delete);
    if stat(work, name).is_ok_and(|s| kind(&s) == FileType::Directory) {
        let dir = safe_fs::open_to_delete(work, name, dev)?;
        // An error here is met again below, after `run/` had its turn.
        let _ = safe_fs::remove(&dir, OsStr::new(RUN), dev, until);
    }
    safe_fs::remove(work, name, dev, until)
}

/// Opens `work/` for a deletion, and the device that it is on. `None`: there is none.
fn open_leftovers(work: &Path, name: &OsStr) -> io::Result<Option<(OwnedFd, u64)>> {
    // `..` or a path would delete outside `work/`.
    if !plain_name(name) {
        return Err(invalid("the name of an attempt is one name"));
    }
    let Some(fd) = present(open_work(work))? else {
        return Ok(None);
    };
    // The agent may have taken the write permission away.
    rustix::fs::fchmod(&fd, Mode::RWXU)?;
    let dev = device(&rustix::fs::fstat(&fd)?);
    Ok(Some((fd, dev)))
}

/// Deletes one entry of `work/`, `run/` first, until `until` at the latest. After an error what is
/// left stays, and another call goes on.
pub fn delete_leftover(work: &Path, name: &OsStr, until: Instant) -> io::Result<()> {
    match open_leftovers(work, name)? {
        Some((fd, dev)) => delete_attempt(&fd, name, dev, until),
        None => Ok(()),
    }
}

/// `run/` of the attempt `name` of `work/`, which holds the prompts, until `until` at the latest.
pub fn delete_run_of(work: &Path, name: &str, until: Instant) -> io::Result<()> {
    let name = OsStr::new(name);
    let Some((fd, dev)) = open_leftovers(work, name)? else {
        return Ok(());
    };
    let Some(dir) = present(safe_fs::open_to_delete(&fd, name, dev))? else {
        return Ok(());
    };
    failpoint::stop(Stop::Delete);
    safe_fs::remove(&dir, OsStr::new(RUN), dev, until)
}

/// The folder `name` of `dir`, which may stand already.
fn folder_at(dir: &OwnedFd, name: &OsStr) -> io::Result<()> {
    match safe_fs::make_dir(dir, name) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        other => other,
    }
}

/// The folder `path` below `root`, its parts made where they do not stand yet.
fn made(root: &OwnedFd, path: &Path, dev: u64) -> io::Result<OwnedFd> {
    let mut folder = root.try_clone()?;
    for part in path.iter() {
        folder_at(&folder, part)?;
        folder = safe_fs::open_dir(&folder, part, dev)?;
    }
    Ok(folder)
}

/// What one copy says about its rules, and how long they may take.
struct Run<'a> {
    log: &'a dyn Fn(&str),
    /// Lines about the rules and about `.git` so far, written or not.
    lines: Cell<usize>,
    rule_time: Duration,
}

impl<'a> Run<'a> {
    fn new(log: &'a dyn Fn(&str), rule_time: Duration) -> Run<'a> {
        Run {
            log,
            lines: Cell::new(0),
            rule_time,
        }
    }

    fn note(&self, line: fmt::Arguments) {
        if self.lines.replace(self.lines.get() + 1) < RULE_LINES {
            (self.log)(&line.to_string());
        }
    }

    /// The number of the lines that were not written.
    fn rest(&self) {
        if let Some(more @ 1..) = self.lines.get().checked_sub(RULE_LINES) {
            (self.log)(&format!(
                "{more} more lines about the rules and .git are not shown"
            ));
        }
    }
}

/// The time that the rules of one copy have. Copying files does not count.
struct Clock {
    left: Duration,
}

impl Clock {
    /// Runs `rules`, which asks its argument before each pattern (G7): a stop, or the time is over.
    fn run<T>(
        &mut self,
        stopped: &dyn Fn() -> bool,
        rules: impl FnOnce(&dyn Fn() -> bool) -> io::Result<T>,
    ) -> io::Result<T> {
        let (began, left) = (Instant::now(), self.left);
        let found = rules(&|| stopped() || began.elapsed() >= left);
        asked(stopped)?;
        let rest = left.checked_sub(began.elapsed()).filter(|d| !d.is_zero());
        self.left = rest.ok_or_else(|| invalid("the ignore rules take too long"))?;
        found
    }
}

/// The entries that make a folder a bare repository, whatever it is called.
const SIGNS: [&str; 3] = ["HEAD", "objects", "refs"];

/// Whether all of `SIGNS` stand in the folder `at` below `dir`, whatever each is: git takes links
/// there.
fn looks_bare(dir: &OwnedFd, at: &Path) -> io::Result<bool> {
    for name in SIGNS {
        if present(stat(dir, at.join(name).as_os_str()))?.is_none() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// How many of the three signs of a repository the folder `at` below `dir` has, each as git writes
/// it: the test of a folder named `.git`.
fn signs(dir: &OwnedFd, at: &Path) -> io::Result<usize> {
    let is = |name: &str, wanted| -> io::Result<bool> {
        let found = present(stat(dir, at.join(name).as_os_str()))?;
        Ok(found.is_some_and(|found| kind(&found) == wanted))
    };
    let mut head = Vec::new();
    if is("HEAD", FileType::RegularFile)? {
        let path = at.join("HEAD");
        let file = File::from(rustix::fs::openat(dir, &path, READ, Mode::empty())?);
        file.take(256).read_to_end(&mut head)?;
    }
    let id = head.trim_ascii_end();
    let head = head.starts_with(b"ref: refs/")
        || (matches!(id.len(), 40 | 64) && id.iter().all(u8::is_ascii_hexdigit));
    Ok(usize::from(head)
        + usize::from(is("objects", FileType::Directory)?)
        + usize::from(is("refs", FileType::Directory)?))
}

fn neither() -> io::Error {
    invalid("neither a repository nor none")
}

/// What stands at `.git`.
enum DotGit {
    Absent,
    /// A worktree or a submodule: the top of a repository all the same.
    File,
    /// Inside the source as a file. At the source and above it git would go on upwards.
    Link,
    Repository(OwnedFd),
    /// A folder with none of the signs.
    Empty,
}

/// `.git` of the folder `at` below `dir`. `Err`: a folder with some of the signs only.
fn dot_git(dir: &OwnedFd, at: &Path) -> io::Result<DotGit> {
    let path = at.join(".git");
    let Some(found) = present(stat(dir, path.as_os_str()))? else {
        return Ok(DotGit::Absent);
    };
    Ok(match kind(&found) {
        FileType::RegularFile => DotGit::File,
        FileType::Symlink => DotGit::Link,
        FileType::Directory => match signs(dir, &path)? {
            3 => DotGit::Repository(rustix::fs::openat(dir, &path, DIRECTORY, Mode::empty())?),
            0 => DotGit::Empty,
            _ => return Err(neither()),
        },
        _ => DotGit::Absent,
    })
}

/// `config` of the repository `git`, empty without one. `None`: no file, or above the limit of one
/// file. That ends nothing: a long token makes it so, and we write our own.
fn own_config(git: &OwnedFd) -> io::Result<Option<Vec<u8>>> {
    let Some(found) = present(stat(git, OsStr::new("config")))? else {
        return Ok(Some(Vec::new()));
    };
    if kind(&found) != FileType::RegularFile {
        return Ok(None);
    }
    safe_fs::step(OsStr::new("config"));
    let file = File::from(rustix::fs::openat(git, "config", READ, Mode::empty())?);
    if kind(&rustix::fs::fstat(&file)?) != FileType::RegularFile {
        return Ok(None);
    }
    let mut text = Vec::new();
    file.take(ignored::FILE_BYTES as u64 + 1)
        .read_to_end(&mut text)?;
    Ok((text.len() <= ignored::FILE_BYTES).then_some(text))
}

/// Says which settings of the repository `git`, at `named`, are not followed.
fn not_followed(git: &OwnedFd, named: &Path, run: &Run) -> io::Result<()> {
    match own_config(git).map_err(|e| about(&named.join("config"), e))? {
        Some(text) => {
            for word in NOT_FOLLOWED {
                if ignored::mentions(&text, word) {
                    run.note(format_args!(
                        "{named:?}: not followed in the configuration: \"{word}\""
                    ));
                }
            }
        }
        None => run.note(format_args!(
            "{named:?}: the configuration is no file or above 256 KiB: what of it is not followed \
             cannot be said"
        )),
    }
    Ok(())
}

/// A file of rules of the source. It is a file when it is opened, and nothing else.
fn open_rules(dir: &OwnedFd, path: &Path) -> io::Result<Vec<u8>> {
    safe_fs::step(path.file_name().unwrap_or_default());
    let file = File::from(rustix::fs::openat(dir, path, READ, Mode::empty())?);
    if kind(&rustix::fs::fstat(&file)?) != FileType::RegularFile {
        return Err(invalid("not a file"));
    }
    ignored::read_file(file)
}

/// The `.gitignore` of the folder `at` below `dir`. `None`: there is none, or it is a link or a
/// folder, which git does not follow. `listed`: it was there a moment ago.
fn gitignore(dir: &OwnedFd, at: &Path, listed: bool) -> io::Result<Option<Vec<u8>>> {
    let path = at.join(".gitignore");
    // In the listing; a test takes it away here.
    safe_fs::step(OsStr::new("listed .gitignore"));
    let Some(found) = present(stat(dir, path.as_os_str()))? else {
        return match listed {
            true => Err(invalid("gone while it was read")),
            false => Ok(None),
        };
    };
    match kind(&found) {
        FileType::RegularFile => open_rules(dir, &path).map(Some),
        FileType::Symlink | FileType::Directory => Ok(None),
        _ => Err(invalid("a FIFO, a socket or a device")),
    }
}

/// `info/exclude` of the repository `git`; empty without one. A link ends the attempt.
fn exclude(git: &OwnedFd) -> io::Result<Vec<u8>> {
    for (path, wanted) in [
        ("info", FileType::Directory),
        ("info/exclude", FileType::RegularFile),
    ] {
        let Some(found) = present(stat(git, OsStr::new(path)))? else {
            return Ok(Vec::new());
        };
        if kind(&found) != wanted {
            return Err(invalid("not read: a link, or of another type"));
        }
    }
    open_rules(git, Path::new("info/exclude"))
}

/// The repository `git` at `at` starts: its `info/exclude`, named in an error.
fn repository(rules: &Arc<Rules>, git: &OwnedFd, at: &Path, run: &Run) -> io::Result<Arc<Rules>> {
    not_followed(git, &at.join(".git"), run)?;
    exclude(git)
        .and_then(|text| rules.repository(at, &text))
        .map_err(|e| about(&at.join(".git/info/exclude"), e))
}

fn note_elsewhere(run: &Run, at: &Path) {
    run.note(format_args!(
        "{at:?}: .git is not a folder: its info/exclude is not read"
    ));
}

/// The rules that hold for the source when the copy enters it, and where it lies below the top of
/// its repository. Above the source only the first repository counts, and only its own
/// `info/exclude` and the `.gitignore` of each folder on the way are read; its `config` for what is
/// not followed. `elsewhere`: whether a folder is on another device than the source.
fn above(
    from: &OwnedFd,
    elsewhere: &dyn Fn(&rustix::fs::Stat) -> bool,
    user: Arc<Rules>,
    run: &Run,
    stopped: &dyn Fn() -> bool,
) -> io::Result<(PathBuf, Arc<Rules>)> {
    let top = Path::new("");
    let moved = || invalid("the source was moved while its rules were read");
    let bare = || invalid("the source is a bare repository or lies in one");
    let a_link = || invalid(".git is a link");
    // Where the folder is now, not the name that it was asked by.
    let real = grants::path_of(from)?;
    // Its content would be copied as ordinary files, with every token.
    if real.iter().any(|name| name.eq_ignore_ascii_case(".git")) {
        return Err(invalid("the source is a .git folder or lies in one"));
    }
    // With the names it is bare also when it has a `.git`: its own files would come in raw.
    if looks_bare(from, top)? {
        return Err(bare());
    }
    match dot_git(from, top).map_err(|e| about(Path::new(".git"), e))? {
        DotGit::Repository(git) => {
            return Ok((PathBuf::new(), repository(&user, &git, top, run)?));
        }
        DotGit::File => {
            note_elsewhere(run, top);
            return Ok((PathBuf::new(), user.repository(top, b"")?));
        }
        DotGit::Link => return Err(about(Path::new(".git"), a_link())),
        DotGit::Absent | DotGit::Empty => {}
    }
    // Upwards by `..` from the descriptor, as `apart`. `way[n]`: the path to the folder that is n
    // levels above the source, and which folder it is.
    let mut way = vec![(PathBuf::from("."), inode_of(&rustix::fs::fstat(from)?))];
    // A folder on the way is on another device than the source.
    let mut crossed = false;
    let excluded = loop {
        asked(stopped)?;
        let (below, below_is) = &way[way.len() - 1];
        let up = below.join("..");
        let found = rustix::fs::statat(from, &up, AtFlags::empty())?;
        let up_is = inode_of(&found);
        if up_is == *below_is {
            break None;
        }
        crossed |= elsewhere(&found);
        let folder = real.ancestors().nth(way.len()).ok_or_else(moved)?;
        let named = folder.join(".git");
        way.push((up.clone(), up_is));
        if looks_bare(from, &up).map_err(|e| about(folder, e))? {
            return Err(about(folder, bare()));
        }
        let git = match dot_git(from, &up).map_err(|e| about(&named, e))? {
            DotGit::Repository(git) => Some(git),
            DotGit::File => None,
            DotGit::Link => return Err(about(&named, a_link())),
            DotGit::Absent | DotGit::Empty => continue,
        };
        // Git stops at the first change of device; to stop or to go on would both lose rules.
        if crossed {
            let why = invalid("the repository of the source lies beyond a file system boundary");
            return Err(about(folder, why));
        }
        break Some(match git {
            Some(git) => {
                not_followed(&git, &named, run)?;
                exclude(&git).map_err(|e| about(&named.join("info/exclude"), e))?
            }
            None => {
                note_elsewhere(run, folder);
                Vec::new()
            }
        });
    };
    // Without a repository nothing above counts.
    let Some(excluded) = excluded else {
        return Ok((PathBuf::new(), user.repository(top, b"")?));
    };
    // The names on the way.
    let names: Vec<&OsStr> = real.iter().collect();
    let first = names.len().checked_sub(way.len() - 1).ok_or_else(moved)?;
    let mut rules = user
        .repository(top, &excluded)
        .map_err(|e| about(Path::new(".git/info/exclude"), e))?;
    let mut at = PathBuf::new();
    // From the top down.
    for (pair, name) in way.windows(2).rev().zip(&names[first..]) {
        let (child_is, up) = (pair[0].1, &pair[1].0);
        let child = rustix::fs::statat(from, up.join(name), AtFlags::SYMLINK_NOFOLLOW)?;
        if inode_of(&child) != child_is {
            return Err(moved());
        }
        // Named from the top of the repository.
        let path = at.join(".gitignore");
        if let Some(text) = gitignore(from, up, false).map_err(|e| about(&path, e))? {
            rules = rules.below(&at, &text).map_err(|e| about(&path, e))?;
        }
        at.push(name);
        if rules.ignored(&at, true, stopped)? {
            return Err(invalid("the source lies in a folder that git ignores"));
        }
    }
    // The rules were read by `..`: the way still ends where it ended.
    let (up, top_is) = &way[way.len() - 1];
    if inode_of(&rustix::fs::statat(from, up, AtFlags::empty())?) != *top_is {
        return Err(moved());
    }
    Ok((at, rules))
}

/// The rules for the entries of the folder `source`, at `at`, before any of them is judged.
/// `nested`: it is not the source, whose repository is known already.
fn entered(
    source: &OwnedFd,
    at: &Path,
    nested: bool,
    found: &[OsString],
    mut rules: Arc<Rules>,
    run: &Run,
) -> io::Result<Arc<Rules>> {
    let here = Path::new("");
    let listed = |wanted: &str| found.iter().any(|name| name == wanted);
    if nested && listed(".git") {
        let named = at.join(".git");
        match dot_git(source, here).map_err(|e| about(&named, e))? {
            DotGit::Repository(git) => rules = repository(&rules, &git, at, run)?,
            DotGit::File | DotGit::Link => {
                note_elsewhere(run, at);
                rules = rules.repository(at, b"")?;
            }
            DotGit::Absent | DotGit::Empty => {}
        }
    }
    if listed(".gitignore") {
        let path = at.join(".gitignore");
        if let Some(text) = gitignore(source, here, true).map_err(|e| about(&path, e))? {
            rules = rules.below(at, &text).map_err(|e| about(&path, e))?;
        }
    }
    Ok(rules)
}

/// Where a copy starts among the rules of git.
struct Start {
    /// The source below the top of its repository; empty at the top and without one.
    prefix: PathBuf,
    rules: Arc<Rules>,
    clock: Clock,
}

/// What a folder of the source is to the copy.
enum Folder {
    /// The rules of the folders above hold for its entries.
    Tree(Arc<Rules>),
    /// Left out, but for the denied places below it and the folders on their way.
    Places,
    /// `.git` of a repository that is carried, or a bare one in the source: the closed list.
    Git,
    /// `refs` of such a folder, and below it and `objects`: everything.
    All,
    /// `objects` itself: everything but `info`.
    Objects,
    /// `modules` of such a folder, and below it what is no repository: only repositories count.
    Modules,
}

struct Copy<'a> {
    to: &'a OwnedFd,
    from_dev: u64,
    to_dev: u64,
    deny: &'a Deny,
    /// The folders on the way to a denied place.
    way: BTreeSet<&'a Path>,
    run: &'a Run<'a>,
    /// Paths, not descriptors, wait their turn: the depth costs none.
    folders: Vec<(PathBuf, Folder)>,
}

impl Copy<'_> {
    /// The names in `folder` that lead to a denied place, the places among them.
    fn places_in(&self, folder: &Path) -> Vec<OsString> {
        let places = self.deny.places.iter();
        let names: BTreeSet<&OsStr> = places
            .filter_map(|place| place.strip_prefix(folder).ok()?.iter().next())
            .collect();
        names.into_iter().map(OsStr::to_owned).collect()
    }

    /// A folder that is not copied: it stands only if a denied place lies in it.
    fn only_places(&mut self, target: &OwnedFd, name: &OsStr, place: PathBuf) -> io::Result<()> {
        if self.way.contains(place.as_path()) {
            folder_at(target, name)?;
            self.folders.push((place, Folder::Places));
        }
        Ok(())
    }

    /// A file of our own, unless the policy denies its path: the denied place goes first.
    fn write(&self, git: &OwnedFd, place: &Path, name: &str, content: &str) -> io::Result<()> {
        if self.deny.places.contains(&place.join(name)) {
            return Ok(());
        }
        let mode = Mode::RUSR | Mode::WUSR;
        let mut file = File::from(rustix::fs::openat(git, name, CREATE, mode)?);
        file.write_all(content.as_bytes())
    }

    /// The `.git` folder or bare repository `git`, as `name` into `target`: a folder with our own
    /// configuration, or one in which git refuses to work.
    fn carry(
        &mut self,
        git: &OwnedFd,
        target: &OwnedFd,
        name: &OsStr,
        place: PathBuf,
        bare: bool,
    ) -> io::Result<()> {
        folder_at(target, name)?;
        let to = safe_fs::open_dir(target, name, self.to_dev)?;
        let is_there = |name: &str| present(stat(git, OsStr::new(name)));
        let config = own_config(git).map_err(|e| about(&place.join("config"), e))?;
        let format = config.as_deref().and_then(ignored::format);
        // The refs of a `reftable` repository hold its logs, which can hold a token.
        let reftable = is_there("reftable")?.is_some();
        // A bare folder is one by its names alone; a link among them is not copied as it is.
        let whole = signs(git, Path::new("")).map_err(|e| about(&place, e))? == 3;
        match format.filter(|_| whole && !reftable) {
            Some(format) => {
                if format.dropped {
                    self.run.note(format_args!(
                        "{place:?}: an extension of git is not carried into the copy"
                    ));
                }
                if is_there("objects/info/alternates")?.is_some() {
                    self.run.note(format_args!(
                        "{place:?}: objects of another folder (alternates) are not in the copy"
                    ));
                }
                let config = if format.sha256 {
                    CONFIG_SHA256
                } else {
                    CONFIG_SHA1
                };
                let ours = if bare { CONFIG_BARE } else { "" };
                self.write(&to, &place, "config", &[config, ours].concat())?;
                self.folders.push((place, Folder::Git));
            }
            None => {
                self.run.note(format_args!(
                    "{place:?}: the repository cannot be carried: git does not work in its copy"
                ));
                self.write(&to, &place, "HEAD", HEAD_REFUSED)?;
                self.write(&to, &place, "config", CONFIG_REFUSED)?;
                for folder in ["objects", "refs"] {
                    folder_at(&to, OsStr::new(folder))?;
                }
                if self.way.contains(place.as_path()) {
                    self.folders.push((place, Folder::Places));
                }
            }
        }
        Ok(())
    }
}

/// Copies what is below `from` into the empty folder `to`: files by content, links as links.
/// FIFOs, sockets, devices and folders of another device are left out, and so is what git ignores.
/// The number of entries that git ignores.
fn copy_tree(
    from: &OwnedFd,
    to: &OwnedFd,
    start: Start,
    deny: &Deny,
    (mut entries, depth): (u64, usize),
    run: &Run,
    stopped: &dyn Fn() -> bool,
) -> io::Result<u64> {
    let Start {
        prefix,
        rules,
        mut clock,
    } = start;
    let mut copy = Copy {
        to,
        from_dev: device(&rustix::fs::fstat(from)?),
        to_dev: device(&rustix::fs::fstat(to)?),
        deny,
        way: deny
            .places
            .iter()
            .flat_map(|place| place.ancestors().skip(1))
            .collect(),
        run,
        folders: vec![(PathBuf::new(), Folder::Tree(rules))],
    };
    let mut left_out = 0u64;
    while let Some((folder, what)) = copy.folders.pop() {
        // Listed as a folder; a test makes it something else before it is entered.
        safe_fs::step(folder.file_name().unwrap_or_default());
        // The source is in use: what is gone when its turn comes is left out.
        let listed = safe_fs::descend(from, &folder, copy.from_dev).and_then(|source| {
            let max = usize::try_from(entries).unwrap_or(usize::MAX);
            let found = match what {
                // What is left out is not listed.
                Folder::Places => copy.places_in(&folder),
                // One name more than what is left tells that there are too many.
                _ => names(&source, max.saturating_add(1))?,
            };
            Ok((source, found))
        });
        let Some((source, found_names)) = present(listed)? else {
            continue;
        };
        // On the folder that is open: the name may be another by now than it was in the listing.
        refuse_second_name(&rustix::fs::fstat(&source)?, deny)?;
        let what = match what {
            Folder::Tree(rules) => {
                let nested = !folder.as_os_str().is_empty();
                // A bare repository under any name is carried as a `.git` folder is.
                let has = |sign: &&str| found_names.iter().any(|name| name == sign);
                if let (Some(parent), Some(name)) = (folder.parent(), folder.file_name())
                    && SIGNS.iter().all(has)
                {
                    not_followed(&source, &folder, run)?;
                    let parent = safe_fs::descend(copy.to, parent, copy.to_dev)?;
                    copy.carry(&source, &parent, name, folder.clone(), true)?;
                    continue;
                }
                let at = if nested {
                    prefix.join(&folder)
                } else {
                    prefix.clone()
                };
                let rules = clock.run(stopped, |_| {
                    entered(&source, &at, nested, &found_names, rules, run)
                })?;
                Folder::Tree(rules)
            }
            other => other,
        };
        // Below `modules` a folder is made when something is put into it.
        let target = match what {
            Folder::Modules => None,
            _ => Some(safe_fs::descend(copy.to, &folder, copy.to_dev)?),
        };
        let level = folder.components().count() + 1;
        for name in found_names {
            asked(stopped)?;
            entries = entries
                .checked_sub(1)
                .ok_or_else(|| invalid("the repository holds too many entries"))?;
            if level > depth {
                return Err(invalid("the repository is too deep"));
            }
            let Some(found) = present(stat(&source, &name))? else {
                continue;
            };
            let place = folder.join(&name);
            if deny.places.contains(&place) {
                let target = match &target {
                    Some(target) => target.try_clone()?,
                    None => made(copy.to, &folder, copy.to_dev)?,
                };
                match kind(&found) {
                    FileType::Directory => folder_at(&target, &name)?,
                    FileType::RegularFile => {
                        let mode = Mode::RUSR | Mode::WUSR;
                        drop(rustix::fs::openat(&target, &name, CREATE, mode)?);
                    }
                    _ => return Err(invalid("a denied place is no file and no folder")),
                }
                continue;
            }
            let is_folder = kind(&found) == FileType::Directory;
            if is_folder && device(&found) != copy.from_dev {
                continue;
            }
            let Some(target) = &target else {
                // `modules`: a repository is carried, a folder may lead to one, a file is not on
                // the list.
                if is_folder {
                    let git = safe_fs::open_dir(&source, &name, copy.from_dev)?;
                    if signs(&git, Path::new(""))? == 3 {
                        // No rule starts here: nothing else says what is not followed.
                        not_followed(&git, &place, run)?;
                        let parent = made(copy.to, &folder, copy.to_dev)?;
                        copy.carry(&git, &parent, &name, place, false)?;
                    } else {
                        copy.folders.push((place, Folder::Modules));
                    }
                }
                continue;
            };
            // What a folder of this name is to the copy.
            let next = match &what {
                // `.git` is never judged by a rule.
                Folder::Tree(rules) if name == ".git" => {
                    if is_folder {
                        let git = safe_fs::open_dir(&source, &name, copy.from_dev)?;
                        match signs(&git, Path::new(""))? {
                            3 => copy.carry(&git, target, &name, place, false)?,
                            // Without a repository it is an empty folder.
                            0 => {
                                folder_at(target, &name)?;
                                copy.only_places(target, &name, place)?;
                            }
                            _ => return Err(about(&place, neither())),
                        }
                        continue;
                    }
                    Folder::Tree(Arc::clone(rules))
                }
                Folder::Tree(rules) => {
                    let at = prefix.join(&place);
                    let ignored = clock.run(stopped, |late| rules.ignored(&at, is_folder, late))?;
                    if ignored {
                        left_out += 1;
                        if is_folder {
                            copy.only_places(target, &name, place)?;
                        }
                        continue;
                    }
                    Folder::Tree(Arc::clone(rules))
                }
                Folder::Places => {
                    if is_folder {
                        copy.only_places(target, &name, place)?;
                    }
                    continue;
                }
                Folder::Git => match name.as_bytes() {
                    b"objects" if is_folder => Folder::Objects,
                    b"refs" if is_folder => Folder::All,
                    b"modules" if is_folder => Folder::Modules,
                    b"HEAD" | b"index" | b"packed-refs" | b"shallow" if !is_folder => Folder::All,
                    other if !is_folder && other.starts_with(b"sharedindex.") => Folder::All,
                    // Not on the list.
                    _ => {
                        if is_folder {
                            copy.only_places(target, &name, place)?;
                        }
                        continue;
                    }
                },
                Folder::Objects if name == "info" => {
                    if is_folder {
                        copy.only_places(target, &name, place)?;
                    }
                    continue;
                }
                Folder::All | Folder::Objects | Folder::Modules => Folder::All,
            };
            match kind(&found) {
                FileType::Directory => {
                    folder_at(target, &name)?;
                    copy.folders.push((place, next));
                }
                FileType::Symlink => {
                    safe_fs::step(&name);
                    let link = rustix::fs::readlinkat(&source, &name, Vec::new());
                    if let Some(link) = present(link.map_err(io::Error::from))? {
                        rustix::fs::symlinkat(&link, target, &name)?;
                    }
                }
                // Asked first, so that a FIFO or a device is never opened.
                FileType::RegularFile => copy_file(&source, target, &name, deny, stopped)?,
                _ => {}
            }
        }
    }
    Ok(left_out)
}

fn copy_file(
    source: &OwnedFd,
    target: &OwnedFd,
    name: &OsStr,
    deny: &Deny,
    stopped: &dyn Fn() -> bool,
) -> io::Result<()> {
    safe_fs::step(name);
    let opened = rustix::fs::openat(source, name, READ, Mode::empty());
    let Some(from) = present(opened.map_err(io::Error::from))? else {
        return Ok(());
    };
    let mut from = File::from(from);
    let found = rustix::fs::fstat(&from)?;
    if kind(&found) != FileType::RegularFile {
        return Ok(());
    }
    refuse_second_name(&found, deny)?;
    let mode = Mode::RUSR | Mode::WUSR;
    let mut to = File::from(rustix::fs::openat(target, name, CREATE, mode)?);
    let mut block = vec![0; 64 * 1024];
    loop {
        asked(stopped)?;
        let n = from.read(&mut block)?;
        if n == 0 {
            break;
        }
        to.write_all(&block[..n])?;
    }
    // Only the owner's bits.
    Ok(rustix::fs::fchmod(
        &to,
        Mode::from_raw_mode(found.st_mode) & Mode::RWXU,
    )?)
}

/// Every entry of `repo`, at any depth and of any type, whose name is one of `names`, ASCII case
/// ignored, or that the file system finds under one of them, moves whole to `to`.
fn move_out(repo: &OwnedFd, to: &OwnedFd, wanted: &[&str], dev: u64) -> io::Result<()> {
    let mut moved = 0u32;
    let mut take = |folder: &OwnedFd, name: &OsStr| -> io::Result<()> {
        moved += 1;
        let mut new = OsString::from(format!("{moved}-"));
        new.push(name);
        Ok(rustix::fs::renameat(folder, name, to, &new)?)
    };
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        let here = safe_fs::descend(repo, &folder, dev)?;
        for name in names(&here, usize::MAX)? {
            if wanted.iter().any(|w| name.eq_ignore_ascii_case(w)) {
                take(&here, &name)?;
            }
        }
        // What the file system folds to a name, `AGENTſ.md` on macOS, it also finds under it.
        for &name in wanted {
            let name = OsStr::new(name);
            loop {
                match stat(&here, name) {
                    Ok(_) => take(&here, name)?,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                    Err(e) => return Err(e),
                }
            }
        }
        for name in names(&here, usize::MAX)? {
            if kind(&stat(&here, &name)?) == FileType::Directory {
                folders.push(folder.join(&name));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::os::unix::fs::symlink;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::thread;

    use super::*;
    use crate::failpoint::PASSED;
    use crate::identity::testing::TempDir;
    use crate::safe_fs::hook;
    use crate::safe_fs::testing::{Temp, chmod, far, mode, tree};

    const CONFIG_PATHS: [&str; 5] = [
        ".claude/",
        ".mcp.json",
        "CLAUDE.md",
        "CLAUDE.local.md",
        "AGENTS.md",
    ];

    fn config_paths() -> Vec<String> {
        CONFIG_PATHS.iter().map(|p| p.to_string()).collect()
    }

    fn attempt(temp: &Temp) -> Attempt {
        Attempt::create(&temp.path("data/work"), "e-1").unwrap()
    }

    fn inside(temp: &Temp, name: &str) -> PathBuf {
        temp.path("data/work/e-1").join(name)
    }

    fn go() -> bool {
        false
    }

    fn quiet(_: &str) {}

    /// No home folder: no ignore file of this machine takes part.
    fn no_env(_: &str) -> Option<OsString> {
        None
    }

    fn fifo(path: &Path) {
        let (folder, name) = (path.parent().unwrap(), path.file_name().unwrap());
        let folder = rustix::fs::open(folder, DIRECTORY, Mode::empty()).unwrap();
        let mode = Mode::RUSR | Mode::WUSR;
        #[cfg(target_os = "linux")]
        rustix::fs::mknodat(&folder, name, FileType::Fifo, mode, 0).unwrap();
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (folder, mode);
            let done = std::process::Command::new("mkfifo")
                .arg(path.parent().unwrap().join(name))
                .status()
                .unwrap();
            assert!(done.success());
        }
    }

    #[test]
    fn an_attempt_gets_its_folders_once() {
        let temp = Temp::new();
        attempt(&temp);
        let work = temp.path("data/work");
        assert_eq!(
            tree(&work),
            [
                "e-1/",
                "e-1/home/",
                "e-1/out/",
                "e-1/repo/",
                "e-1/run/",
                "e-1/tmp/"
            ]
        );
        for folder in ["", "e-1", "e-1/home", "e-1/out", "e-1/repo", "e-1/run"] {
            assert_eq!(mode(&work.join(folder)), 0o700, "{folder}");
        }
        let again = Attempt::create(&work, "e-1").err().unwrap();
        assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);
        for name in ["", ".", "..", "a/b", "../x", "/x", "a/"] {
            let refused = Attempt::create(&work, name).err().unwrap();
            assert_eq!(refused.kind(), io::ErrorKind::InvalidInput, "{name:?}");
        }
    }

    #[test]
    fn a_copy_holds_files_and_links_and_reads_nothing_outside() {
        let temp = Temp::new();
        temp.file("outside/secret", "outside");
        temp.file("source/a/b/file", "content");
        temp.file("source/.git/config", "[core]");
        for (name, rights) in [("tool", 0o755), ("shared", 0o640), ("fixed", 0o400)] {
            chmod(&temp.file(&format!("source/{name}"), name), rights);
        }
        symlink(temp.path("outside"), temp.path("source/folder-link")).unwrap();
        symlink(temp.path("outside/secret"), temp.path("source/a/file-link")).unwrap();
        symlink("nowhere", temp.path("source/broken")).unwrap();
        fifo(&temp.path("source/a/pipe"));
        let steps = Rc::new(RefCell::new(Vec::new()));
        let seen = steps.clone();
        let _hook = hook::set(move |name| seen.borrow_mut().push(name.to_owned()));
        attempt(&temp)
            .copy_repo(
                &temp.path("source"),
                None,
                &Deny::default(),
                &no_env,
                &quiet,
                &go,
            )
            .unwrap();
        let repo = inside(&temp, "repo");
        assert_eq!(
            tree(&repo),
            [
                // `.git` holds no repository, so nothing of it comes.
                ".git/",
                "a/",
                "a/b/",
                "a/b/file",
                "a/file-link@",
                "broken@",
                "fixed",
                "folder-link@",
                "shared",
                "tool"
            ]
        );
        let target = fs::read_link(repo.join("folder-link")).unwrap();
        assert_eq!(target, temp.path("outside"));
        assert_eq!(
            fs::read_link(repo.join("broken")).unwrap(),
            Path::new("nowhere")
        );
        assert_eq!(fs::read(repo.join("a/b/file")).unwrap(), b"content");
        assert_eq!(mode(&repo.join("tool")), 0o700);
        assert_eq!(mode(&repo.join("shared")), 0o600);
        assert_eq!(mode(&repo.join("fixed")), 0o400);
        // The step before an open was reached for the files, never for the FIFO.
        let opened = |name: &str| steps.borrow().iter().any(|n| n == name);
        assert!(opened("file") && !opened("pipe"));
    }

    #[test]
    fn a_source_apart_from_the_data_directory_only() {
        let temp = Temp::new();
        temp.file("data/inner/f", "");
        temp.file("source/f", "");
        symlink(temp.path("data"), temp.path("link")).unwrap();
        let attempt = attempt(&temp);
        let copy =
            |source: &Path| attempt.copy_repo(source, None, &Deny::default(), &no_env, &quiet, &go);
        for source in [
            temp.path("data"),
            temp.path("data/inner"),
            temp.path("data/work/e-1"),
            temp.path("link/inner"),
            temp.path(""),
            PathBuf::from("/"),
            PathBuf::from("source"),
        ] {
            let refused = copy(&source).unwrap_err();
            assert_eq!(refused.kind(), io::ErrorKind::InvalidInput, "{source:?}");
        }
        // macOS finds the folder under its name in any case.
        if temp.path("DATA").exists() {
            let refused = copy(&temp.path("DATA/inner")).unwrap_err();
            assert_eq!(refused.kind(), io::ErrorKind::InvalidInput);
        }
        assert!(copy(&temp.path("source/f")).is_err());
        assert!(tree(&inside(&temp, "repo")).is_empty());
        copy(&temp.path("source")).unwrap();
    }

    #[test]
    fn a_stop_ends_the_copy() {
        let temp = Temp::new();
        temp.file("source/f", vec![1; 200 * 1024]);
        let attempt = attempt(&temp);
        // A stop that comes when the first block is written.
        let written = inside(&temp, "repo/f");
        let stopped = move || fs::metadata(&written).is_ok_and(|m| m.len() > 0);
        let error = attempt
            .copy_repo(
                &temp.path("source"),
                None,
                &Deny::default(),
                &no_env,
                &quiet,
                &stopped,
            )
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(fs::metadata(inside(&temp, "repo/f")).unwrap().len() < 200 * 1024);
    }

    /// Links, so that nothing asks for the stop but the loop over the entries.
    #[test]
    fn a_stop_is_asked_between_two_entries() {
        let temp = Temp::new();
        repo_at(&temp, "source");
        temp.dir("source/.git/objects/ab");
        for name in ["1", "2", "3"] {
            symlink("x", temp.path(&format!("source/.git/objects/ab/{name}"))).unwrap();
        }
        let attempt = attempt(&temp);
        let objects = inside(&temp, "repo/.git/objects/ab");
        let made = || fs::read_dir(&objects).map_or(0, Iterator::count);
        let stopped = || made() > 0;
        let source = temp.path("source");
        let got = attempt.copy_repo(&source, None, &Deny::default(), &no_env, &quiet, &stopped);
        assert_eq!(got.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(made(), 1);
    }

    /// Runs `change` once, when the copy is about to open `name`.
    fn at(name: &'static str, change: impl Fn() + 'static) -> hook::Guard {
        let mut done = false;
        hook::set(move |found| {
            if found == name && !done {
                done = true;
                change();
            }
        })
    }

    #[test]
    fn what_is_swapped_during_a_copy_is_not_followed() {
        let temp = Temp::new();
        temp.file("outside/secret", "outside");
        let (file, outside) = (temp.file("source/f", ""), temp.path("outside/secret"));
        let attempt = attempt(&temp);

        let pipe = file.clone();
        let hook = at("f", move || {
            fs::remove_file(&pipe).unwrap();
            fifo(&pipe);
        });
        // It returns, so the FIFO was not waited on.
        attempt
            .copy_repo(
                &temp.path("source"),
                None,
                &Deny::default(),
                &no_env,
                &quiet,
                &go,
            )
            .unwrap();
        assert!(tree(&inside(&temp, "repo")).is_empty());
        drop(hook);

        fs::remove_file(&file).unwrap();
        fs::write(&file, "").unwrap();
        let _hook = at("f", move || {
            fs::remove_file(&file).unwrap();
            symlink(&outside, &file).unwrap();
        });
        assert!(
            attempt
                .copy_repo(
                    &temp.path("source"),
                    None,
                    &Deny::default(),
                    &no_env,
                    &quiet,
                    &go
                )
                .is_err()
        );
        assert!(tree(&inside(&temp, "repo")).is_empty());
    }

    #[test]
    fn a_folder_swapped_for_a_link_during_a_copy_is_not_entered() {
        let temp = Temp::new();
        temp.file("outside/secret", "outside");
        temp.dir("source/a");
        let attempt = attempt(&temp);
        let (folder, outside) = (temp.path("source/a"), temp.path("outside"));
        let _hook = at("a", move || {
            fs::remove_dir(&folder).unwrap();
            symlink(&outside, &folder).unwrap();
        });
        assert!(
            attempt
                .copy_repo(
                    &temp.path("source"),
                    None,
                    &Deny::default(),
                    &no_env,
                    &quiet,
                    &go
                )
                .is_err()
        );
        assert_eq!(tree(&inside(&temp, "repo")), ["a/"]);
    }

    #[test]
    fn what_is_gone_from_the_source_when_its_turn_comes_is_left_out() {
        let temp = Temp::new();
        let source = temp.dir("source");
        for name in ["a", "b", "c"] {
            temp.file(&format!("source/{name}"), name);
        }
        let attempt = attempt(&temp);
        // The file that is opened first is gone, and so are the two that are not yet looked at.
        let gone = source.clone();
        let hook = hook::set(move |name| {
            // Not before the names are listed: a step also comes before the root is entered.
            if ["a", "b", "c"].iter().any(|n| name == *n) {
                for name in ["a", "b", "c"] {
                    let _ = fs::remove_file(gone.join(name));
                }
            }
        });
        attempt
            .copy_repo(&source, None, &Deny::default(), &no_env, &quiet, &go)
            .unwrap();
        assert!(tree(&inside(&temp, "repo")).is_empty());
        drop(hook);

        // A link that is gone before it is read, and a folder before it is entered.
        symlink("nowhere", source.join("link")).unwrap();
        temp.dir("source/folder");
        let _hook = hook::set(move |name| {
            if name == "link" {
                fs::remove_file(source.join(name)).unwrap();
            }
            if name == "folder" {
                fs::remove_dir(source.join(name)).unwrap();
            }
        });
        attempt
            .copy_repo(
                &temp.path("source"),
                None,
                &Deny::default(),
                &no_env,
                &quiet,
                &go,
            )
            .unwrap();
        assert_eq!(tree(&inside(&temp, "repo")), ["folder/"]);
    }

    /// A source without a repository and without any ignore file of the user.
    fn start(clock: Clock) -> Start {
        let user = Rules::of_user(&no_env).unwrap();
        Start {
            prefix: PathBuf::new(),
            rules: user.repository(Path::new(""), b"").unwrap(),
            clock,
        }
    }

    #[test]
    fn a_copy_has_a_limit_of_entries_and_of_depth() {
        let temp = Temp::new();
        temp.file("source/a/b/c", "");
        temp.file("source/d", "");
        let open = |name: &str| {
            let path = temp.dir(name);
            rustix::fs::open(path, DIRECTORY, Mode::empty()).unwrap()
        };
        let from = open("source");
        let copy = |to: &str, limits| {
            let start = start(Clock { left: RULE_TIME });
            let run = Run::new(&quiet, RULE_TIME);
            copy_tree(&from, &open(to), start, &Deny::default(), limits, &run, &go)
        };
        copy("all", (4, 3)).unwrap();
        let many = copy("many", (3, 3)).unwrap_err();
        assert_eq!(many.to_string(), "the repository holds too many entries");
        let deep = copy("deep", (4, 2)).unwrap_err();
        assert_eq!(deep.to_string(), "the repository is too deep");
        assert!(!temp.path("deep/a/b/c").exists());
    }

    #[test]
    fn agent_configuration_leaves_the_repository_at_any_depth_and_of_any_type() {
        let temp = Temp::new();
        temp.file("outside/secret", "outside");
        for name in [
            "CLAUDE.md",
            ".claude/settings.json",
            "sub/CLAUDE.md",
            "sub/deep/agents.MD",
            "sub/Claude.Local.Md",
            // A folder of such a name moves whole.
            "other/AGENTS.md/CLAUDE.md",
            "keep.md",
            "sub/CLAUDE.md.bak",
        ] {
            temp.file(&format!("source/{name}"), name);
        }
        symlink(temp.path("outside"), temp.path("source/sub/.Claude")).unwrap();
        symlink(temp.path("outside/secret"), temp.path("source/.mcp.json")).unwrap();
        let attempt = attempt(&temp);
        attempt
            .copy_repo(
                &temp.path("source"),
                None,
                &Deny::default(),
                &no_env,
                &quiet,
                &go,
            )
            .unwrap();
        attempt.move_config(&config_paths()).unwrap();
        assert_eq!(
            tree(&inside(&temp, "repo")),
            [
                "keep.md",
                "other/",
                "sub/",
                "sub/CLAUDE.md.bak",
                "sub/deep/"
            ]
        );
        let mut moved: Vec<String> = fs::read_dir(inside(&temp, "repo-agent-config"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .map(|n| n.split_once('-').unwrap().1.to_owned())
            .collect();
        moved.sort();
        assert_eq!(
            moved,
            [
                ".Claude",
                ".claude",
                ".mcp.json",
                "AGENTS.md",
                "CLAUDE.md",
                "CLAUDE.md",
                "Claude.Local.Md",
                "agents.MD"
            ]
        );
        assert!(temp.path("outside/secret").exists());
        // `repo-agent-config/` is new, or nothing moves.
        assert!(attempt.move_config(&config_paths()).is_err());
    }

    /// APFS folds more than ASCII: the CLI opens this file as `AGENTS.md`.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_name_that_the_file_system_folds_to_a_configuration_name_leaves_too() {
        let temp = Temp::new();
        temp.file("source/sub/AGENT\u{17f}.md", "");
        temp.file("source/.claude.json", "");
        let attempt = attempt(&temp);
        attempt
            .copy_repo(
                &temp.path("source"),
                None,
                &Deny::default(),
                &no_env,
                &quiet,
                &go,
            )
            .unwrap();
        attempt.move_config(&config_paths()).unwrap();
        assert!(!inside(&temp, "repo/sub/AGENTS.md").exists());
        assert_eq!(tree(&inside(&temp, "repo")), [".claude.json", "sub/"]);
    }

    #[test]
    fn a_configuration_path_of_more_than_one_name_is_refused() {
        let temp = Temp::new();
        let attempt = attempt(&temp);
        for path in [".claude/settings.json", "..", "", "/"] {
            let refused = attempt.move_config(&[path.to_owned()]).unwrap_err();
            assert_eq!(refused.kind(), io::ErrorKind::InvalidInput, "{path:?}");
        }
    }

    #[test]
    fn a_stop_deletes_everything_but_the_repository_and_the_end_deletes_run_first() {
        let temp = Temp::new();
        let attempt = attempt(&temp);
        for file in [
            "run/socket",
            "home/.claude/marker",
            "tmp/marker",
            "out/f",
            "repo/a",
        ] {
            temp.file(&format!("data/work/e-1/{file}"), "");
        }
        // The agent takes the rights of the folders above away.
        chmod(&inside(&temp, ""), 0o500);
        attempt.delete_run(far()).unwrap();
        for gone in ["run", "home", "tmp", "out"] {
            assert!(!inside(&temp, gone).exists(), "{gone}");
        }
        assert!(inside(&temp, "repo/a").exists());

        chmod(&inside(&temp, ""), 0o700);
        for folder in ["run", "home", "out", "tmp"] {
            fs::create_dir(inside(&temp, folder)).unwrap();
        }
        chmod(&inside(&temp, ""), 0);
        chmod(&temp.path("data/work"), 0o500);
        let order = Rc::new(RefCell::new(Vec::new()));
        let seen = order.clone();
        let _hook = hook::set(move |name| seen.borrow_mut().push(name.to_owned()));
        attempt.delete().unwrap();
        assert!(tree(&temp.path("data/work")).is_empty());
        let at = |name: &str| order.borrow().iter().position(|n| n == name).unwrap();
        for other in ["home", "out", "repo", "tmp"] {
            assert!(at("run") < at(other), "{:?}", order.borrow());
        }
    }

    #[test]
    fn a_leftover_goes_by_its_name_and_no_other_entry() {
        let temp = Temp::new();
        temp.file("outside/secret", "outside");
        temp.file("work/kept/f", "");
        temp.file("work/old/run/f", "");
        temp.file("work/old/repo/f", "");
        temp.file("work/file", "");
        let work = temp.path("work");
        symlink(temp.path("outside"), temp.path("work/link")).unwrap();
        chmod(&temp.path("work/old"), 0);
        chmod(&work, 0o500);
        for name in ["old", "file", "link", "never-there"] {
            delete_leftover(&work, OsStr::new(name), far()).unwrap();
        }
        assert_eq!(tree(&work), ["kept/", "kept/f"]);
        assert!(temp.path("outside/secret").exists());
        delete_leftover(&temp.path("none"), OsStr::new("old"), far()).unwrap();
        for name in ["", ".", "..", "kept/f", "../outside", "/"] {
            let refused = delete_leftover(&work, OsStr::new(name), far()).unwrap_err();
            assert_eq!(refused.kind(), io::ErrorKind::InvalidInput, "{name:?}");
            let refused = delete_run_of(&work, name, far()).unwrap_err();
            assert_eq!(refused.kind(), io::ErrorKind::InvalidInput, "{name:?}");
        }
        assert_eq!(tree(&work), ["kept/", "kept/f"]);
    }

    #[test]
    fn a_leftover_ends_at_the_time_that_the_caller_gives() {
        let temp = Temp::new();
        temp.file("work/old/run/f", "");
        let work = temp.path("work");
        let past = Instant::now() - Duration::from_secs(1);
        for error in [
            delete_leftover(&work, OsStr::new("old"), past),
            delete_run_of(&work, "old", past),
        ] {
            assert_eq!(error.unwrap_err().kind(), io::ErrorKind::TimedOut);
        }
        assert!(temp.path("work/old/run/f").exists());
        delete_leftover(&work, OsStr::new("old"), far()).unwrap();
        assert!(tree(&work).is_empty());
    }

    #[test]
    fn the_run_folder_of_a_recovered_attempt_goes_alone() {
        let temp = Temp::new();
        temp.file("work/old/run/prompt", "");
        temp.file("work/old/out/f", "");
        let work = temp.path("work");
        chmod(&temp.path("work/old"), 0o500);
        delete_run_of(&work, "old", far()).unwrap();
        assert_eq!(tree(&work), ["old/", "old/out/", "old/out/f"]);
        delete_run_of(&work, "never-there", far()).unwrap();
        delete_run_of(&temp.path("none"), "old", far()).unwrap();
    }
    /// WB-010 part C, 3.3: the content of a denied path is not in the copy.
    #[test]
    fn a_denied_place_is_an_empty_file_or_folder_in_the_copy() {
        let temp = Temp::new();
        temp.file("source/a/secret", "content");
        temp.file("source/dir/inner", "content");
        temp.file("source/plain", "content");
        let attempt = attempt(&temp);
        let deny = Deny {
            places: ["a/secret", "dir", "missing"].map(PathBuf::from).into(),
            files: HashSet::new(),
        };
        attempt
            .copy_repo(&temp.path("source"), None, &deny, &no_env, &quiet, &|| {
                false
            })
            .unwrap();
        let repo = temp.path("data/work/e-1/repo");
        assert_eq!(fs::read(repo.join("a/secret")).unwrap(), b"");
        assert!(repo.join("dir").is_dir());
        assert_eq!(fs::read_dir(repo.join("dir")).unwrap().count(), 0);
        assert_eq!(fs::read(repo.join("plain")).unwrap(), b"content");
        assert!(!repo.join("missing").exists());
    }

    /// A link at a place gives no type to mask.
    #[test]
    fn a_denied_place_that_is_a_link_ends_the_copy() {
        let temp = Temp::new();
        temp.file("source/a", "");
        std::os::unix::fs::symlink("a", temp.path("source/link")).unwrap();
        let attempt = attempt(&temp);
        let deny = Deny {
            places: [PathBuf::from("link")].into(),
            files: HashSet::new(),
        };
        let refused =
            attempt.copy_repo(&temp.path("source"), None, &deny, &no_env, &quiet, &|| {
                false
            });
        assert!(refused.is_err());
    }

    #[test]
    fn another_name_of_a_denied_file_ends_the_copy() {
        for (denied, is_folder) in [("secret", false), ("dir", true)] {
            let temp = Temp::new();
            temp.file("source/secret", "content");
            temp.file("source/dir/inner", "content");
            let source = temp.path("source");
            // A hard link for the file; the folder stands for one that is mounted twice.
            if !is_folder {
                fs::hard_link(source.join("secret"), source.join("second")).unwrap();
            }
            let meta = fs::metadata(source.join(denied)).unwrap();
            let deny = |places: &[&str]| Deny {
                places: places.iter().map(PathBuf::from).collect(),
                files: [(meta.dev(), meta.ino())].into(),
            };
            let attempt = attempt(&temp);
            // At its place it is not read, so it is no hit. The other name is one.
            let places: &[&str] = if is_folder { &[] } else { &[denied] };
            let refused =
                attempt.copy_repo(&source, None, &deny(places), &no_env, &quiet, &|| false);
            let refused = refused.unwrap_err();
            assert!(is_second_name(&refused), "{denied}: {refused}");
            let repo = temp.path("data/work/e-1/repo");
            let second = if is_folder { "dir/inner" } else { "second" };
            assert!(!repo.join(second).exists(), "{denied}");
        }
    }

    /// A folder that cannot be deleted does not keep the others: all four are tried, and the first
    /// error comes after the last try.
    #[test]
    fn a_stop_that_cannot_delete_run_deletes_the_other_three_and_reports_it() {
        let temp = Temp::new();
        let attempt = attempt(&temp);
        for file in ["run/socket", "home/f", "tmp/f", "out/f", "repo/a"] {
            temp.file(&format!("data/work/e-1/{file}"), "");
        }
        // `run/` is replaced while it is opened: the deletion refuses to enter the other one.
        let (run, away) = (inside(&temp, "run"), inside(&temp, "run-away"));
        let mut done = false;
        let _hook = hook::set(move |name| {
            if name == "run" && !done {
                done = true;
                fs::rename(&run, &away).unwrap();
                fs::create_dir(&run).unwrap();
            }
        });
        let error = attempt.delete_run(far()).unwrap_err();
        assert_eq!(error.to_string(), "a folder was swapped");
        for gone in ["home", "tmp", "out"] {
            assert!(!inside(&temp, gone).exists(), "{gone}");
        }
        assert!(inside(&temp, "run").exists() && inside(&temp, "repo/a").exists());
    }

    /// The deletion follows no link: a folder that the agent replaced by one goes, its target stays.
    #[test]
    fn a_stop_deletes_a_link_in_place_of_a_folder_and_not_its_target() {
        let temp = Temp::new();
        let attempt = attempt(&temp);
        temp.file("outside/keep", "kept");
        for folder in ["home", "tmp", "out"] {
            fs::remove_dir(inside(&temp, folder)).unwrap();
            symlink(temp.path("outside"), inside(&temp, folder)).unwrap();
        }
        attempt.delete_run(far()).unwrap();
        for gone in ["run", "home", "tmp", "out"] {
            assert!(fs::symlink_metadata(inside(&temp, gone)).is_err(), "{gone}");
        }
        assert!(temp.path("outside/keep").exists());
    }

    /// With no time left what is there stays, and every folder is tried all the same.
    #[test]
    fn a_stop_with_no_time_left_deletes_nothing_that_has_files_and_reports_it() {
        let temp = Temp::new();
        let attempt = attempt(&temp);
        temp.file("data/work/e-1/out/f", "");
        let past = Instant::now() - Duration::from_secs(1);
        let error = attempt.delete_run(past).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(inside(&temp, "out/f").exists());
        // The empty ones had their turn.
        assert!(!inside(&temp, "run").exists() && !inside(&temp, "home").exists());
        attempt.delete_run(far()).unwrap();
        assert!(!inside(&temp, "out").exists());
    }

    /// Section 7: each deletion passes the stop of the test build first.
    #[test]
    fn every_deletion_in_a_workspace_passes_the_stop() {
        let temp = Temp::new();
        let work = temp.path("data/work");
        let until = || Instant::now() + DELETE_LIMIT;
        let passed = || PASSED.take();
        let attempt = attempt(&temp);
        passed();
        attempt.delete_run(until()).unwrap();
        assert_eq!(passed(), [Stop::Delete]);
        attempt.delete().unwrap();
        assert_eq!(passed(), [Stop::Delete]);
        let _left = Attempt::create(&work, "e-2").unwrap();
        passed();
        delete_run_of(&work, "e-2", until()).unwrap();
        assert_eq!(passed(), [Stop::Delete]);
        delete_leftover(&work, OsStr::new("e-2"), until()).unwrap();
        assert_eq!(passed(), [Stop::Delete]);
    }

    /// The consent holds a folder open: that one is copied, whatever stands at its path by now.
    #[test]
    fn a_held_folder_is_copied_and_its_path_is_not_resolved_again() {
        let temp = Temp::new();
        temp.file("source/a", "consented");
        temp.file("other/a", "swapped in");
        let source = temp.path("source");
        let held = rustix::fs::open(&source, DIRECTORY, Mode::empty()).unwrap();
        fs::rename(&source, temp.path("moved")).unwrap();
        fs::rename(temp.path("other"), &source).unwrap();
        attempt(&temp)
            .copy_repo(
                &source,
                Some(held),
                &Deny::default(),
                &no_env,
                &quiet,
                &|| false,
            )
            .unwrap();
        let copied = fs::read(temp.path("data/work/e-1/repo/a")).unwrap();
        assert_eq!(copied, b"consented");
    }

    /// The path of a held folder is not resolved again: nothing has to be there any more.
    #[test]
    fn a_held_folder_needs_nothing_at_its_path() {
        let temp = Temp::new();
        temp.file("source/a", "consented");
        let source = temp.path("source");
        let held = rustix::fs::open(&source, DIRECTORY, Mode::empty()).unwrap();
        fs::rename(&source, temp.path("moved")).unwrap();
        attempt(&temp)
            .copy_repo(
                &source,
                Some(held),
                &Deny::default(),
                &no_env,
                &quiet,
                &|| false,
            )
            .unwrap();
        let copied = fs::read(temp.path("data/work/e-1/repo/a")).unwrap();
        assert_eq!(copied, b"consented");
    }

    /// The rule about the data directory is about the held folder, not about what its path shows.
    #[test]
    fn the_held_folder_is_judged_and_not_what_stands_at_its_path() {
        for (folder, why) in [
            ("data/inner", "the source lies inside the data directory"),
            (".", "the source holds the data directory"),
        ] {
            let temp = Temp::new();
            temp.file("data/inner/f", "");
            temp.file("source/f", "");
            let held = rustix::fs::open(temp.path(folder), DIRECTORY, Mode::empty()).unwrap();
            let innocent = temp.path("source");
            let refused = attempt(&temp).copy_repo(
                &innocent,
                Some(held),
                &Deny::default(),
                &no_env,
                &quiet,
                &|| false,
            );
            assert_eq!(refused.unwrap_err().to_string(), why, "{folder}");
        }
    }

    /// WB-010 part D, 1.3: the names come from an image.
    #[test]
    fn the_files_of_the_home_folder_are_made_without_following_anything() {
        let tmp = TempDir::new();
        let (home, outside) = (tmp.path().join("home"), tmp.path().join("outside"));
        fs::create_dir(&home).unwrap();
        fs::create_dir(&outside).unwrap();
        let root = rustix::fs::open(&home, DIRECTORY, Mode::empty()).unwrap();
        let dev = device(&rustix::fs::fstat(&root).unwrap());
        let made = |names: &[&str]| {
            let files: Vec<PathBuf> = names.iter().map(PathBuf::from).collect();
            make_files(&root, dev, &files)
        };
        made(&[
            ".claude/settings.json",
            ".claude/other.json",
            "a/b/c",
            "top",
        ])
        .unwrap();
        for file in [
            ".claude/settings.json",
            ".claude/other.json",
            "a/b/c",
            "top",
        ] {
            assert_eq!(fs::read(home.join(file)).unwrap(), b"", "{file}");
        }
        // One bad name, and nothing is made, also not what stands before it.
        for bad in ["", "/etc/x", "a//b", "./a", "a/./b", "../x", "a/../b", "a/"] {
            assert!(made(&["first", bad]).is_err(), "{bad:?}");
            assert!(!home.join("first").exists(), "{bad:?}");
        }
        symlink(&outside, home.join("link")).unwrap();
        assert!(
            made(&["link/x"]).is_err(),
            "a link in the place of a folder"
        );
        symlink(outside.join("y"), home.join("file")).unwrap();
        assert!(made(&["file"]).is_err(), "a link in the place of the file");
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        assert!(made(&["a/b"]).is_err(), "a folder in the place of the file");
    }

    /// A home folder of a test, with its ignore file.
    fn home(temp: &Temp, ignore: &str) -> impl Fn(&str) -> Option<OsString> {
        temp.file("home/.config/git/ignore", ignore);
        let home = temp.path("home").into_os_string();
        move |name: &str| (name == "HOME").then(|| home.clone())
    }

    /// The three signs of a repository at `name`/`.git`.
    fn repo_at(temp: &Temp, name: &str) {
        temp.file(&format!("{name}/.git/HEAD"), "ref: refs/heads/main\n");
        temp.dir(&format!("{name}/.git/objects"));
        temp.dir(&format!("{name}/.git/refs"));
    }

    /// The copy of `source` into a new attempt: its tree and the number left out.
    fn copied(temp: &Temp, source: &str, deny: &[&str]) -> io::Result<(Vec<String>, u64)> {
        copied_saying(temp, source, deny).0
    }

    /// What a copy gave, and the lines that it wrote.
    type Said = (io::Result<(Vec<String>, u64)>, Vec<String>);

    fn copied_saying(temp: &Temp, source: &str, deny: &[&str]) -> Said {
        static ATTEMPTS: AtomicU32 = AtomicU32::new(0);
        let name = format!("c-{}", ATTEMPTS.fetch_add(1, Ordering::Relaxed));
        let attempt = Attempt::create(&temp.path("data/work"), &name).unwrap();
        let deny = Deny {
            places: deny.iter().map(PathBuf::from).collect(),
            files: HashSet::new(),
        };
        let env = home(temp, "from-the-user\n");
        let lines = RefCell::new(Vec::new());
        let log = |line: &str| lines.borrow_mut().push(line.to_owned());
        let done = attempt.copy_repo(&temp.path(source), None, &deny, &env, &log, &go);
        let repo = temp.path(&format!("data/work/{name}/repo"));
        let done = done.map(|left_out| (tree(&repo), left_out));
        (done, lines.into_inner())
    }

    /// The `repo/` of the only attempt of a test.
    fn only_copy(temp: &Temp) -> PathBuf {
        let mut attempts = fs::read_dir(temp.path("data/work")).unwrap();
        let one = attempts.next().unwrap().unwrap().path();
        assert!(attempts.next().is_none());
        one.join("repo")
    }

    fn why(temp: &Temp, source: &str) -> String {
        copied(temp, source, &[]).unwrap_err().to_string()
    }

    /// Of `found`, what is no part of a `.git` folder.
    fn working(found: &[String]) -> Vec<&str> {
        let own = |name: &&String| !name.contains(".git/");
        found.iter().filter(own).map(String::as_str).collect()
    }

    #[test]
    fn what_git_ignores_is_not_in_the_copy_and_is_counted() {
        let temp = Temp::new();
        repo_at(&temp, "source");
        temp.file(
            "source/.gitignore",
            ".env\nbuild/\n*.log\n!keep.log\nlink/\n",
        );
        temp.file("source/.git/info/exclude", "excluded\n");
        temp.file("source/sub/.gitignore", "!deep.log\n/own\n");
        for name in [
            ".env",
            "build/a",
            "build/deep/b",
            "x.log",
            "keep.log",
            "excluded",
            "from-the-user",
            "sub/.env",
            "sub/deep.log",
            "sub/own",
            "sub/more/own",
        ] {
            temp.file(&format!("source/{name}"), name);
        }
        // `name/` does not match a link.
        symlink("sub", temp.path("source/link")).unwrap();
        let (found, left_out) = copied(&temp, "source", &[]).unwrap();
        assert_eq!(
            working(&found),
            [
                ".gitignore",
                "keep.log",
                "link@",
                "sub/",
                "sub/.gitignore",
                "sub/deep.log",
                "sub/more/",
                "sub/more/own",
            ]
        );
        // The folder `build` counts as one.
        assert_eq!(left_out, 7);
    }

    /// Rule 2: the outer rules hold in a nested repository also where an inner one negates them.
    #[test]
    fn a_nested_repository_judges_by_its_own_rules_too() {
        let temp = Temp::new();
        repo_at(&temp, "source");
        temp.file("source/.gitignore", "*.env\n");
        repo_at(&temp, "source/in");
        temp.file("source/in/.gitignore", "!*.env\n");
        temp.file("source/in/.git/info/exclude", "excluded\n");
        temp.file("source/module/.git", "gitdir: ../.git/modules/module\n");
        temp.file("source/module/.gitignore", "own\n");
        for name in ["in/a.env", "in/excluded", "excluded", "module/own", "own"] {
            temp.file(&format!("source/{name}"), name);
        }
        let (found, left_out) = copied(&temp, "source", &[]).unwrap();
        assert_eq!(
            working(&found),
            [
                ".gitignore",
                "excluded",
                "in/",
                "in/.gitignore",
                "module/",
                "module/.git",
                "module/.gitignore",
                "own",
            ]
        );
        assert_eq!(left_out, 3);
    }

    /// Rule 4: a denied place stands, whatever leaves it out, and nothing comes with it.
    #[test]
    fn a_denied_place_stands_in_what_is_left_out() {
        let temp = Temp::new();
        repo_at(&temp, "source");
        temp.file("source/.gitignore", ".env\nsecrets/\n");
        for name in [
            ".env",
            "secrets/deep/key",
            "secrets/deep/other",
            "secrets/beside",
            ".git/logs/HEAD",
            ".git/logs/other",
            ".git/config",
            ".git/objects/info/alternates",
            "bare/.git/hooks/h",
        ] {
            temp.file(&format!("source/{name}"), "token");
        }
        let places = [
            ".env",
            "secrets/deep/key",
            ".git/logs/HEAD",
            ".git/config",
            ".git/objects/info/alternates",
            "bare/.git/hooks/h",
        ];
        let (found, left_out) = copied(&temp, "source", &places).unwrap();
        assert_eq!(
            found,
            [
                ".env",
                ".git/",
                ".git/HEAD",
                ".git/config",
                ".git/logs/",
                ".git/logs/HEAD",
                ".git/objects/",
                ".git/objects/info/",
                ".git/objects/info/alternates",
                ".git/refs/",
                ".gitignore",
                "bare/",
                "bare/.git/",
                "bare/.git/hooks/",
                "bare/.git/hooks/h",
                "secrets/",
                "secrets/deep/",
                "secrets/deep/key",
            ]
        );
        assert_eq!(left_out, 1);
        let attempts = fs::read_dir(temp.path("data/work")).unwrap();
        let repo = attempts.map(|a| a.unwrap().path().join("repo")).next();
        for place in places {
            let content = fs::read(repo.as_ref().unwrap().join(place)).unwrap();
            assert_eq!(content, b"", "{place}");
        }
    }

    /// Rule 7: no rule takes `.git`, in the source, in a nested repository or on the way up.
    #[test]
    fn git_is_never_judged_by_a_rule() {
        let temp = Temp::new();
        repo_at(&temp, "source");
        repo_at(&temp, "source/in");
        temp.file("source/.gitignore", ".*\n!.gitignore\n");
        temp.file("source/.env", "");
        temp.file("source/.git/hooks/h", "");
        let (found, left_out) = copied(&temp, "source", &[]).unwrap();
        for kept in [".git/HEAD", "in/.git/HEAD"] {
            assert!(found.contains(&kept.to_owned()), "{kept}: {found:?}");
        }
        assert!(!found.contains(&".env".to_owned()), "{found:?}");
        assert_eq!(left_out, 1);
    }

    /// Its content would be copied as ordinary files, with every token.
    #[test]
    fn a_source_that_is_git_itself_or_a_bare_repository_is_refused() {
        let temp = Temp::new();
        repo_at(&temp, "top");
        temp.file("top/.gitignore", ".*\n");
        temp.dir("top/.git/hooks");
        temp.dir("other/.Git/x");
        symlink(temp.path("top/.git/hooks"), temp.path("to-hooks")).unwrap();
        let in_git = "the source is a .git folder or lies in one";
        for source in ["top/.git", "top/.git/hooks", "to-hooks", "other/.Git/x"] {
            assert_eq!(why(&temp, source), in_git, "{source}");
        }
        temp.file("bare.git/HEAD", "ref: refs/heads/main\n");
        temp.dir("bare.git/objects");
        temp.dir("bare.git/refs/heads");
        temp.dir("bare.git/logs/deep");
        let bare = "the source is a bare repository or lies in one";
        assert_eq!(why(&temp, "bare.git"), bare);
        for source in ["bare.git/logs", "bare.git/logs/deep"] {
            let got = why(&temp, source);
            let named = fs::canonicalize(temp.path("bare.git")).unwrap();
            assert_eq!(got, format!("{named:?}: {bare}"), "{source}");
        }
        // Controls: one or two of the signs are an ordinary folder, and a worktree with its own
        // `.git` file inside a bare repository is an ordinary source.
        temp.dir("plain/refs");
        temp.file("two/HEAD", "ref: refs/heads/main\n");
        temp.dir("two/refs");
        temp.file("bare.git/tree/.git", "gitdir: elsewhere\n");
        temp.file("bare.git/tree/f", "");
        for source in ["plain", "two", "bare.git/tree"] {
            copied(&temp, source, &[]).expect(source);
        }
    }

    /// Git follows a `.git` link and goes on upwards where it leads to no repository: to stop at
    /// it would lose the rules above.
    #[test]
    fn a_git_link_at_the_source_or_above_ends_the_copy() {
        let temp = Temp::new();
        repo_at(&temp, "real");
        temp.dir("ordinary");
        for (number, target) in ["real/.git", "nowhere", "ordinary"].into_iter().enumerate() {
            let top = format!("o{number}");
            repo_at(&temp, &top);
            temp.file(&format!("{top}/.gitignore"), ".env\n");
            temp.file(&format!("{top}/sub/s/.env"), "");
            let link = temp.path(&format!("{top}/sub/.git"));
            symlink(temp.path(target), link).unwrap();
            assert_eq!(
                why(&temp, &format!("{top}/sub")),
                "\".git\": .git is a link"
            );
            let named = fs::canonicalize(temp.path(&format!("{top}/sub"))).unwrap();
            let named = named.join(".git");
            let got = why(&temp, &format!("{top}/sub/s"));
            assert_eq!(got, format!("{named:?}: .git is a link"), "{target}");
            // Inside the source it is the top of a repository, and the outer rule still holds.
            let (found, left_out) = copied(&temp, &top, &[]).expect(target);
            assert!(found.contains(&"sub/.git@".to_owned()), "{found:?}");
            assert_eq!(left_out, 1, "{target}");
        }
    }

    #[test]
    fn a_change_of_device_at_any_folder_on_the_way_ends_the_copy() {
        let temp = Temp::new();
        repo_at(&temp, "to\np");
        temp.dir("to\np/a/b");
        temp.dir("plain/a");
        let open = |name: &str| {
            let folder = temp.path(name);
            rustix::fs::open(folder, DIRECTORY, Mode::empty()).unwrap()
        };
        let user = Rules::of_user(&no_env).unwrap();
        let run = Run::new(&quiet, RULE_TIME);
        // No test can mount: the folders that are asked about are said to be elsewhere by their
        // number on the way up, `a` first and the top of the repository second.
        let found = |from: &OwnedFd, other: &[usize]| {
            let asked = Cell::new(0);
            let elsewhere = |_: &rustix::fs::Stat| {
                asked.set(asked.get() + 1);
                other.contains(&asked.get())
            };
            above(from, &elsewhere, Arc::clone(&user), &run, &go).map(|_| ())
        };
        let from = open("to\np/a/b");
        found(&from, &[]).unwrap();
        let named = fs::canonicalize(temp.path("to\np")).unwrap();
        let why =
            format!("{named:?}: the repository of the source lies beyond a file system boundary");
        // Also where the way leaves the device and comes back.
        for other in [&[1][..], &[2], &[1, 2]] {
            let got = found(&from, other).unwrap_err().to_string();
            assert_eq!(got, why, "{other:?}");
        }
        // Without a repository a change does not matter.
        found(&open("plain/a"), &[1, 2, 3, 4, 5]).unwrap();
    }

    /// The rules above the source are read by `..`: a move during the last of them is seen.
    #[test]
    fn a_source_that_is_moved_while_the_rules_are_read_ends_the_copy() {
        let temp = Temp::new();
        repo_at(&temp, "top");
        temp.dir("top/a/source");
        temp.dir("other/x");
        let (from, to) = (temp.path("top/a/source"), temp.path("other/x/source"));
        let mut read = 0;
        let _hook = hook::set(move |found| {
            if found == "listed .gitignore" {
                read += 1;
                if read == 2 {
                    fs::rename(&from, &to).unwrap();
                }
            }
        });
        let moved = "the source was moved while its rules were read";
        assert_eq!(why(&temp, "top/a/source"), moved);
    }

    /// Section 4: the rules of a `.gitignore` at a denied place count; its content stays out.
    #[test]
    fn a_denied_gitignore_still_holds() {
        let temp = Temp::new();
        temp.file("source/sub/.gitignore", "left\n");
        temp.file("source/sub/left", "");
        temp.file("source/sub/kept", "");
        let (found, left_out) = copied(&temp, "source", &["sub/.gitignore"]).unwrap();
        assert_eq!(found, ["sub/", "sub/.gitignore", "sub/kept"]);
        assert_eq!(left_out, 1);
        let attempts = fs::read_dir(temp.path("data/work")).unwrap();
        let repo = attempts.map(|a| a.unwrap().path().join("repo")).next();
        let content = fs::read(repo.unwrap().join("sub/.gitignore")).unwrap();
        assert_eq!(content, b"");
    }

    #[test]
    fn a_source_below_the_top_has_the_rules_of_the_folders_on_the_way() {
        let temp = Temp::new();
        temp.file(".gitignore", "a\n");
        repo_at(&temp, "top");
        temp.file("top/.git/info/exclude", "excluded\n");
        temp.file("top/.gitignore", "*.env\n/way/source/from-top\n");
        temp.file("top/way/.gitignore", "from-way\n!way.env\n");
        // A folder without any sign is passed.
        temp.dir("top/way/.git");
        for name in ["a", "excluded", "b.env", "way.env", "from-top", "from-way"] {
            temp.file(&format!("top/way/source/{name}"), name);
        }
        let (found, left_out) = copied(&temp, "top/way/source", &[]).unwrap();
        assert_eq!(found, ["a", "way.env"]);
        assert_eq!(left_out, 4);
        // The source itself, or a folder on the way, is ignored.
        for rule in ["source/\n", "/way\n"] {
            temp.file("top/.gitignore", rule);
            assert_eq!(
                why(&temp, "top/way/source"),
                "the source lies in a folder that git ignores",
                "{rule}"
            );
        }
        // A worktree or a submodule on the way is the top: nothing above it counts.
        temp.file("top/way/.gitignore", "a\n");
        fs::remove_dir(temp.path("top/way/.git")).unwrap();
        temp.file("top/way/.git", "gitdir: elsewhere\n");
        let (found, _) = copied(&temp, "top/way/source", &[]).unwrap();
        assert_eq!(
            found,
            ["b.env", "excluded", "from-top", "from-way", "way.env"]
        );
    }

    /// Without a repository up to the root nothing above the source counts.
    #[test]
    fn a_folder_without_git_has_its_own_rules_and_the_user_file() {
        let temp = Temp::new();
        temp.file(".gitignore", "a\n");
        temp.file("source/.gitignore", "b\n");
        for name in ["a", "b", "from-the-user"] {
            temp.file(&format!("source/{name}"), name);
        }
        let (found, left_out) = copied(&temp, "source", &[]).unwrap();
        assert_eq!(found, [".gitignore", "a"]);
        assert_eq!(left_out, 2);
    }

    /// Section 5: the closed list, in every repository and below `.git/modules`.
    #[test]
    fn of_git_only_the_closed_list_comes_in() {
        let temp = Temp::new();
        repo_at(&temp, "source");
        let token = "[remote \"o\"]\nurl = https://u:FAKE-TOKEN@h/r\n";
        temp.file("source/.git/config", token);
        for name in [
            "index",
            "sharedindex.1",
            "packed-refs",
            "shallow",
            "objects/ab/cd",
            "objects/info/http-alternates",
            "refs/heads/main",
            "FETCH_HEAD",
            "ORIG_HEAD",
            "MERGE_HEAD",
            "description",
            "hooks/pre-commit",
            "info/refs",
            "logs/HEAD",
            "worktrees/w/config.worktree",
            "modules/config",
            "modules/dir/a/HEAD",
            "modules/dir/a/config",
            "modules/dir/a/index",
            "modules/dir/a/logs/HEAD",
            "modules/dir/a/modules/inner/HEAD",
            "modules/dir/a/modules/inner/config",
            "modules/half/refs/x",
            "modules/half/config",
        ] {
            temp.file(&format!("source/.git/{name}"), "FAKE-TOKEN");
        }
        for module in ["modules/dir/a", "modules/dir/a/modules/inner"] {
            let at = temp.path(&format!("source/.git/{module}"));
            fs::write(
                at.join("HEAD"),
                "0123456789012345678901234567890123456789\n",
            )
            .unwrap();
            fs::create_dir_all(at.join("objects")).unwrap();
            fs::create_dir_all(at.join("refs")).unwrap();
        }
        temp.file("source/no-repository/.git/config", "FAKE-TOKEN");
        let (found, left_out) = copied(&temp, "source", &[]).unwrap();
        assert_eq!(left_out, 0);
        let module = |at: &str, more: &[&str]| -> Vec<String> {
            let names = ["", "HEAD", "config", "objects/", "refs/"];
            let names = names.iter().chain(more);
            names.map(|name| format!(".git/{at}{name}")).collect()
        };
        let mut expected = module(
            "",
            &[
                "index",
                "sharedindex.1",
                "packed-refs",
                "shallow",
                "objects/ab/",
                "objects/ab/cd",
                "refs/heads/",
                "refs/heads/main",
                "modules/",
                "modules/dir/",
            ],
        );
        expected.extend(module("modules/dir/a/", &["index", "modules/"]));
        expected.extend(module("modules/dir/a/modules/inner/", &[]));
        expected.extend(["no-repository/", "no-repository/.git/"].map(str::to_owned));
        expected.sort();
        assert_eq!(found, expected);
        let attempts = fs::read_dir(temp.path("data/work")).unwrap();
        let repo = attempts.map(|a| a.unwrap().path().join("repo")).next();
        for config in [
            ".git/config",
            ".git/modules/dir/a/config",
            ".git/modules/dir/a/modules/inner/config",
        ] {
            let written = fs::read_to_string(repo.as_ref().unwrap().join(config)).unwrap();
            assert_eq!(written, CONFIG_SHA1, "{config}");
        }
    }

    #[test]
    fn a_repository_that_cannot_be_carried_gets_a_git_folder_that_refuses() {
        let sha256 = "[extensions]\nobjectformat = sha256\n";
        let cases: [(&str, &str, Option<&str>); 6] = [
            ("reftable", "", None),
            ("config", "[extensions]\nrefstorage = reftable\n", None),
            ("config", "[extensions]\nobjectformat = other\n", None),
            ("config", "[broken\n", None),
            ("config", sha256, Some(CONFIG_SHA256)),
            (
                "config",
                "[extensions]\nworktreeConfig = true\n",
                Some(CONFIG_SHA1),
            ),
        ];
        for (name, content, carried) in cases {
            let temp = Temp::new();
            repo_at(&temp, "source");
            temp.file("source/.git/index", "i");
            temp.file(&format!("source/.git/{name}"), content);
            temp.file("source/kept", "kept");
            let (found, _) = copied(&temp, "source", &[]).unwrap();
            let attempts = fs::read_dir(temp.path("data/work")).unwrap();
            let repo = attempts.map(|a| a.unwrap().path().join("repo")).next();
            let read = |file: &str| fs::read_to_string(repo.as_ref().unwrap().join(file)).unwrap();
            assert_eq!(
                read(".git/config"),
                carried.unwrap_or(CONFIG_REFUSED),
                "{content}"
            );
            let mut expected = vec![".git/", ".git/HEAD", ".git/config"];
            if carried.is_some() {
                expected.push(".git/index");
            } else {
                assert_eq!(read(".git/HEAD"), HEAD_REFUSED);
            }
            expected.extend([".git/objects/", ".git/refs/", "kept"]);
            assert_eq!(found, expected, "{name} {content}");
        }
        // A configuration that is a link is not understood; it is not followed.
        let temp = Temp::new();
        repo_at(&temp, "source");
        temp.file("outside", "");
        symlink(temp.path("outside"), temp.path("source/.git/config")).unwrap();
        let (found, _) = copied(&temp, "source", &[]).unwrap();
        assert!(!found.contains(&".git/config@".to_owned()), "{found:?}");
        let config = fs::read_to_string(only_copy(&temp).join(".git/config")).unwrap();
        assert_eq!(config, CONFIG_REFUSED);
    }

    /// A token in `http.extraHeader` makes a line long, and no line of a configuration is matched.
    /// Past a limit of the file we write our own all the same: the repository only cannot be
    /// carried.
    #[test]
    fn a_configuration_past_a_limit_of_its_file_ends_nothing() {
        let line = format!("[http]\nextraHeader = {}\n", "t".repeat(4096));
        let bytes = format!("#{}\n", "c".repeat(1022)).repeat(257);
        let lines = "\n".repeat(10_001);
        for (config, written, carried) in [
            (&line, CONFIG_SHA1, true),
            (&bytes, CONFIG_REFUSED, false),
            (&lines, CONFIG_REFUSED, false),
        ] {
            let temp = Temp::new();
            repo_at(&temp, "source");
            temp.file("source/.git/config", config);
            temp.file("source/.git/index", "i");
            let (found, _) = copied(&temp, "source", &[]).unwrap();
            assert_eq!(
                found.contains(&".git/index".to_owned()),
                carried,
                "{found:?}"
            );
            let got = fs::read_to_string(only_copy(&temp).join(".git/config")).unwrap();
            assert_eq!(got, written);
        }
        // The same long line in the file of the user.
        let temp = Temp::new();
        temp.dir("source");
        temp.file("home/.gitconfig", &line);
        copied(&temp, "source", &[]).unwrap();
    }

    /// The configuration is a file when it is opened, or it is as if it were not one.
    #[test]
    fn a_fifo_that_takes_the_place_of_the_configuration_is_not_read_as_empty() {
        let temp = Temp::new();
        repo_at(&temp, "source");
        let file = temp.file("source/.git/config", "");
        // The second reading is the one that decides: the first is for the words.
        let mut read = 0;
        let _hook = hook::set(move |found| {
            if found == "config" {
                read += 1;
                if read == 2 {
                    fs::remove_file(&file).unwrap();
                    fifo(&file);
                }
            }
        });
        copied(&temp, "source", &[]).unwrap();
        let written = fs::read_to_string(only_copy(&temp).join(".git/config")).unwrap();
        assert_eq!(written, CONFIG_REFUSED);
    }

    #[test]
    fn a_denied_place_stands_in_a_repository_that_cannot_be_carried() {
        let temp = Temp::new();
        repo_at(&temp, "source");
        temp.dir("source/.git/reftable");
        temp.file("source/.git/logs/HEAD", "FAKE-TOKEN");
        temp.file("source/.git/config", "FAKE-TOKEN");
        let places = [".git/logs/HEAD", ".git/config"];
        let (found, _) = copied(&temp, "source", &places).unwrap();
        assert_eq!(
            found,
            [
                ".git/",
                ".git/HEAD",
                ".git/config",
                ".git/logs/",
                ".git/logs/HEAD",
                ".git/objects/",
                ".git/refs/",
            ]
        );
        for place in places {
            assert_eq!(
                fs::read(only_copy(&temp).join(place)).unwrap(),
                b"",
                "{place}"
            );
        }
    }

    #[test]
    fn a_nested_repository_below_the_top_keeps_the_rules_above_the_source() {
        let temp = Temp::new();
        repo_at(&temp, "top");
        temp.file("top/.gitignore", "*.env\n/way/in/outer\n");
        repo_at(&temp, "top/way/in");
        temp.file("top/way/in/.gitignore", "!x.env\n");
        temp.file("top/way/in/.git/info/exclude", "inner\n");
        for name in ["x.env", "outer", "inner", "kept"] {
            temp.file(&format!("top/way/in/{name}"), "");
        }
        let (found, left_out) = copied(&temp, "top/way", &[]).unwrap();
        assert_eq!(working(&found), ["in/", "in/.gitignore", "in/kept"]);
        assert_eq!(left_out, 3);
    }

    /// The closed list names files and folders; what is a link stays one.
    #[test]
    fn a_link_in_git_is_judged_as_a_link() {
        let temp = Temp::new();
        repo_at(&temp, "source");
        temp.file("outside", "FAKE-TOKEN");
        for name in ["index", "config.worktree"] {
            symlink(
                temp.path("outside"),
                temp.path(&format!("source/.git/{name}")),
            )
            .unwrap();
        }
        // A repository below `modules` with a link as `HEAD` is none: an ordinary folder there.
        temp.dir("source/.git/modules/m/objects");
        temp.dir("source/.git/modules/m/refs");
        temp.file("source/.git/modules/m/config", "FAKE-TOKEN");
        symlink("refs/heads/main", temp.path("source/.git/modules/m/HEAD")).unwrap();
        let (found, _) = copied(&temp, "source", &[]).unwrap();
        assert_eq!(
            found,
            [
                ".git/",
                ".git/HEAD",
                ".git/config",
                ".git/index@",
                ".git/modules/",
                ".git/objects/",
                ".git/refs/",
            ]
        );
    }

    /// Git takes a link for `objects`, and for `HEAD` a link to a ref: the names alone count, at
    /// the source and above it.
    #[test]
    fn a_bare_source_is_known_by_its_names_alone() {
        let temp = Temp::new();
        for linked in SIGNS {
            let bare = format!("{linked}.git");
            temp.file(&format!("{bare}/HEAD"), "ref: refs/heads/main\n");
            temp.file(&format!("{bare}/tree/f"), "");
            temp.dir(&format!("{bare}/objects"));
            temp.dir(&format!("{bare}/refs"));
            let real = temp.path(&format!("{bare}/real"));
            fs::rename(temp.path(&format!("{bare}/{linked}")), real).unwrap();
            symlink("real", temp.path(&format!("{bare}/{linked}"))).unwrap();
            for source in [bare.clone(), format!("{bare}/tree")] {
                let why = why(&temp, &source);
                let wanted = "the source is a bare repository or lies in one";
                assert!(why.ends_with(wanted), "{source}: {why}");
            }
        }
    }

    /// The `.bare` layout, where `.git` is a file that points to a bare repository in the source,
    /// and a bare folder deeper down: no token of a `config` or a log reaches the copy.
    #[test]
    fn a_bare_repository_inside_the_source_is_carried_as_a_git_folder() {
        let temp = Temp::new();
        temp.dir("work");
        run_git(&temp, "work", &["init", "-q"]);
        temp.file("work/f", "");
        run_git(&temp, "work", &["add", "f"]);
        run_git(&temp, "work", &["commit", "-qm", "one"]);
        temp.file("source/.git", "gitdir: ./.bare\n");
        temp.file("source/.gitignore", "old.git/\n");
        let url = "https://user:FAKE-TOKEN@127.0.0.1:1/r.git";
        for bare in [".bare", "a/b/fixture.git", "old.git"] {
            let bare = format!("source/{bare}");
            run_git(&temp, ".", &["clone", "-q", "--bare", "work", &bare]);
            run_git(&temp, &bare, &["config", "remote.origin.url", url]);
            temp.file(&format!("{bare}/logs/HEAD"), url);
        }
        let (found, left_out) = copied(&temp, "source", &[]).unwrap();
        let repo = only_copy(&temp);
        for bare in [".bare", "a/b/fixture.git"] {
            let config = fs::read_to_string(repo.join(bare).join("config")).unwrap();
            assert_eq!(config, [CONFIG_SHA1, CONFIG_BARE].concat(), "{bare}");
        }
        for path in found.iter().filter(|p| !p.ends_with('/')) {
            let content = fs::read(repo.join(path)).unwrap();
            assert!(!content.windows(10).any(|w| w == b"FAKE-TOKEN"), "{path}");
        }
        // Its ignore state is that of any folder.
        assert!(!repo.join("old.git").exists(), "{found:?}");
        assert_eq!(left_out, 1);
        let copy = repo.strip_prefix(temp.path(".")).unwrap().to_str().unwrap();
        assert!(run_git(&temp, copy, &["log", "--oneline"]).contains("one"));
        // As in the source, and no file is shown as deleted.
        let (done, said) = git(&temp, copy, &["status", "--porcelain"]);
        assert!(!done && said.contains("work tree"), "{said}");
    }

    /// A link among the three names, or `reftable`: the refusing form, never the files as they are.
    #[test]
    fn a_bare_folder_that_cannot_be_carried_refuses_git() {
        let temp = Temp::new();
        repo_at(&temp, "source");
        let odd_ones = ["HEAD", "objects", "refs", "reftable"];
        for odd in odd_ones {
            let bare = format!("source/in/{odd}.git");
            temp.file(&format!("{bare}/HEAD"), "ref: refs/heads/main\n");
            temp.dir(&format!("{bare}/objects"));
            temp.dir(&format!("{bare}/refs"));
            temp.file(&format!("{bare}/config"), "[include]\npath = FAKE-TOKEN\n");
            temp.file(&format!("{bare}/logs/HEAD"), "FAKE-TOKEN");
            if odd == "reftable" {
                temp.dir(&format!("{bare}/reftable"));
            } else {
                let real = temp.path(&format!("{bare}/real"));
                fs::rename(temp.path(&format!("{bare}/{odd}")), real).unwrap();
                symlink("real", temp.path(&format!("{bare}/{odd}"))).unwrap();
            }
        }
        let (done, lines) = copied_saying(&temp, "source", &[]);
        let (found, _) = done.unwrap();
        let repo = only_copy(&temp);
        for odd in odd_ones {
            let bare = format!("in/{odd}.git");
            let below = format!("{bare}/");
            let inside = found.iter().filter_map(|p| p.strip_prefix(&below));
            let inside: Vec<&str> = inside.filter(|p| !p.is_empty()).collect();
            assert_eq!(inside, ["HEAD", "config", "objects/", "refs/"], "{odd}");
            let read = |name: &str| fs::read_to_string(repo.join(&bare).join(name)).unwrap();
            assert_eq!(read("config"), CONFIG_REFUSED, "{odd}");
            assert_eq!(read("HEAD"), HEAD_REFUSED, "{odd}");
            let word = format!("\"{bare}\": not followed in the configuration: \"include\"");
            assert!(lines.contains(&word), "{odd}: {lines:?}");
        }
    }

    /// With `.git` beside the names its own `config` and logs would come in raw: at the source and
    /// above it. Inside the source the names decide.
    #[test]
    fn a_source_with_git_and_the_three_names_is_bare() {
        let temp = Temp::new();
        for (top, as_folder) in [("folder", true), ("file", false)] {
            if as_folder {
                repo_at(&temp, top);
            } else {
                temp.file(&format!("{top}/.git"), "gitdir: ./x\n");
            }
            temp.file(&format!("{top}/HEAD"), "ref: refs/heads/main\n");
            temp.dir(&format!("{top}/objects"));
            temp.dir(&format!("{top}/refs"));
            temp.file(&format!("{top}/sub/f"), "");
            for source in [top.to_owned(), format!("{top}/sub")] {
                let why = why(&temp, &source);
                let wanted = "the source is a bare repository or lies in one";
                assert!(why.ends_with(wanted), "{source}: {why}");
            }
        }
        repo_at(&temp, "outer");
        temp.file("outer/in/HEAD", "ref: refs/heads/main\n");
        temp.dir("outer/in/objects");
        temp.dir("outer/in/refs");
        temp.file("outer/in/.git/config", "FAKE-TOKEN");
        let (found, _) = copied(&temp, "outer", &[]).unwrap();
        assert!(!found.iter().any(|p| p.starts_with("in/.git")), "{found:?}");
    }

    /// Git takes a link as `HEAD`; in a folder named `.git` it is no `HEAD` here, and doubt ends.
    #[test]
    fn a_git_folder_with_a_linked_head_ends_the_copy() {
        let temp = Temp::new();
        for at in ["source", "source/in"] {
            repo_at(&temp, at);
        }
        for (at, named) in [("source/in", "in/.git"), ("source", ".git")] {
            let head = temp.path(&format!("{at}/.git/HEAD"));
            fs::remove_file(&head).unwrap();
            symlink("refs/heads/main", &head).unwrap();
            let why = why(&temp, "source");
            assert_eq!(why, format!("\"{named}\": neither a repository nor none"));
        }
    }

    #[test]
    fn an_unreadable_head_of_a_nested_bare_folder_names_the_folder() {
        let temp = Temp::new();
        repo_at(&temp, "source");
        temp.file("source/a/b.git/HEAD", "ref: refs/heads/main\n");
        temp.dir("source/a/b.git/objects");
        temp.dir("source/a/b.git/refs");
        let head = temp.path("source/a/b.git/HEAD");
        let none = std::os::unix::fs::PermissionsExt::from_mode(0o000);
        fs::set_permissions(&head, none).unwrap();
        let why = why(&temp, "source");
        assert!(why.starts_with("\"a/b.git\": "), "{why}");
    }

    /// Two of the three names make no repository: an ordinary folder, copied whole.
    #[test]
    fn a_folder_with_two_of_the_names_is_copied_whole() {
        let temp = Temp::new();
        repo_at(&temp, "source");
        for missing in SIGNS {
            for name in SIGNS.iter().filter(|name| **name != missing) {
                temp.file(&format!("source/no-{missing}/{name}/f"), "");
            }
            temp.file(&format!("source/no-{missing}/config"), "");
            // Also above the source.
            temp.file(&format!("source/no-{missing}/sub/f"), "");
        }
        let (found, _) = copied(&temp, "source", &[]).unwrap();
        for missing in SIGNS {
            for name in SIGNS.iter().filter(|name| **name != missing) {
                let kept = format!("no-{missing}/{name}/f");
                assert!(found.contains(&kept), "{kept}: {found:?}");
            }
            assert!(found.contains(&format!("no-{missing}/config")), "{found:?}");
            copied(&temp, &format!("source/no-{missing}/sub"), &[]).unwrap();
        }
    }

    #[test]
    fn doubt_about_the_rules_ends_the_copy_and_names_the_file() {
        let temp = Temp::new();
        repo_at(&temp, "source");
        temp.file("source/a\nb/.gitignore", "q[[:]\n");
        assert_eq!(
            why(&temp, "source"),
            "\"a\\nb/.gitignore\": line 1: `[:` without `:]` is not supported"
        );
        fs::remove_file(temp.path("source/a\nb/.gitignore")).unwrap();
        // A FIFO is never opened; a link and a folder give no rules.
        fifo(&temp.path("source/.gitignore"));
        assert_eq!(
            why(&temp, "source"),
            "\".gitignore\": a FIFO, a socket or a device"
        );
        fs::remove_file(temp.path("source/.gitignore")).unwrap();
        temp.file("rules", "kept\n");
        temp.file("source/kept", "");
        symlink(temp.path("rules"), temp.path("source/.gitignore")).unwrap();
        temp.dir("source/sub/.gitignore");
        let (found, _) = copied(&temp, "source", &[]).unwrap();
        assert!(found.contains(&"kept".to_owned()), "{found:?}");
        // `info/exclude`, and `info`, as a link: both lead to a file of rules that would be read.
        temp.file("elsewhere/exclude", "kept\n");
        symlink(temp.path("elsewhere"), temp.path("source/.git/info")).unwrap();
        let why_exclude = why(&temp, "source");
        assert!(
            why_exclude.starts_with("\".git/info/exclude\""),
            "{why_exclude}"
        );
        fs::remove_file(temp.path("source/.git/info")).unwrap();
        temp.dir("source/.git/info");
        symlink(temp.path("rules"), temp.path("source/.git/info/exclude")).unwrap();
        assert!(why(&temp, "source").contains("info/exclude"));
        fs::remove_file(temp.path("source/.git/info/exclude")).unwrap();
        // A refused line of the `info/exclude` above the source names its file too.
        temp.file("source/.git/info/exclude", "q[[:]\n");
        assert_eq!(
            why(&temp, "source/sub"),
            "\".git/info/exclude\": line 1: `[:` without `:]` is not supported"
        );
        fs::remove_file(temp.path("source/.git/info/exclude")).unwrap();
        // Some signs of a repository only, at the top, below and on the way up.
        temp.dir("source/half/.git/refs");
        assert_eq!(
            why(&temp, "source"),
            "\"half/.git\": neither a repository nor none"
        );
        fs::remove_dir(temp.path("source/.git/refs")).unwrap();
        assert!(why(&temp, "source").starts_with("\".git\": neither"));
        assert!(why(&temp, "source/sub").contains("neither"));
    }

    /// Every line about the rules and `.git`, whole, with names escaped and no value of a file.
    #[test]
    fn what_is_not_followed_or_carried_has_one_line_with_its_name() {
        let temp = Temp::new();
        repo_at(&temp, "s");
        temp.file("home/.gitconfig", "[include]\npath = FAKE-TOKEN\n");
        temp.file(
            "s/.git/config",
            "[include]\npath = FAKE-TOKEN\n[extensions]\nworktreeConfig = true\n",
        );
        temp.file("s/.git/objects/info/alternates", "/FAKE-TOKEN\n");
        temp.file("s/m\nod/.git", "gitdir: FAKE-TOKEN\n");
        repo_at(&temp, "s/r\nt");
        temp.dir("s/r\nt/.git/reftable");
        repo_at(&temp, "s/u\nf");
        temp.file("s/u\nf/.git/config", "#".repeat(300 * 1024));
        repo_at(&temp, "s/.git/modules/s\nub");
        // `repo_at` made `modules/s\nub/.git`; a git folder there holds the signs itself.
        let module = temp.path("s/.git/modules/s\nub");
        fs::rename(module.join(".git/HEAD"), module.join("HEAD")).unwrap();
        fs::rename(module.join(".git/objects"), module.join("objects")).unwrap();
        fs::rename(module.join(".git/refs"), module.join("refs")).unwrap();
        fs::write(
            module.join("config"),
            "[core]\nexcludesFile = /FAKE-TOKEN\n",
        )
        .unwrap();
        let (done, mut lines) = copied_saying(&temp, "s", &[]);
        done.unwrap();
        lines.sort();
        let file = temp.path("home/.gitconfig");
        let not_followed = "not followed in the configuration:";
        let unfit = "the configuration is no file or above 256 KiB: what of it is not followed \
                     cannot be said";
        let refused = "the repository cannot be carried: git does not work in its copy";
        let mut expected = vec![
            "0 entries that git ignores are left out".to_owned(),
            format!("{file:?}: an include of git is not followed (the word \"include\")"),
            format!("\".git\": {not_followed} \"include\""),
            format!("\".git\": {not_followed} \"worktreeconfig\""),
            "\".git\": an extension of git is not carried into the copy".to_owned(),
            "\".git\": objects of another folder (alternates) are not in the copy".to_owned(),
            "\"m\\nod\": .git is not a folder: its info/exclude is not read".to_owned(),
            format!("\"r\\nt/.git\": {refused}"),
            format!("\"u\\nf/.git\": {unfit}"),
            format!("\"u\\nf/.git\": {refused}"),
            format!("\".git/modules/s\\nub\": {not_followed} \"excludesfile\""),
        ];
        expected.sort();
        assert_eq!(lines, expected);
    }

    /// The `config` of the repository above the source is read for the words only, also a denied
    /// `.git` has them said.
    #[test]
    fn the_words_are_searched_where_a_repository_is_recognised() {
        let temp = Temp::new();
        repo_at(&temp, "top");
        temp.file("top/.git/config", "[core]\nsparseCheckout = true\n");
        temp.dir("top/source");
        let said = |named: &Path, word: &str| {
            format!("{named:?}: not followed in the configuration: \"{word}\"")
        };
        let (done, lines) = copied_saying(&temp, "top/source", &[]);
        done.unwrap();
        let named = fs::canonicalize(temp.path("top")).unwrap().join(".git");
        assert_eq!(lines[0], said(&named, "sparsecheckout"));
        assert_eq!(lines.len(), 2, "{lines:?}");
        let (done, lines) = copied_saying(&temp, "top", &[".git"]);
        done.unwrap();
        assert_eq!(lines[0], said(Path::new(".git"), "sparsecheckout"));
        assert_eq!(lines.len(), 2, "{lines:?}");
    }

    #[test]
    fn one_copy_writes_twenty_lines_about_rules_and_then_the_number_of_the_rest() {
        let temp = Temp::new();
        for number in 0..30 {
            temp.file(&format!("s/n{number}/.git"), "gitdir: x\n");
        }
        let (done, lines) = copied_saying(&temp, "s", &[]);
        done.unwrap();
        assert_eq!(lines.len(), 22, "{lines:?}");
        assert!(
            lines[..20]
                .iter()
                .all(|line| line.contains("is not a folder"))
        );
        assert_eq!(
            lines[20..],
            [
                "10 more lines about the rules and .git are not shown",
                "0 entries that git ignores are left out",
            ]
        );
        // The line that says why the copy ended does not count.
        temp.dir("s/n0/half/.git/refs");
        let (done, lines) = copied_saying(&temp, "s", &[]);
        done.unwrap_err();
        assert!(
            lines
                .last()
                .unwrap()
                .starts_with("cannot prepare a workspace from ")
        );
    }

    /// One line for each cause that ends a copy: the source and the file, both escaped, and never
    /// what stands in a file.
    #[test]
    fn each_cause_that_ends_a_copy_has_its_line() {
        const SOURCE: &str = "so\nurce";
        let stars = "*a".repeat(13);
        let long = "t".repeat(1025);
        let too_long = format!("#{}\n", "t".repeat(1022)).repeat(257);
        let many = "a\n".repeat(10_001);
        let in_rules = "\"a\\nb/.gitignore\": ";
        // A file below the source, its content, and what the line says after the source.
        let files: [(&str, &str, String); 7] = [
            (
                "q[[:]FAKE\n",
                "line 1: `[:` without `:]` is not supported",
                String::new(),
            ),
            (&stars, "line 1: more than 12 groups of `*`", String::new()),
            ("FAKE\0\n", "a NUL byte", String::new()),
            (
                "\n[\\a-[:digit:]]\n",
                "line 2: `-[:` is not supported",
                String::new(),
            ),
            (&long, "a line of more than 1 KiB", String::new()),
            (&too_long, "a file of more than 256 KiB", String::new()),
            (&many, "a file of more than 10,000 lines", String::new()),
        ];
        let check = |temp: &Temp, source: &str, said: &str| {
            let (done, lines) = copied_saying(temp, source, &[]);
            done.expect_err(said);
            let source = temp.path(source);
            let line = format!("cannot prepare a workspace from {source:?}: {said}");
            assert_eq!(lines, [line]);
        };
        for (content, said, _) in &files {
            let temp = Temp::new();
            temp.file(&format!("{SOURCE}/a\nb/.gitignore"), content);
            check(&temp, SOURCE, &format!("{in_rules}{said}"));
        }
        // The limits of one copy: of bytes, of lines, of levels.
        let too_much = "more than 4 MiB or 100,000 lines of ignore rules in one copy";
        for (content, files) in [
            (format!("#{}\n", "c".repeat(1022)).repeat(256), 17),
            (many.clone(), 11),
        ] {
            let temp = Temp::new();
            let content = content.strip_suffix("a\n").unwrap_or(&content);
            for number in 0..files {
                temp.file(&format!("{SOURCE}/d{number:02}/.gitignore"), content);
            }
            let (done, lines) = copied_saying(&temp, SOURCE, &[]);
            done.unwrap_err();
            assert!(lines[0].ends_with(too_much), "{lines:?}");
        }
        let temp = Temp::new();
        repo_at(&temp, "s");
        let deep = "d/".repeat(99);
        temp.file(&format!("s/a/b/{deep}.gitignore"), "a\n");
        let (done, lines) = copied_saying(&temp, "s/a/b", &[]);
        done.unwrap_err();
        assert!(
            lines[0].ends_with("ignore rules more than 100 folders deep"),
            "{lines:?}"
        );
        // What stands where rules are read.
        let temp = Temp::new();
        temp.dir(SOURCE);
        fifo(&temp.path(&format!("{SOURCE}/.gitignore")));
        check(
            &temp,
            SOURCE,
            "\".gitignore\": a FIFO, a socket or a device",
        );
        let temp = Temp::new();
        temp.dir(&format!("{SOURCE}/ha\nlf/.git/refs"));
        check(
            &temp,
            SOURCE,
            "\"ha\\nlf/.git\": neither a repository nor none",
        );
        for (linked, said) in [
            (
                "info",
                "\".git/info/exclude\": not read: a link, or of another type",
            ),
            (
                "info/exclude",
                "\".git/info/exclude\": not read: a link, or of another type",
            ),
        ] {
            let temp = Temp::new();
            repo_at(&temp, SOURCE);
            temp.file("elsewhere/exclude", "FAKE\n");
            let link = temp.path(&format!("{SOURCE}/.git/{linked}"));
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            let target = match linked {
                "info" => temp.path("elsewhere"),
                _ => temp.path("elsewhere/exclude"),
            };
            symlink(target, link).unwrap();
            check(&temp, SOURCE, said);
        }
        // The source itself.
        let temp = Temp::new();
        repo_at(&temp, "to\np");
        temp.file("to\np/.gitignore", "so*\n");
        temp.dir(&format!("to\np/{SOURCE}"));
        let said = "the source lies in a folder that git ignores";
        check(&temp, &format!("to\np/{SOURCE}"), said);
        let temp = Temp::new();
        temp.dir(&format!("{SOURCE}/.git"));
        check(
            &temp,
            &format!("{SOURCE}/.git"),
            "the source is a .git folder or lies in one",
        );
        temp.file("b\nare/HEAD", "ref: refs/heads/main\n");
        temp.dir("b\nare/objects");
        temp.dir("b\nare/refs");
        check(
            &temp,
            "b\nare",
            "the source is a bare repository or lies in one",
        );
        symlink("nowhere", temp.path("b\nare/refs/.git")).unwrap();
        check(&temp, "b\nare/refs", "\".git\": .git is a link");
        // The files of the user.
        for (content, said) in [
            ("[core] x = FAKE\n", "line 1: not understood"),
            ("[core\nx = FAKE\n", "line 1: not understood"),
            (
                "[core]\nexcludesfile = FAKE\n",
                "core.excludesFile: the form of the value is not supported",
            ),
            (too_long.as_str(), "a file of more than 256 KiB"),
            (&"\n".repeat(10_001)[..], "a file of more than 10,000 lines"),
        ] {
            let temp = Temp::new();
            temp.dir(SOURCE);
            let file = temp.file("home/.gitconfig", content);
            check(&temp, SOURCE, &format!("{file:?}: {said}"));
        }
        let temp = Temp::new();
        temp.dir(SOURCE);
        temp.dir("home/.config/git/config");
        let file = temp.path("home/.config/git/config");
        check(&temp, SOURCE, &format!("{file:?}: not a file"));
    }

    /// Both places that match patterns hand the clock to the matching, not only a stop.
    #[test]
    fn the_time_is_asked_between_two_patterns_of_the_copy_and_of_the_way_up() {
        let temp = Temp::new();
        let patterns: String = (0..1000).map(|n| format!("x{n}\n")).collect();
        repo_at(&temp, "top");
        temp.file("top/.git/info/exclude", &patterns);
        temp.file("top/a/source/f", "");
        temp.dir("to");
        let limit = Duration::from_millis(50);
        // Each question takes a millisecond: after the limit few are left to ask.
        let asked = Cell::new(0);
        let stopped = || {
            asked.set(asked.get() + 1);
            thread::sleep(Duration::from_millis(1));
            false
        };
        let too_long = "the ignore rules take too long";
        let attempt = attempt(&temp);
        let run = Run::new(&quiet, limit);
        let (source, deny) = (temp.path("top/a/source"), Deny::default());
        let got = attempt.copy_run(&source, None, &deny, &no_env, &run, &stopped);
        assert_eq!(got.unwrap_err().to_string(), too_long);
        assert!(asked.get() < 500, "the way up asked {} times", asked.get());

        let open = |name: &str| {
            let folder = temp.path(name);
            rustix::fs::open(folder, DIRECTORY, Mode::empty()).unwrap()
        };
        let user = Rules::of_user(&no_env).unwrap();
        let rules = user.repository(Path::new(""), patterns.as_bytes()).unwrap();
        let start = Start {
            prefix: PathBuf::new(),
            rules,
            clock: Clock { left: limit },
        };
        asked.set(0);
        let (from, to) = (open("top/a/source"), open("to"));
        let got = copy_tree(&from, &to, start, &deny, (9, 9), &run, &stopped);
        assert_eq!(got.unwrap_err().to_string(), too_long);
        assert!(asked.get() < 500, "the loop asked {} times", asked.get());
    }

    #[test]
    fn a_gitignore_that_changes_before_it_is_read_ends_the_copy() {
        // Gone after the listing, gone after the check, and a FIFO after the check.
        for (step, then_fifo, said) in [
            ("listed .gitignore", false, "gone while it was read"),
            (".gitignore", false, "No such file or directory"),
            (".gitignore", true, "not a file"),
        ] {
            let temp = Temp::new();
            let file = temp.file("source/.gitignore", "a\n");
            let _hook = at(step, move || {
                fs::remove_file(&file).unwrap();
                if then_fifo {
                    fifo(&file);
                }
            });
            let got = why(&temp, "source");
            assert!(got.starts_with("\".gitignore\": "), "{got}");
            assert!(got.contains(said), "{got}");
        }
    }

    #[test]
    fn the_time_and_a_stop_end_the_matching_of_rules() {
        let temp = Temp::new();
        temp.file("source/a", "");
        let from = rustix::fs::open(temp.path("source"), DIRECTORY, Mode::empty()).unwrap();
        let to = temp.dir("to");
        let to = rustix::fs::open(to, DIRECTORY, Mode::empty()).unwrap();
        let clock = Clock {
            left: Duration::ZERO,
        };
        let run = Run::new(&quiet, RULE_TIME);
        let deny = Deny::default();
        let slow = copy_tree(&from, &to, start(clock), &deny, (9, 9), &run, &go);
        assert_eq!(
            slow.unwrap_err().to_string(),
            "the ignore rules take too long"
        );
        let mut clock = Clock { left: RULE_TIME };
        // The clock asks for a stop between two patterns, and counts down.
        let stop = std::cell::Cell::new(false);
        let stopped = || stop.get();
        let ran = clock.run(&stopped, |late| {
            assert!(!late());
            stop.set(true);
            assert!(late());
            Ok(())
        });
        assert_eq!(ran.unwrap_err().kind(), io::ErrorKind::Interrupted);
        let mut clock = Clock {
            left: Duration::from_millis(1),
        };
        let ran = clock.run(&go, |late| {
            let began = Instant::now();
            while !late() {
                assert!(began.elapsed() < Duration::from_secs(5), "no time limit");
            }
            Ok(())
        });
        assert!(ran.is_err());
    }

    /// Git in a test: its own home, and no configuration of the system or of the user.
    fn git(temp: &Temp, at: &str, args: &[&str]) -> (bool, String) {
        let home = temp.dir("git-home");
        let done = std::process::Command::new("git")
            .args(args)
            .current_dir(temp.path(at))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", &home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .unwrap();
        let said = [done.stdout, done.stderr].concat();
        (
            done.status.success(),
            String::from_utf8_lossy(&said).into_owned(),
        )
    }

    fn run_git(temp: &Temp, at: &str, args: &[&str]) -> String {
        let (done, said) = git(temp, at, args);
        assert!(done, "git {args:?} in {at}: {said}");
        said
    }

    /// 12E-12: the number counts only what git leaves out. A denied place stands in the copy as an
    /// empty file, and what `move_config` takes away afterwards was copied: neither is counted.
    #[test]
    fn t12e12u_a_denied_or_moved_place_is_not_counted_with_git_itself() {
        let temp = Temp::new();
        temp.dir("source");
        run_git(&temp, "source", &["init", "-q"]);
        temp.file("source/.gitignore", ".env\n*.log\nbuild/\n");
        temp.file("source/CLAUDE.md", "config");
        temp.file("source/keep", "kept");
        run_git(&temp, "source", &["add", ".gitignore", "CLAUDE.md", "keep"]);
        run_git(&temp, "source", &["commit", "-qm", "one"]);
        for name in [".env", "a.log", "b.log", "build/x", "build/deep/y"] {
            temp.file(&format!("source/{name}"), "FAKE-TOKEN");
        }
        // Git's own list: a folder as one. The denied `.env` is among them.
        let listed = run_git(
            &temp,
            "source",
            &["ls-files", "-o", "-i", "--exclude-standard", "--directory"],
        );
        assert_eq!(listed.lines().count(), 4, "{listed}");
        let attempt = attempt(&temp);
        let deny = Deny {
            places: [PathBuf::from(".env")].into(),
            files: HashSet::new(),
        };
        let env = home(&temp, "");
        let left_out = attempt
            .copy_repo(&temp.path("source"), None, &deny, &env, &quiet, &go)
            .unwrap();
        // a.log, b.log and build: three, and not `.env`.
        assert_eq!(left_out, 3);
        attempt.move_config(&config_paths()).unwrap();
        assert_eq!(fs::read_dir(inside(&temp, CONFIG)).unwrap().count(), 1);
        assert!(!inside(&temp, "repo").join("CLAUDE.md").exists());
        // The denied place stands in the copy as an empty file.
        assert_eq!(fs::read(inside(&temp, "repo").join(".env")).unwrap(), b"");
    }

    /// Section 5, with git itself: the copy works, also with a submodule and SHA-256, and what
    /// cannot be carried is refused without a way out to the repository around it.
    #[test]
    fn git_works_in_the_copy_and_refuses_what_is_not_carried() {
        let temp = Temp::new();
        for (name, format) in [("lib", "sha1"), ("top", "sha1"), ("long", "sha256")] {
            temp.dir(name);
            let format = format!("--object-format={format}");
            run_git(&temp, name, &["init", "-q", &format]);
            temp.file(&format!("{name}/f"), name);
            run_git(&temp, name, &["add", "f"]);
            run_git(&temp, name, &["commit", "-qm", "one"]);
        }
        let lib = temp.path("lib").into_os_string().into_string().unwrap();
        let allow = "protocol.file.allow=always";
        run_git(
            &temp,
            "top",
            &["-c", allow, "submodule", "add", "-q", &lib, "lib"],
        );
        temp.file("top/.gitignore", ".env\n");
        temp.file("top/.env", "FAKE-TOKEN");
        run_git(&temp, "top", &["add", ".gitignore"]);
        run_git(&temp, "top", &["commit", "-qm", "two"]);
        let url = "https://user:FAKE-TOKEN@127.0.0.1:1/r.git";
        run_git(&temp, "top", &["remote", "add", "origin", url]);
        for (source, name) in [("top", "c-top"), ("long", "c-long")] {
            let attempt = Attempt::create(&temp.path("data/work"), name).unwrap();
            let env = home(&temp, "");
            attempt
                .copy_repo(
                    &temp.path(source),
                    None,
                    &Deny::default(),
                    &env,
                    &quiet,
                    &go,
                )
                .unwrap();
            let copy = format!("data/work/{name}/repo");
            assert_eq!(run_git(&temp, &copy, &["status", "--porcelain"]), "");
            run_git(&temp, &copy, &["log", "--oneline"]);
            temp.file(&format!("{copy}/new"), "");
            run_git(&temp, &copy, &["add", "new"]);
            run_git(&temp, &copy, &["commit", "-qm", "of the agent"]);
        }
        let copy = "data/work/c-top/repo";
        assert_eq!(
            run_git(&temp, &format!("{copy}/lib"), &["status", "--porcelain"]),
            ""
        );
        assert!(!temp.path(copy).join(".env").exists());

        // The same, with a storage that is not carried: at the top and nested.
        temp.dir("top/.git/modules/lib/reftable");
        let attempt = Attempt::create(&temp.path("data/work"), "c-refused").unwrap();
        let env = home(&temp, "");
        attempt
            .copy_repo(&temp.path("top"), None, &Deny::default(), &env, &quiet, &go)
            .unwrap();
        let copy = "data/work/c-refused/repo";
        let head = run_git(&temp, copy, &["rev-parse", "HEAD"]);
        let index = fs::read(temp.path(copy).join(".git/index")).unwrap();
        for args in [&["status"][..], &["log"], &["commit", "-am", "x"]] {
            let (done, said) = git(&temp, &format!("{copy}/lib"), args);
            assert!(!done, "{args:?}: {said}");
            assert!(said.contains("notcopiedbywbdaemon"), "{args:?}: {said}");
        }
        assert_eq!(run_git(&temp, copy, &["rev-parse", "HEAD"]), head);
        assert_eq!(fs::read(temp.path(copy).join(".git/index")).unwrap(), index);
    }
}
