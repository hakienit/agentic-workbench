//! The folders of an attempt (docs/specs/WB-010-tasks.md 10.7). Built in B-04.

use std::collections::{BTreeSet, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, File};
use std::io::{self, Read as _, Write as _};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use rustix::fs::{AtFlags, FileType, Mode, OFlags};

use crate::failpoint::{self, Stop};
use crate::safe_fs::{self, CREATE, DIRECTORY, READ, device, kind, names, stat};
use crate::sandbox;

const REPO: &str = "repo";
const CONFIG: &str = "repo-agent-config";
const OUT: &str = "out";
const RUN: &str = "run";

/// Most entries of a repository, and most levels below its root.
const MAX_ENTRIES: u64 = 1_000_000;
const MAX_DEPTH: usize = 100;
/// The longest `delete` and `delete_run` take; what is left goes with a later `delete_leftover`.
const DELETE_LIMIT: Duration = Duration::from_secs(30);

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
    pub fn copy_repo(
        &self,
        source: &Path,
        held: Option<OwnedFd>,
        deny: &Deny,
        stopped: &dyn Fn() -> bool,
    ) -> io::Result<()> {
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
        copy_tree(&from, &to, deny, MAX_ENTRIES, MAX_DEPTH, stopped)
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

    /// `run/` only, for a stop.
    pub fn delete_run(&self) -> io::Result<()> {
        // The agent may have taken the write permission away.
        rustix::fs::fchmod(&self.dir, Mode::RWXU)?;
        failpoint::stop(Stop::Delete);
        let until = Instant::now() + DELETE_LIMIT;
        safe_fs::remove(&self.dir, OsStr::new(RUN), self.dev, until)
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
        let mut folder = root.try_clone()?;
        for part in file.parent().into_iter().flat_map(Path::iter) {
            match safe_fs::make_dir(&folder, part) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                _ => folder = safe_fs::open_dir(&folder, part, dev)?,
            }
        }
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

/// Copies what is below `from` into the empty folder `to`: files by content, links as links.
/// FIFOs, sockets, devices and folders of another device are left out.
fn copy_tree(
    from: &OwnedFd,
    to: &OwnedFd,
    deny: &Deny,
    mut entries: u64,
    depth: usize,
    stopped: &dyn Fn() -> bool,
) -> io::Result<()> {
    let from_dev = device(&rustix::fs::fstat(from)?);
    let to_dev = device(&rustix::fs::fstat(to)?);
    // Paths, not descriptors, wait their turn: the depth costs none.
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        // Listed as a folder; a test makes it something else before it is entered.
        safe_fs::step(folder.file_name().unwrap_or_default());
        // The source is in use: what is gone when its turn comes is left out.
        let listed = safe_fs::descend(from, &folder, from_dev).and_then(|source| {
            let max = usize::try_from(entries).unwrap_or(usize::MAX);
            // One name more than what is left tells that there are too many.
            let found = names(&source, max.saturating_add(1))?;
            Ok((source, found))
        });
        let Some((source, found_names)) = present(listed)? else {
            continue;
        };
        // On the folder that is open: the name may be another by now than it was in the listing.
        refuse_second_name(&rustix::fs::fstat(&source)?, deny)?;
        let target = safe_fs::descend(to, &folder, to_dev)?;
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
                match kind(&found) {
                    FileType::Directory => safe_fs::make_dir(&target, &name)?,
                    FileType::RegularFile => {
                        let mode = Mode::RUSR | Mode::WUSR;
                        drop(rustix::fs::openat(&target, &name, CREATE, mode)?);
                    }
                    _ => return Err(invalid("a denied place is no file and no folder")),
                }
                continue;
            }
            match kind(&found) {
                FileType::Directory if device(&found) == from_dev => {
                    safe_fs::make_dir(&target, &name)?;
                    folders.push(place);
                }
                FileType::Symlink => {
                    safe_fs::step(&name);
                    let link = rustix::fs::readlinkat(&source, &name, Vec::new());
                    if let Some(link) = present(link.map_err(io::Error::from))? {
                        rustix::fs::symlinkat(&link, &target, &name)?;
                    }
                }
                // Asked first, so that a FIFO or a device is never opened.
                FileType::RegularFile => copy_file(&source, &target, &name, deny, stopped)?,
                _ => {}
            }
        }
    }
    Ok(())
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
    use std::cell::RefCell;
    use std::os::unix::fs::symlink;
    use std::rc::Rc;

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
            .copy_repo(&temp.path("source"), None, &Deny::default(), &go)
            .unwrap();
        let repo = inside(&temp, "repo");
        assert_eq!(
            tree(&repo),
            [
                ".git/",
                ".git/config",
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
        let copy = |source: &Path| attempt.copy_repo(source, None, &Deny::default(), &go);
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
        // The second question is asked between two blocks.
        let asked = std::cell::Cell::new(0);
        let stopped = move || {
            asked.set(asked.get() + 1);
            asked.get() > 2
        };
        let error = attempt
            .copy_repo(&temp.path("source"), None, &Deny::default(), &stopped)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(fs::metadata(inside(&temp, "repo/f")).unwrap().len() < 200 * 1024);

        // Also asked between entries: no further file is made.
        fs::remove_file(inside(&temp, "repo/f")).unwrap();
        let error = attempt
            .copy_repo(&temp.path("source"), None, &Deny::default(), &|| true)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(tree(&inside(&temp, "repo")).is_empty());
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
            .copy_repo(&temp.path("source"), None, &Deny::default(), &go)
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
                .copy_repo(&temp.path("source"), None, &Deny::default(), &go)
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
                .copy_repo(&temp.path("source"), None, &Deny::default(), &go)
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
            .copy_repo(&source, None, &Deny::default(), &go)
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
            .copy_repo(&temp.path("source"), None, &Deny::default(), &go)
            .unwrap();
        assert_eq!(tree(&inside(&temp, "repo")), ["folder/"]);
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
        copy_tree(&from, &open("all"), &Deny::default(), 4, 3, &go).unwrap();
        let many = copy_tree(&from, &open("many"), &Deny::default(), 3, 3, &go).unwrap_err();
        assert_eq!(many.to_string(), "the repository holds too many entries");
        let deep = copy_tree(&from, &open("deep"), &Deny::default(), 4, 2, &go).unwrap_err();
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
            .copy_repo(&temp.path("source"), None, &Deny::default(), &go)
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
            .copy_repo(&temp.path("source"), None, &Deny::default(), &go)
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
    fn a_stop_deletes_run_only_and_the_end_deletes_run_first() {
        let temp = Temp::new();
        let attempt = attempt(&temp);
        temp.file("data/work/e-1/run/socket", "");
        temp.file("data/work/e-1/out/f", "");
        // The agent takes the rights of the folders above away.
        chmod(&inside(&temp, ""), 0o500);
        attempt.delete_run().unwrap();
        assert!(!inside(&temp, "run").exists() && inside(&temp, "out/f").exists());

        chmod(&inside(&temp, ""), 0o700);
        fs::create_dir(inside(&temp, "run")).unwrap();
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
            .copy_repo(&temp.path("source"), None, &deny, &|| false)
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
        let refused = attempt.copy_repo(&temp.path("source"), None, &deny, &|| false);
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
            let refused = attempt.copy_repo(&source, None, &deny(places), &|| false);
            let refused = refused.unwrap_err();
            assert!(is_second_name(&refused), "{denied}: {refused}");
            let repo = temp.path("data/work/e-1/repo");
            let second = if is_folder { "dir/inner" } else { "second" };
            assert!(!repo.join(second).exists(), "{denied}");
        }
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
        attempt.delete_run().unwrap();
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
            .copy_repo(&source, Some(held), &Deny::default(), &|| false)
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
            .copy_repo(&source, Some(held), &Deny::default(), &|| false)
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
            let refused =
                attempt(&temp).copy_repo(&innocent, Some(held), &Deny::default(), &|| false);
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
}
