//! `filesystem.deny` and `filesystem.readOnly` as far as the daemon enforces them
//! (docs/specs/WB-010-tasks-c.md 3.1 and 3.3): the bounds and refusals of admission, the set of
//! denied files, and the looks of step 3 of 1.1. The translation of an entry to its places is the
//! launcher's (C-03); what it gives comes in as `sandbox::Places`.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::io;
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};

use uuid::Uuid;
use wb_domain::policy::Filesystem;

use crate::workspace::{Inode, second_name};

const ENTRIES_DENY: usize = 256;
const ENTRIES_READ_ONLY: usize = 64;
const TEXT_MAX: usize = 64 * 1024;
/// Most names that the set, and the walk of the `readOnly` entries, look at.
const NAMES_MAX: u64 = 1_000_000;
/// Most single mounts in the folders of our own, next to the denied places.
const MOUNTS_MAX: u64 = 10_000;

/// The bounds of admission. `Err` names the field.
pub fn bounds(filesystem: &Filesystem) -> Result<(), &'static str> {
    if filesystem.deny.len() > ENTRIES_DENY {
        return Err("filesystem.deny");
    }
    if filesystem.read_only.len() > ENTRIES_READ_ONLY {
        return Err("filesystem.readOnly");
    }
    let text = filesystem.deny.iter().chain(&filesystem.read_only);
    if text.map(String::len).sum::<usize>() > TEXT_MAX {
        return Err("filesystem.deny");
    }
    Ok(())
}

/// The `readOnly` entries as they are walked and mounted: each exists, is reached without a link
/// and is no system path, and an entry below another one is dropped. `None`: one of them is not so.
pub fn read_only(entries: &[String]) -> Option<Vec<PathBuf>> {
    read_only_but(entries, &crate::sandbox::RESERVED)
}

fn read_only_but(entries: &[String], system: &[&str]) -> Option<Vec<PathBuf>> {
    let mut paths = Vec::with_capacity(entries.len());
    for entry in entries {
        // `a//b`, `a/./b` and `a/b/` pass a comparison by parts, and the launcher takes none of
        // them.
        let path: PathBuf = Path::new(entry).components().collect();
        let path = path.as_path();
        let at_above_or_below = |s: &&str| path.starts_with(s) || Path::new(s).starts_with(path);
        if !stands(path) || system.iter().any(at_above_or_below) {
            return None;
        }
        paths.push(path.to_owned());
    }
    paths.sort();
    // Sorted by components: what holds an entry comes before it.
    paths.dedup_by(|entry, kept| entry.starts_with(kept));
    Some(paths)
}

/// Absolute, exists, and no part of it is a link.
fn stands(path: &Path) -> bool {
    path.is_absolute() && fs::canonicalize(path).is_ok_and(|resolved| resolved == path)
}

fn inode(meta: &fs::Metadata) -> Inode {
    (meta.dev(), meta.ino())
}

/// One name more against the limit.
fn count(names: &mut u64, max: u64) -> io::Result<()> {
    *names += 1;
    if *names > max {
        return Err(io::Error::other(
            "too many names below a path of the policy",
        ));
    }
    Ok(())
}

