//! The common walk of `workspace.rs` and `evidence.rs`: held descriptors, one component at a time,
//! no link followed (docs/specs/WB-010-tasks.md 10.7). Built in B-04.
//!
//! What stands below a held folder can be changed at any moment by a process of the agent. So a
//! name is only ever looked up below a descriptor, and what was opened is asked again what it is.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Component, Path};
use std::time::Instant;

use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, Stat};
use rustix::io::Errno;
use uuid::Uuid;

/// A folder. `NONBLOCK`: whatever else stands at the name is refused without a wait.
pub const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::NOCTTY)
    .union(OFlags::CLOEXEC);
/// A file that is read. `NONBLOCK`: a FIFO that took the place of the file opens at once.
pub const READ: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::NOCTTY)
    .union(OFlags::CLOEXEC);
/// A new file, never one that stands already.
pub const CREATE: OFlags = OFlags::WRONLY
    .union(OFlags::CREATE)
    .union(OFlags::EXCL)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// Most names that a deletion reads at a time; between two such rounds it looks at the clock. Few
/// in tests, so that they see more than one round.
pub const ROUND: usize = if cfg!(test) { 16 } else { 10_000 };

/// `st_dev`, which is signed on macOS.
#[allow(clippy::unnecessary_cast)]
pub fn device(stat: &Stat) -> u64 {
    stat.st_dev as u64
}

pub fn kind(stat: &Stat) -> FileType {
    FileType::from_raw_mode(stat.st_mode)
}

/// What stands at `name`; a link is not followed.
pub fn stat(dir: &OwnedFd, name: &OsStr) -> io::Result<Stat> {
    Ok(rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?)
}