fn gone(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// Device and inode of the target of every entry that exists, also of an entry without a place,
/// and of everything inside a denied folder, also on other devices (3.3).
pub fn denied_files(hosts: &[PathBuf], execution: Uuid) -> io::Result<HashSet<Inode>> {
    let (files, closed) = denied_files_up_to(hosts, NAMES_MAX)?;
    if closed > 0 {
        log!(
            "execution={execution}: {closed} denied entries cannot be looked at: \
             second names of these are not found"
        );
    }
    Ok(files)
}

/// `None`: nothing is there, or the daemon may not look, which `closed` then says. The worker runs
/// as this user and cannot reach such a path either. An entry with a place inside never gets here
/// like that: admission refuses it.
fn reached<T>(found: io::Result<T>, closed: &mut bool) -> io::Result<Option<T>> {
    match found {
        Ok(found) => Ok(Some(found)),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            *closed = true;
            Ok(None)
        }
        Err(e) if gone(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

// ponytail: by path, not by held descriptors. A folder that a host program swaps for a link during
// this look adds files to the set, which only refuses more.
/// The second value counts the entries of which something is out of reach.
fn denied_files_up_to(hosts: &[PathBuf], max: u64) -> io::Result<(HashSet<Inode>, usize)> {
    let (mut files, mut names, mut entries_closed) = (HashSet::new(), 0, 0);
    for host in hosts {
        let mut closed = false;
        let mut folders = Vec::new();
        if let Some(target) = reached(fs::metadata(host), &mut closed)? {
            count(&mut names, max)?;
            files.insert(inode(&target));
            if target.is_dir() {
                folders.push(host.clone());
            }
        }
        while let Some(folder) = folders.pop() {
            // Known limit: a folder that cannot be listed is in the set, what is in it is not.
            let Some(listed) = reached(fs::read_dir(&folder), &mut closed)? else {
                continue;
            };
            for found in listed {
                let path = found?.path();
                let Some(meta) = reached(fs::symlink_metadata(&path), &mut closed)? else {
                    continue;
                };
                count(&mut names, max)?;
                files.insert(inode(&meta));
                if meta.is_dir() {
                    folders.push(path);
                }
            }
        }
        entries_closed += usize::from(closed);
    }
    Ok((files, entries_closed))
}

// ponytail: the walk does not ask for a stop of the daemon; over 1,000,000 names it takes seconds,
// and the wait for the workers is 60 s.
/// The walk of the `readOnly` entries (3.1 and 3.3). It refuses a socket or a FIFO, another name of
/// a denied file, the repository `repo` met at any path, too many names, and too many single mounts
/// next to the denied places.
pub fn walk(
    read_only: &[PathBuf],
    repo: &Path,
    places: &BTreeSet<PathBuf>,
    files: &HashSet<Inode>,
) -> io::Result<()> {
    walk_up_to(read_only, repo, places, files, (NAMES_MAX, MOUNTS_MAX))
}

fn walk_up_to(
    read_only: &[PathBuf],
    repo: &Path,
    places: &BTreeSet<PathBuf>,
    files: &HashSet<Inode>,
    (names_max, mounts_max): (u64, u64),
) -> io::Result<()> {
    if read_only.is_empty() {
        return Ok(());
    }
    let repo_is = inode(&fs::metadata(repo)?);
    // The folders that the launcher makes of its own: those on the way to a place.
    let ours: BTreeSet<&Path> = places
        .iter()
        .flat_map(|place| place.ancestors().skip(1))
        .collect();
    let (mut names, mut mounts) = (0, 0);
    for entry in read_only {
        let mut waiting = vec![entry.clone()];
        while let Some(path) = waiting.pop() {
            // Denied: not mounted, so nothing below it counts.
            if places.contains(&path) {
                continue;
            }
            // The folder is in use: what is gone when its turn comes is left out.
            let meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(e) if gone(&e) => continue,
                Err(e) => return Err(e),
            };
            let kind = meta.file_type();
            if kind.is_socket() || kind.is_fifo() {
                return Err(io::Error::other(
                    "a socket or a FIFO below a readOnly entry",
                ));
            }
            if !(kind.is_file() || kind.is_dir()) {
                continue;
            }
            if files.contains(&inode(&meta)) {
                return Err(second_name());
            }
            // Also at its own path: admission refuses that, and this stays behind it (WB-010
            // tasks-ignored-files, rule 5).
            if kind.is_dir() && inode(&meta) == repo_is {
                return Err(io::Error::other("the repository below a readOnly entry"));
            }
            let beside = path != *entry
                && path.parent().is_some_and(|parent| ours.contains(parent))
                && !ours.contains(path.as_path());
            if beside {
                mounts += 1;
                if mounts > mounts_max {
                    return Err(io::Error::other(
                        "too many mounts next to the denied places",
                    ));
                }
            }
            if !kind.is_dir() {
                continue;
            }
            let listed = match fs::read_dir(&path) {
                Ok(listed) => listed,
                // The agent has the same rights as this user.
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied || gone(&e) => continue,
                Err(e) => return Err(e),
            };
            for found in listed {
                count(&mut names, names_max)?;
                waiting.push(found?.path());
            }
        }
    }
    Ok(())
}

/// Step 3 of 1.1: each place exists below `root` with the type that it has in the source, and no
/// part of its path below `root` is a link. An absolute place stands for itself.
pub fn places_stand(root: &Path, source: &Path, places: &BTreeSet<PathBuf>) -> io::Result<()> {
    for place in places {
        let mut path = root.to_owned();
        let mut meta = None;
        for part in place.components() {
            path.push(part);
            let found = fs::symlink_metadata(&path)?;
            if found.is_symlink() {
                return Err(io::Error::other("a denied place lies behind a link"));
            }
            meta = Some(found);
        }
        let wanted = fs::symlink_metadata(source.join(place))?.file_type();
        let same = meta.is_some_and(|found| {
            found.is_dir() == wanted.is_dir() && found.is_file() == wanted.is_file()
        });
        if !same {
            return Err(io::Error::other("a denied place has another type"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    use std::os::unix::net::UnixListener;
    use std::process::Command;

    use wb_domain::policy::{RepoAgentConfig, WorkspaceAccess};

    use super::*;
    use crate::identity::testing::TempDir;
    use crate::workspace::is_second_name;

    /// A resolved folder: the temporary folder of macOS lies behind a link.
    fn folder() -> (TempDir, PathBuf) {
        let tmp = TempDir::new();
        let root = tmp.path().canonicalize().unwrap();
        (tmp, root)
    }

    fn make(root: &Path, files: &[&str]) {
        for file in files {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
    }

    fn set<const N: usize>(root: &Path, names: [&str; N]) -> BTreeSet<PathBuf> {
        names.iter().map(|n| root.join(n)).collect()
    }

    fn text(root: &Path, name: &str) -> String {
        root.join(name).to_str().unwrap().to_owned()
    }

    #[test]
    fn the_launcher_takes_every_spelling_that_admission_takes() {
        // Not a temporary folder: on Linux that lies below `/tmp`, which no entry may touch.
        let program = std::env::current_exe().unwrap().canonicalize().unwrap();
        let root = program.parent().unwrap();
        let root = root.join(format!("wb-spellings-{}", std::process::id()));
        make(&root, &["repo/secret", "ref/secret"]);
        let repo = root.join("repo");
        let base = root.to_str().unwrap();
        for spelling in ["ref/", "/ref", "./ref"].map(|tail| format!("{base}/{tail}")) {
            let deny = [
                format!("{spelling}/secret"),
                "/work/repo/./secret".to_owned(),
            ];
            let read_only = read_only(std::slice::from_ref(&spelling)).expect(&spelling);
            let look = crate::sandbox::look;
            let places = crate::sandbox::translate(&deny, &repo, &read_only, &[], &look);
            let launch = crate::sandbox::Launch {
                dir: root.join("data/work/a"),
                read_only,
                denied: places.expect(&spelling).inside(),
                ..Default::default()
            };
            let got = crate::sandbox::check(&launch, &program);
            assert_eq!(got, Ok(()), "{spelling}");
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_lists_of_a_policy_are_bounded() {
        let filesystem = |deny: Vec<String>, read_only: Vec<String>| {
            let filesystem = Filesystem {
                workspace: WorkspaceAccess::Rw,
                read_only,
                deny,
                repo_agent_config: RepoAgentConfig::Ignore,
            };
            bounds(&filesystem)
        };
        let of = |n: usize| vec!["/a".to_owned(); n];
        assert_eq!(filesystem(of(256), of(64)), Ok(()));
        assert_eq!(filesystem(of(257), of(0)), Err("filesystem.deny"));
        assert_eq!(filesystem(of(0), of(65)), Err("filesystem.readOnly"));
        let long = "a".repeat(32 * 1024);
        assert_eq!(filesystem(vec![long.clone()], vec![long.clone()]), Ok(()));
        let longer = vec![long.clone(), "a".to_owned()];
        assert_eq!(filesystem(longer, vec![long]), Err("filesystem.deny"));
    }

    #[test]
    fn a_read_only_entry_stands_and_is_no_system_path() {
        let (_tmp, root) = folder();
        make(&root, &["a/b/file", "a-c/file"]);
        symlink(root.join("a"), root.join("link")).unwrap();
        // The temporary folder of Linux lies below `/tmp`, so the list is given here.
        let of = |entries: &[&str]| {
            let entries: Vec<String> = entries.iter().map(|e| text(&root, e)).collect();
            read_only_but(&entries, &[root.join("sys/x").to_str().unwrap()])
        };
        assert_eq!(
            of(&["a-c", "a/b", "a", "a/b/file"]),
            Some(vec![root.join("a"), root.join("a-c")])
        );
        for entry in ["missing", "link", "link/b"] {
            assert_eq!(of(&[entry]), None, "{entry}");
        }
        assert_eq!(read_only_but(&["a".to_owned()], &[]), None);
        // At, above and below a system path.
        make(&root, &["sys/x/y/file", "sys/x2/file"]);
        for entry in ["sys/x", "sys", "sys/x/y"] {
            assert_eq!(of(&[entry]), None, "{entry}");
        }
        assert!(of(&["sys/x2"]).is_some());
        for system in ["/", "/etc", "/usr/share", "/proc"] {
            assert_eq!(read_only(&[system.to_owned()]), None, "{system}");
        }
    }

    #[test]
    fn the_set_holds_the_targets_and_all_that_is_inside_a_denied_folder() {
        let (_tmp, root) = folder();
        make(&root, &["file", "dir/a/b", "outside"]);
        symlink(root.join("file"), root.join("to-file")).unwrap();
        symlink(root.join("outside"), root.join("dir/out")).unwrap();
        let of = |name: &str| inode(&fs::symlink_metadata(root.join(name)).unwrap());
        let hosts = [
            root.join("to-file"),
            root.join("dir"),
            root.join("missing"),
            root.join("file/below-a-file"),
        ];
        let files = denied_files(&hosts, Uuid::nil()).unwrap();
        for name in ["file", "dir", "dir/a", "dir/a/b", "dir/out"] {
            assert!(files.contains(&of(name)), "{name}");
        }
        // A link inside a denied folder is not followed.
        assert!(!files.contains(&of("outside")));
        assert_eq!(files.len(), 5);
        // Two targets, and `a`, `b` and the link below `dir`.
        assert!(denied_files_up_to(&hosts, 5).is_ok());
        assert!(denied_files_up_to(&hosts, 4).is_err());
    }

    #[test]
    fn a_denied_folder_that_cannot_be_listed_is_in_the_set_itself() {
        let (_tmp, root) = folder();
        make(&root, &["dir/a"]);
        let dir = root.join("dir");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();
        let files = denied_files(std::slice::from_ref(&dir), Uuid::nil()).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        // Root lists it all the same.
        assert!((1..=2).contains(&files.len()), "{files:?}");
    }

    #[test]
    fn what_the_daemon_may_not_enter_fails_no_start_and_is_counted() {
        let (_tmp, root) = folder();
        make(&root, &["closed/.ssh/key", "listed/a", "open/key"]);
        let set_mode = |name: &str, mode| {
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(mode)).unwrap();
        };
        // Not to be entered at all, and to be listed but not entered.
        set_mode("closed", 0o000);
        set_mode("listed", 0o400);

        let hosts = ["closed/.ssh", "listed", "open", "missing"].map(|h| root.join(h));
        let got = denied_files_up_to(&hosts, NAMES_MAX);

        set_mode("closed", 0o700);
        set_mode("listed", 0o700);
        let (files, closed) = got.unwrap();
        // Root enters all of them.
        if !rustix::process::geteuid().is_root() {
            // `listed` itself, and `open` with its file.
            assert_eq!((closed, files.len()), (2, 3));
        }
    }

    #[test]
    fn the_walk_refuses_a_second_name_and_accepts_the_place_itself() {
        let (_tmp, root) = folder();
        make(
            &root,
            &["repo/x", "ro/secret", "ro/sub/plain", "denied/inner"],
        );
        let repo = root.join("repo");
        let read_only = [root.join("ro")];
        let walked = |places: &BTreeSet<PathBuf>, hosts: &[&str]| {
            let hosts: Vec<PathBuf> = hosts.iter().map(|h| root.join(h)).collect();
            let files = denied_files(&hosts, Uuid::nil()).unwrap();
            walk(&read_only, &repo, places, &files)
        };
        // At its place, and inside a denied folder.
        walked(&set(&root, ["ro/secret"]), &["ro/secret"]).unwrap();
        walked(&set(&root, ["ro/sub"]), &["ro/sub"]).unwrap();
        // A hard link to a denied file, and one into a denied folder.
        fs::hard_link(root.join("ro/secret"), root.join("ro/sub/second")).unwrap();
        let hit = walked(&set(&root, ["ro/secret"]), &["ro/secret"]).unwrap_err();
        assert!(is_second_name(&hit), "{hit}");
        fs::remove_file(root.join("ro/sub/second")).unwrap();
        fs::hard_link(root.join("denied/inner"), root.join("ro/sub/second")).unwrap();
        let hit = walked(&BTreeSet::new(), &["denied"]).unwrap_err();
        assert!(is_second_name(&hit), "{hit}");
        // An entry without a place, whose file is also here.
        walked(&BTreeSet::new(), &["repo/x"]).unwrap();
        fs::hard_link(root.join("repo/x"), root.join("ro/x")).unwrap();
        assert!(walked(&BTreeSet::new(), &["repo/x"]).is_err());
    }

    #[test]
    fn the_walk_refuses_the_repository_at_any_path() {
        let (_tmp, root) = folder();
        make(&root, &["all/repo/x", "all/other", "apart/x"]);
        let all = [root.join("all")];
        let none = (BTreeSet::new(), HashSet::new());
        // Control: a repository that no entry holds.
        walk(&all, &root.join("apart"), &none.0, &none.1).unwrap();
        // Its own path, and a name that the walk does not take.
        symlink(root.join("all/repo"), root.join("repo")).unwrap();
        for repo in ["all/repo", "repo"] {
            let refused = walk(&all, &root.join(repo), &none.0, &none.1);
            let why = refused.unwrap_err().to_string();
            assert_eq!(why, "the repository below a readOnly entry", "{repo}");
        }
    }

    #[test]
    fn the_walk_refuses_a_socket_and_a_fifo_and_too_much() {
        let (_tmp, root) = folder();
        make(
            &root,
            &["repo/x", "ro/sub/a", "ro/sub/b", "ro/sub/secret", "ro/top"],
        );
        let repo = root.join("repo");
        let read_only = [root.join("ro")];
        let none = HashSet::new();
        let walked = |places: &BTreeSet<PathBuf>, names, mounts| {
            walk_up_to(&read_only, &repo, places, &none, (names, mounts))
        };
        // Below `ro`: `sub`, `top` and three in `sub`.
        walked(&BTreeSet::new(), 5, 0).unwrap();
        assert!(walked(&BTreeSet::new(), 4, 0).is_err());
        // Next to the place: `top` in `ro`, `a` and `b` in `sub`.
        let places = set(&root, ["ro/sub/secret"]);
        walked(&places, 5, 3).unwrap();
        assert!(walked(&places, 5, 2).is_err());

        let fifo = root.join("ro/sub/fifo");
        assert!(
            Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        assert!(walked(&BTreeSet::new(), 100, 100).is_err());
        // Denied: not mounted, so not looked at.
        walked(&BTreeSet::from([fifo.clone()]), 100, 100).unwrap();
        fs::remove_file(fifo).unwrap();
        // The path of a socket is short on macOS: bound next to the test and moved in.
        let short = TempDir::new();
        let socket = short.path().join("s");
        let _listener = UnixListener::bind(&socket).unwrap();
        fs::rename(socket, root.join("ro/sub/socket")).unwrap();
        assert!(walked(&BTreeSet::new(), 100, 100).is_err());
    }

    #[test]
    fn a_place_stands_with_its_type_and_without_a_link() {
        let (_tmp, root) = folder();
        make(&root, &["source/a/file", "copy/a/file"]);
        let (source, copy) = (root.join("source"), root.join("copy"));
        let stand = |name: &str| places_stand(&copy, &source, &BTreeSet::from([name.into()]));
        stand("a/file").unwrap();
        stand("a").unwrap();
        // Gone from the copy, another type, a link, a link on the way.
        fs::write(source.join("new"), "x").unwrap();
        assert!(stand("new").is_err());
        fs::create_dir(copy.join("new")).unwrap();
        assert!(stand("new").is_err());
        fs::remove_dir(copy.join("new")).unwrap();
        symlink(copy.join("a/file"), copy.join("new")).unwrap();
        assert!(stand("new").is_err());
        fs::rename(copy.join("a"), copy.join("b")).unwrap();
        symlink(copy.join("b"), copy.join("a")).unwrap();
        assert!(stand("a/file").is_err());
    }
}