/// The first `max` names in a folder, all read before any is touched.
pub fn names(dir: &OwnedFd, max: usize) -> io::Result<Vec<OsString>> {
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

/// Opens the folder `name` of `dir`: no link, and on the device `dev`.
pub fn open_dir(dir: &OwnedFd, name: &OsStr, dev: u64) -> io::Result<OwnedFd> {
    let folder = rustix::fs::openat(dir, name, DIRECTORY, Mode::empty())?;
    if device(&rustix::fs::fstat(&folder)?) != dev {
        return Err(io::Error::other("a folder on another device"));
    }
    Ok(folder)
}

/// Opens the folder at `path` below `root`, one component at a time. Two descriptors at most,
/// whatever the depth.
pub fn descend(root: &OwnedFd, path: &Path, dev: u64) -> io::Result<OwnedFd> {
    let mut folder = root.try_clone()?;
    for part in path.components() {
        let Component::Normal(name) = part else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        folder = open_dir(&folder, name, dev)?;
    }
    Ok(folder)
}

/// A new folder of mode 0700. It must not stand already.
pub fn make_dir(dir: &OwnedFd, name: &OsStr) -> io::Result<()> {
    Ok(rustix::fs::mkdirat(dir, name, Mode::RWXU)?)
}

/// A test changes the tree between two steps here; nothing in a normal build.
pub fn step(_name: &OsStr) {
    #[cfg(test)]
    hook::run(_name);
}

#[cfg(test)]
pub mod hook {
    use std::cell::RefCell;
    use std::ffi::OsStr;

    type Hook = Box<dyn FnMut(&OsStr)>;

    thread_local! {
        static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    /// Runs `hook` at every step of this thread, until the guard is dropped.
    pub fn set(hook: impl FnMut(&OsStr) + 'static) -> Guard {
        HOOK.with(|h| *h.borrow_mut() = Some(Box::new(hook)));
        Guard
    }

    pub struct Guard;

    impl Drop for Guard {
        fn drop(&mut self) {
            HOOK.with(|h| h.borrow_mut().take());
        }
    }

    pub fn run(name: &OsStr) {
        HOOK.with(|h| {
            if let Some(hook) = h.borrow_mut().as_mut() {
                hook(name);
            }
        });
    }
}

/// Gives the owner every right on the folder `name` of `dir`, which was `before`. Linux opens a
/// folder without any right with `O_PATH`, and changes the mode of what that descriptor holds.
#[cfg(target_os = "linux")]
fn restore(dir: &OwnedFd, name: &OsStr, before: &Stat) -> io::Result<()> {
    use std::os::fd::AsRawFd as _;

    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let held = rustix::fs::openat(dir, name, flags, Mode::empty())?;
    same_folder(&rustix::fs::fstat(&held)?, before)?;
    // `fchmod` refuses an `O_PATH` descriptor; this link of `/proc` is the descriptor itself.
    let own = format!("/proc/self/fd/{}", held.as_raw_fd());
    Ok(rustix::fs::chmod(own, Mode::RWXU)?)
}

/// macOS cannot open a folder without rights: one name below the held parent, no link followed.
/// The caller compares device and inode afterwards.
#[cfg(not(target_os = "linux"))]
fn restore(dir: &OwnedFd, name: &OsStr, _before: &Stat) -> io::Result<()> {
    Ok(rustix::fs::chmodat(
        dir,
        name,
        Mode::RWXU,
        AtFlags::SYMLINK_NOFOLLOW,
    )?)
}

fn same_folder(now: &Stat, before: &Stat) -> io::Result<()> {
    if (device(now), now.st_ino) != (device(before), before.st_ino) {
        return Err(io::Error::other("a folder was swapped"));
    }
    Ok(())
}

/// Opens a folder that is about to be emptied, after giving the owner back what is missing.
pub fn open_to_delete(dir: &OwnedFd, name: &OsStr, dev: u64) -> io::Result<OwnedFd> {
    let before = stat(dir, name)?;
    if kind(&before) != FileType::Directory || device(&before) != dev {
        return Err(io::Error::other("no folder of this device"));
    }
    step(name);
    if !Mode::from_raw_mode(before.st_mode).contains(Mode::RWXU) {
        restore(dir, name, &before)?;
    }
    let folder = open_dir(dir, name, dev)?;
    same_folder(&rustix::fs::fstat(&folder)?, &before)?;
    Ok(folder)
}

/// Removes `name` of `dir` if it is no folder; `false` for a folder.
fn unlink_unless_folder(dir: &OwnedFd, name: &OsStr) -> io::Result<bool> {
    let removed = stat(dir, name).and_then(|s| {
        if kind(&s) == FileType::Directory {
            return Ok(false);
        }
        rustix::fs::unlinkat(dir, name, AtFlags::empty())?;
        Ok(true)
    });
    match removed {
        // Gone is what was wanted.
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
        other => other,
    }
}

fn remove_folder(dir: &OwnedFd, name: &OsStr) -> io::Result<()> {
    match rustix::fs::unlinkat(dir, name, AtFlags::REMOVEDIR) {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// A process that still lives can add entries without end.
fn in_time(until: Instant) -> io::Result<()> {
    if Instant::now() > until {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(())
}

/// Removes the entry `name` of `dir`, whatever it is and however deep, with the same few
/// descriptors: the folders inside each folder move up into `name` before that folder goes. After
/// an error what is left stays, and another call goes on.
pub fn remove(dir: &OwnedFd, name: &OsStr, dev: u64, until: Instant) -> io::Result<()> {
    if unlink_unless_folder(dir, name)? {
        return Ok(());
    }
    let top = open_to_delete(dir, name, dev)?;
    // ponytail: a round that fails ends the call, so when the first `ROUND` names of a folder (here
    // and in `flatten`) cannot be deleted, no pass reaches the rest. Read on past what failed if
    // such a folder is ever seen.
    loop {
        let entries = names(&top, ROUND)?;
        if entries.is_empty() {
            break;
        }
        // One entry that cannot go does not keep the others.
        let mut failed = None;
        for entry in entries {
            in_time(until)?;
            if let Err(e) = flatten(&top, &entry, dev, until) {
                failed.get_or_insert(e);
            }
        }
        if let Some(e) = failed {
            return Err(e);
        }
    }
    remove_folder(dir, name)
}

/// Removes `entry` of `top`. The folders in it are not entered: they move to `top`. One that
/// fails does not keep the others; the first error is returned at the end.
fn flatten(top: &OwnedFd, entry: &OsStr, dev: u64, until: Instant) -> io::Result<()> {
    if unlink_unless_folder(top, entry)? {
        return Ok(());
    }
    let folder = open_to_delete(top, entry, dev)?;
    let found = names(&folder, ROUND)?;
    let more = found.len() == ROUND;
    let mut failed = None;
    for name in found {
        in_time(until)?;
        if let Err(e) = lift(&folder, &name, top, dev) {
            failed.get_or_insert(e);
        }
    }
    match failed {
        Some(e) => Err(e),
        // The folder is still in `top`: the next round goes on with it.
        None if more => Ok(()),
        None => remove_folder(top, entry),
    }
}

/// Takes `name` out of `folder`: a folder moves to `top`, anything else is removed.
fn lift(folder: &OwnedFd, name: &OsStr, top: &OwnedFd, dev: u64) -> io::Result<()> {
    if unlink_unless_folder(folder, name)? {
        return Ok(());
    }
    // Moving a folder to another parent writes into it: its rights come first.
    drop(open_to_delete(folder, name, dev)?);
    let new = Uuid::now_v7().to_string();
    Ok(rustix::fs::renameat(folder, name, top, new)?)
}

#[cfg(test)]
pub mod testing {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};
    use std::{fs, os::fd::OwnedFd};

    use rustix::fs::Mode;

    use super::{DIRECTORY, device, names, remove};
    use crate::identity::testing::TempDir;

    /// A temporary folder that goes away also when a test took rights inside it. Whatever a test
    /// links to lies inside it.
    pub struct Temp(TempDir);

    impl Temp {
        pub fn new() -> Temp {
            Temp(TempDir::new())
        }

        pub fn path(&self, name: &str) -> PathBuf {
            self.0.path().join(name)
        }

        /// A file with its folders.
        pub fn file(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
            let path = self.path(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, content).unwrap();
            path
        }

        pub fn dir(&self, name: &str) -> PathBuf {
            let path = self.path(name);
            fs::create_dir_all(&path).unwrap();
            path
        }

        pub fn open(&self) -> (OwnedFd, u64) {
            let fd = rustix::fs::open(self.0.path(), DIRECTORY, Mode::empty()).unwrap();
            let dev = device(&rustix::fs::fstat(&fd).unwrap());
            (fd, dev)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let (fd, dev) = self.open();
            for name in names(&fd, usize::MAX).unwrap_or_default() {
                let _ = remove(&fd, &name, dev, far());
            }
        }
    }

    pub fn far() -> Instant {
        Instant::now() + Duration::from_secs(120)
    }

    pub fn chmod(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    pub fn mode(path: &Path) -> u32 {
        fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
    }

    /// Everything below `root`, links not followed: `name/` folders, `name@` links, sorted.
    pub fn tree(root: &Path) -> Vec<String> {
        let mut found = Vec::new();
        let mut folders = vec![String::new()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(root.join(&folder)).unwrap() {
                let entry = entry.unwrap();
                let name = format!("{folder}{}", entry.file_name().to_str().unwrap());
                let kind = entry.file_type().unwrap();
                if kind.is_dir() {
                    folders.push(format!("{name}/"));
                    found.push(format!("{name}/"));
                } else if kind.is_symlink() {
                    found.push(format!("{name}@"));
                } else {
                    found.push(name);
                }
            }
        }
        found.sort();
        found
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::time::{Duration, Instant};

    use super::testing::{Temp, chmod, far, mode, tree};
    use super::*;

    fn gone(temp: &Temp, name: &str) -> io::Result<()> {
        let (root, dev) = temp.open();
        remove(&root, OsStr::new(name), dev, far())
    }

    #[test]
    fn five_thousand_nested_folders_go_with_a_few_descriptors() {
        let temp = Temp::new();
        // Built from the inside out: the kernel walks a deep path at every step of the other way.
        temp.file("d/f", "");
        for _ in 0..5000 {
            temp.file("new/f", "");
            fs::rename(temp.path("d"), temp.path("new/d")).unwrap();
            fs::rename(temp.path("new"), temp.path("d")).unwrap();
        }
        // One descriptor per level would show here as thousands.
        let most = std::rc::Rc::new(std::cell::Cell::new(0));
        let seen = most.clone();
        let mut steps = 0u32;
        let _hook = hook::set(move |_| {
            steps += 1;
            if steps.is_multiple_of(100) {
                seen.set(seen.get().max(fs::read_dir("/dev/fd").unwrap().count()));
            }
        });
        gone(&temp, "d").unwrap();
        assert!(tree(&temp.path("")).is_empty());
        assert!((1..1000).contains(&most.get()), "{}", most.get());
    }

    #[test]
    fn folders_without_rights_go_too() {
        let temp = Temp::new();
        temp.file("t/a/b/f", "");
        temp.file("t/c/f", "");
        temp.file("t/d/f", "");
        for (path, rights) in [("t/a/b", 0), ("t/a", 0), ("t/c", 0o500), ("t/d", 0o600)] {
            chmod(&temp.path(path), rights);
        }
        chmod(&temp.path("t"), 0o500);
        gone(&temp, "t").unwrap();
        assert!(tree(&temp.path("")).is_empty());
    }

    #[test]
    fn links_are_removed_and_never_followed() {
        let temp = Temp::new();
        temp.file("outside/f", "kept");
        temp.dir("t/sub");
        symlink(temp.path("outside"), temp.path("t/folder")).unwrap();
        symlink(temp.path("outside/f"), temp.path("t/sub/file")).unwrap();
        symlink(temp.path("nothing"), temp.path("t/sub/broken")).unwrap();
        symlink(temp.path("outside"), temp.path("top")).unwrap();
        gone(&temp, "t").unwrap();
        gone(&temp, "top").unwrap();
        gone(&temp, "never-there").unwrap();
        assert_eq!(tree(&temp.path("")), ["outside/", "outside/f"]);
    }

    /// Replaces `t/victim` with what `put` makes, between the look at it and the opening of it.
    fn swap(temp: &Temp, put: impl Fn(&Path) + 'static) -> hook::Guard {
        // Beside it: moving a folder without rights to another parent is refused.
        let (victim, away) = (temp.path("t/victim"), temp.path("t/away"));
        let mut done = false;
        hook::set(move |name| {
            if name == "victim" && !done {
                done = true;
                fs::rename(&victim, &away).unwrap();
                put(&victim);
            }
        })
    }

    #[test]
    fn a_folder_swapped_for_a_link_while_its_rights_are_restored_is_not_followed() {
        let temp = Temp::new();
        temp.file("outside/f", "kept");
        temp.dir("t/victim");
        chmod(&temp.path("t/victim"), 0o100);
        chmod(&temp.path("outside"), 0o500);
        let outside = temp.path("outside");
        let hook = swap(&temp, move |victim| symlink(&outside, victim).unwrap());
        assert!(gone(&temp, "t").is_err());
        assert_eq!(mode(&temp.path("outside")), 0o500);
        assert!(temp.path("outside/f").exists());
        drop(hook);
        // The next try meets the link and removes it.
        gone(&temp, "t").unwrap();
        assert!(temp.path("outside/f").exists() && !temp.path("t").exists());
    }

    #[test]
    fn a_folder_swapped_for_another_one_is_not_entered() {
        let temp = Temp::new();
        temp.file("other/keep", "");
        temp.dir("t/victim");
        chmod(&temp.path("t/victim"), 0);
        let other = temp.path("other");
        let hook = swap(&temp, move |victim| fs::rename(&other, victim).unwrap());
        let error = gone(&temp, "t").unwrap_err();
        assert_eq!(error.to_string(), "a folder was swapped");
        assert!(temp.path("t/victim/keep").exists());
        drop(hook);
        gone(&temp, "t").unwrap();
        assert!(!temp.path("t").exists());
    }

    #[test]
    fn an_entry_that_cannot_go_does_not_keep_the_others() {
        let temp = Temp::new();
        temp.dir("t/victim");
        for name in ["t/a", "t/b/f", "t/y/f", "t/z"] {
            temp.file(name, "");
        }
        let _hook = swap(&temp, |victim| fs::create_dir(victim).unwrap());
        assert!(gone(&temp, "t").is_err());
        assert_eq!(tree(&temp.path("t")), ["away/", "victim/"]);
    }

    #[test]
    fn a_deletion_that_takes_too_long_ends_and_the_next_one_goes_on() {
        let temp = Temp::new();
        temp.file("t/a/f", "");
        let (root, dev) = temp.open();
        let past = Instant::now() - Duration::from_secs(1);
        let error = remove(&root, OsStr::new("t"), dev, past).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(temp.path("t/a/f").exists());
        remove(&root, OsStr::new("t"), dev, far()).unwrap();
        assert!(!temp.path("t").exists());
    }

    #[test]
    fn more_entries_than_one_round_reads_go_too() {
        let temp = Temp::new();
        for i in 0..3 * ROUND {
            temp.file(&format!("t/f{i}"), "");
            temp.file(&format!("t/sub/f{i}"), "");
            temp.file(&format!("t/sub/d{i}/f"), "");
        }
        let (root, dev) = temp.open();
        let folder = open_dir(&root, OsStr::new("t"), dev).unwrap();
        assert_eq!(names(&folder, 3).unwrap().len(), 3);
        gone(&temp, "t").unwrap();
        assert!(tree(&temp.path("")).is_empty());
    }

    #[test]
    fn a_name_that_cannot_move_does_not_keep_the_others_of_its_folder() {
        let temp = Temp::new();
        for name in ["t/a/x/f", "t/a/y/f", "t/a/z/f", "t/a/file"] {
            temp.file(name, "");
        }
        // The one that comes first is swapped, whatever order the names come in.
        let first = std::rc::Rc::new(std::cell::RefCell::new(None));
        let (seen, folder) = (first.clone(), temp.path("t/a"));
        let _hook = hook::set(move |name| {
            let mut first = seen.borrow_mut();
            if first.is_none() && ["x", "y", "z"].iter().any(|n| name == *n) {
                fs::rename(folder.join(name), folder.join("away")).unwrap();
                fs::create_dir(folder.join(name)).unwrap();
                *first = Some(name.to_str().unwrap().to_owned());
            }
        });
        assert!(gone(&temp, "t").is_err());
        let failed = first.borrow().clone().unwrap();
        let mut left = ["away/".to_owned(), format!("{failed}/")];
        left.sort();
        let found: Vec<String> = tree(&temp.path("t/a"))
            .into_iter()
            .filter(|n| !n.starts_with("away/") || n == "away/")
            .collect();
        assert_eq!(found, left);
    }

    #[test]
    fn a_folder_of_another_device_is_neither_entered_nor_deleted() {
        let temp = Temp::new();
        temp.file("t/sub/f", "");
        let (root, dev) = temp.open();
        let other = dev.wrapping_add(1);
        // Without the right to write: it must not be given one.
        chmod(&temp.path("t"), 0o500);
        assert!(open_dir(&root, OsStr::new("t"), other).is_err());
        assert!(descend(&root, Path::new("t/sub"), other).is_err());
        assert!(remove(&root, OsStr::new("t"), other, far()).is_err());
        assert_eq!(mode(&temp.path("t")), 0o500);
        assert!(temp.path("t/sub/f").exists());
        assert!(descend(&root, Path::new("t/.."), dev).is_err());
    }
}
