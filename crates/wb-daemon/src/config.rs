//! `daemon.toml` (docs/specs/WB-010-tasks.md 10.8): two keys, and a small strict parser for them.
//! Anything that it does not understand ends the start with exit 2 and names the line. So does a
//! program that others can change: the daemon would run it as its own user.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Component, Path, PathBuf};

use rustix::fs::OFlags;
use wb_domain::values::AgentFrameworkId;

use crate::Failure;

const NAME: &str = "daemon.toml";
const FILE_MAX: u64 = 64 * 1024;
const MAX_WORKERS: u32 = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub max_workers: u32,
    pub binaries: BTreeMap<AgentFrameworkId, PathBuf>,
    /// Adapters whose binary leads to a file of another name than the configured one.
    pub renamed: BTreeSet<AgentFrameworkId>,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            max_workers: 1,
            binaries: BTreeMap::new(),
            renamed: BTreeSet::new(),
        }
    }
}

/// The file of the data directory; without one, the defaults.
pub fn read(data: &Path) -> Result<Config, Failure> {
    let refused = |why: &str| Failure::Config(format!("{NAME}: {why}"));
    let flags = (OFlags::NOFOLLOW | OFlags::NONBLOCK).bits();
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags.cast_signed())
        .open(data.join(NAME));
    let file = match file {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(_) => {
            return Err(refused(
                "cannot be opened (a symbolic link is not accepted)",
            ));
        }
    };
    let meta = file.metadata().map_err(|_| refused("cannot be read"))?;
    let euid = rustix::process::geteuid().as_raw();
    if !meta.is_file() || meta.uid() != euid || !matches!(meta.mode() & 0o7777, 0o600 | 0o644) {
        return Err(refused(
            "must be a regular file of this user with mode 0600 or 0644",
        ));
    }
    let mut text = String::new();
    file.take(FILE_MAX + 1)
        .read_to_string(&mut text)
        .map_err(|_| refused("cannot be read as UTF-8 text"))?;
    if text.len() as u64 > FILE_MAX {
        return Err(refused("is larger than 64 KiB"));
    }
    let mut config = parse(&text).map_err(|line| {
        Failure::Config(format!("{NAME} line {line}: not understood or repeated"))
    })?;
    let mut binaries = BTreeMap::new();
    for (id, path) in config.binaries {
        match program(&path)? {
            Some(resolved) => {
                if resolved.file_name() != path.file_name() {
                    config.renamed.insert(id.clone());
                }
                binaries.insert(id, resolved);
            }
            // Left out for this run, so that nobody can put a file there later.
            None => warn(&format!(
                "adapter {}: its binary does not exist",
                id.as_str()
            )),
        }
    }
    config.binaries = binaries;
    Ok(config)
}

fn warn(line: &str) {
    let _ = writeln!(std::io::stderr(), "wb-daemon: warning: {line}");
}

/// The resolved path of a program that the daemon may run; `None` when there is none. Every folder
/// on the way to it, also of each link, and the file itself must belong to root or this user and
/// must not be writable by everyone, with the sticky bit too. Writable by a group is a warning only,
/// as the folders of common package managers are.
pub fn program(path: &Path) -> Result<Option<PathBuf>, Failure> {
    checked(path, &mut warn)
}

fn checked(path: &Path, warn: &mut dyn FnMut(&str)) -> Result<Option<PathBuf>, Failure> {
    let euid = rustix::process::geteuid().as_raw();
    match walk(path, euid) {
        Ok(Walked::Refused(at)) => Err(Failure::Config(format!(
            "{}: others can change it; a program of the daemon and every folder on the way to it \
             must belong to root or this user and must not be writable by everyone",
            at.display()
        ))),
        Ok(Walked::Resolved { path, group }) => {
            if let Some(at) = group {
                warn(&format!("{} is writable by its group", at.display()));
            }
            Ok(Some(path))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Failure::Config(format!(
            "cannot look at {}: {e}",
            path.display()
        ))),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Writers {
    Trusted,
    Group,
    Refused,
}

fn writers(uid: u32, mode: u32, euid: u32) -> Writers {
    if (uid != 0 && uid != euid) || mode & 0o002 != 0 {
        Writers::Refused
    } else if mode & 0o020 != 0 {
        Writers::Group
    } else {
        Writers::Trusted
    }
}

/// Links that are followed, at most.
const LINKS_MAX: usize = 32;

enum Walked {
    /// What somebody else can change.
    Refused(PathBuf),
    Resolved {
        path: PathBuf,
        /// The first folder or file on the way that a group can write.
        group: Option<PathBuf>,
    },
}

/// Resolves `path` one step at a time, as the kernel does, and looks at every folder and file that
/// it passes: who can write one of them chooses what runs.
fn walk(path: &Path, euid: u32) -> io::Result<Walked> {
    let mut rest = VecDeque::new();
    push_steps(&mut rest, &std::path::absolute(path)?);
    let mut at = PathBuf::from("/");
    let mut links = 0;
    let mut group = None;
    loop {
        let meta = fs::symlink_metadata(&at)?;
        if meta.is_symlink() {
            links += 1;
            if links > LINKS_MAX {
                return Err(io::Error::other("too many links"));
            }
            let target = fs::read_link(&at)?;
            at.pop();
            if target.is_absolute() {
                at = PathBuf::from("/");
            }
            push_steps(&mut rest, &target);
        } else {
            match writers(meta.uid(), meta.mode(), euid) {
                Writers::Refused => return Ok(Walked::Refused(at)),
                Writers::Group => {
                    group.get_or_insert_with(|| at.clone());
                }
                Writers::Trusted => {}
            }
        }
        match rest.pop_front() {
            None => return Ok(Walked::Resolved { path: at, group }),
            Some(up) if up == ".." => {
                at.pop();
            }
            Some(name) => at.push(name),
        }
    }
}

/// The names and `..` of `path`, before the steps that are left.
fn push_steps(rest: &mut VecDeque<OsString>, path: &Path) {
    for step in path.components().rev() {
        if matches!(step, Component::Normal(_) | Component::ParentDir) {
            rest.push_front(step.as_os_str().to_owned());
        }
    }
}

/// `Err`: the number of the first line that is refused.
fn parse(text: &str) -> Result<Config, usize> {
    let mut config = Config::default();
    let mut workers = false;
    // The open section, and its line: without `binary` that line is the wrong one.
    let mut section: Option<(AgentFrameworkId, usize)> = None;
    for (line, number) in text.lines().zip(1..) {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            complete(&config, section.as_ref())?;
            let id = rest
                .strip_prefix("adapters.")
                .and_then(|rest| rest.split_once(']'))
                .filter(|(_, after)| nothing(after))
                .and_then(|(id, _)| AgentFrameworkId::parse(id).ok())
                .filter(|id| !config.binaries.contains_key(id))
                .ok_or(number)?;
            section = Some((id, number));
            continue;
        }
        let (key, value) = line.split_once('=').ok_or(number)?;
        let value = value.trim();
        match (key.trim(), &section) {
            ("max_workers", None) if !workers => {
                let value = value.split_once('#').map_or(value, |v| v.0).trim_end();
                workers = true;
                config.max_workers = Some(value)
                    .filter(|v| v.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|v| v.parse().ok())
                    .filter(|n| (1..=MAX_WORKERS).contains(n))
                    .ok_or(number)?;
            }
            ("binary", Some((id, _))) if !config.binaries.contains_key(id) => {
                // A basic string without escapes: a path that needs one is refused.
                let path = value
                    .strip_prefix('"')
                    .and_then(|rest| rest.split_once('"'))
                    .filter(|(path, after)| {
                        nothing(after) && !path.contains(|c: char| c == '\\' || c.is_control())
                    })
                    .map(|(path, _)| PathBuf::from(path))
                    .filter(|path| path.is_absolute())
                    .ok_or(number)?;
                config.binaries.insert(id.clone(), path);
            }
            _ => return Err(number),
        }
    }
    complete(&config, section.as_ref())?;
    Ok(config)
}

/// Nothing but a comment follows.
fn nothing(after: &str) -> bool {
    let after = after.trim_start();
    after.is_empty() || after.starts_with('#')
}

fn complete(config: &Config, section: Option<&(AgentFrameworkId, usize)>) -> Result<(), usize> {
    match section {
        Some((id, line)) if !config.binaries.contains_key(id) => Err(*line),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::fs::Permissions;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;
    use crate::identity::testing::TempDir;

    fn id(name: &str) -> AgentFrameworkId {
        AgentFrameworkId::parse(name).unwrap()
    }

    #[test]
    fn the_two_keys_with_comments_and_empty_lines() {
        let text = "# a node\n\n max_workers = 64   # all\n[adapters.fake-one]  # first\n\
                    binary = \"/opt/a #1/agent\" # path\n[adapters.fake-two]\nbinary=\"/b\"\n";
        let config = parse(text).unwrap();
        assert_eq!(config.max_workers, 64);
        assert_eq!(
            config.binaries,
            BTreeMap::from([
                (id("fake-one"), PathBuf::from("/opt/a #1/agent")),
                (id("fake-two"), PathBuf::from("/b")),
            ])
        );
        assert_eq!(parse("").unwrap(), Config::default());
        assert_eq!(parse("max_workers = 1").unwrap().max_workers, 1);
    }

    #[test]
    fn each_refused_line_is_named() {
        let section = "[adapters.fake-one]\n";
        let with = |line: &str| format!("{section}{line}\n");
        for (text, line) in [
            ("max_workers = 0".to_owned(), 1),
            ("max_workers = 65".to_owned(), 1),
            ("max_workers = -1".to_owned(), 1),
            ("max_workers = +1".to_owned(), 1),
            ("max_workers = \"2\"".to_owned(), 1),
            ("max_workers = 2 3".to_owned(), 1),
            ("max_workers =".to_owned(), 1),
            ("max_workers".to_owned(), 1),
            ("max_workers = 1\nmax_workers = 1".to_owned(), 2),
            // A key of 01 section 9.2 that is not built.
            ("\n# x\ndata_dir = \"/d\"".to_owned(), 3),
            ("binary = \"/b\"".to_owned(), 1),
            ("[proxy]".to_owned(), 1),
            ("[adapters.Fake]".to_owned(), 1),
            ("[adapters.]".to_owned(), 1),
            ("[adapters.fake-one] x".to_owned(), 1),
            ("[[adapters.fake-one]]".to_owned(), 1),
            ("[adapters.fake-one".to_owned(), 1),
            (section.to_owned(), 1),
            (format!("{section}[adapters.fake-two]\nbinary = \"/b\""), 1),
            (with("max_workers = 2"), 2),
            (with("binary = /b"), 2),
            (with("binary = \"b\""), 2),
            (with("binary = \"\""), 2),
            (with("binary = \"/b"), 2),
            (with("binary = \"/b\" x"), 2),
            (with("binary = \"/b\\tc\""), 2),
            (with("binary = '/b'"), 2),
            (with("args = \"-x\""), 2),
            (with("binary = \"/b\"\nbinary = \"/c\""), 3),
            (
                with(&format!("binary = \"/b\"\n{section}binary = \"/c\"")),
                3,
            ),
        ] {
            assert_eq!(parse(&text), Err(line), "{text:?}");
        }
    }

    #[test]
    fn who_may_write_is_root_or_this_user_and_not_everyone() {
        for (uid, mode, want) in [
            (0, 0o755, Writers::Trusted),
            (7, 0o700, Writers::Trusted),
            (7, 0o775, Writers::Group),
            (0, 0o1775, Writers::Group),
            (8, 0o755, Writers::Refused),
            (7, 0o757, Writers::Refused),
            (0, 0o1777, Writers::Refused),
        ] {
            assert_eq!(writers(uid, mode, 7), want, "{uid} {mode:o}");
        }
    }

    /// The refusal names what others can change; `None` for a path that may be run.
    fn refused(path: &Path) -> Option<String> {
        match program(path) {
            Ok(_) => None,
            Err(Failure::Config(why)) => Some(why),
            Err(_) => panic!("another failure"),
        }
    }

    #[test]
    fn a_program_that_others_can_change_is_refused() {
        let tmp = TempDir::beside_the_tests();
        let top = fs::canonicalize(tmp.path()).unwrap();
        let folder = top.join("bin");
        fs::create_dir(&folder).unwrap();
        let file = folder.join("agent");
        fs::write(&file, "").unwrap();
        let mode =
            |path: &Path, mode| fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
        mode(&folder, 0o755);
        mode(&file, 0o755);
        assert_eq!(program(&file).ok().unwrap(), Some(file.clone()));
        for bits in [0o775, 0o755] {
            mode(&file, bits);
            assert_eq!(refused(&file), None, "a group is a warning only: {bits:o}");
        }
        for (path, bits) in [
            (&file, 0o757),
            (&folder, 0o777),
            (&folder, 0o1777),
            (&top, 0o777),
        ] {
            mode(path, bits);
            let why = refused(&file).unwrap_or_else(|| panic!("{bits:o} is taken"));
            let named = format!("{}: others can change it", path.display());
            assert!(why.starts_with(&named), "{why}");
            mode(path, 0o700);
        }
        assert_eq!(program(&top.join("missing")).ok().unwrap(), None);
    }

    /// The first folder and the resolved file are fine; the link between them is not.
    #[test]
    fn every_folder_on_the_way_through_the_links_counts() {
        let tmp = TempDir::beside_the_tests();
        let top = fs::canonicalize(tmp.path()).unwrap();
        for folder in ["a", "b", "c"] {
            fs::create_dir(top.join(folder)).unwrap();
        }
        fs::write(top.join("c/agent"), "").unwrap();
        symlink(top.join("b/next"), top.join("a/agent")).unwrap();
        symlink("../c/agent", top.join("b/next")).unwrap();
        let start = top.join("a/agent");
        assert_eq!(program(&start).ok().unwrap(), Some(top.join("c/agent")));
        fs::set_permissions(top.join("b"), Permissions::from_mode(0o777)).unwrap();
        let why = refused(&start).expect("taken through an open folder");
        assert!(
            why.starts_with(&format!("{}:", top.join("b").display())),
            "{why}"
        );
        fs::set_permissions(top.join("b"), Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn the_links_that_are_followed_are_counted() {
        let tmp = TempDir::beside_the_tests();
        let top = fs::canonicalize(tmp.path()).unwrap();
        fs::write(top.join("0"), "").unwrap();
        for n in 1..=LINKS_MAX + 1 {
            symlink((n - 1).to_string(), top.join(n.to_string())).unwrap();
        }
        let last = top.join(LINKS_MAX.to_string());
        assert_eq!(program(&last).ok().unwrap(), Some(top.join("0")));
        let why = refused(&top.join((LINKS_MAX + 1).to_string())).expect("followed");
        assert!(why.ends_with("too many links"), "{why}");
    }

    #[test]
    fn one_program_gives_one_warning_about_a_group() {
        let tmp = TempDir::beside_the_tests();
        let folder = tmp.path().join("bin");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("agent"), "").unwrap();
        for path in [folder.join("agent"), folder.clone()] {
            fs::set_permissions(path, Permissions::from_mode(0o775)).unwrap();
        }
        let mut lines = Vec::new();
        let taken = checked(&folder.join("agent"), &mut |line| {
            lines.push(line.to_owned())
        });
        assert!(taken.ok().unwrap().is_some());
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].ends_with("is writable by its group"), "{lines:?}");
    }

    #[test]
    fn a_link_is_resolved_and_the_folder_that_holds_it_counts() {
        let tmp = TempDir::beside_the_tests();
        let link = tmp.path().join("link");
        symlink("/bin/sh", &link).unwrap();
        let shell = fs::canonicalize("/bin/sh").unwrap();
        assert_eq!(program(&link).ok().unwrap(), Some(shell));
        fs::set_permissions(tmp.path(), Permissions::from_mode(0o777)).unwrap();
        assert!(
            refused(&link).is_some(),
            "anybody can point the link elsewhere"
        );
        fs::set_permissions(tmp.path(), Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn read_gives_resolved_binaries_and_leaves_a_missing_one_out() {
        let tmp = TempDir::beside_the_tests();
        let link = tmp.path().join("link");
        symlink("/bin/sh", &link).unwrap();
        let text = format!(
            "[adapters.fake-one]\nbinary = \"{}\"\n[adapters.fake-two]\nbinary = \"{}\"\n",
            link.display(),
            tmp.path().join("missing").display()
        );
        fs::write(tmp.path().join(NAME), text).unwrap();
        fs::set_permissions(tmp.path().join(NAME), Permissions::from_mode(0o600)).unwrap();
        let config = read(tmp.path()).ok().unwrap();
        let shell = fs::canonicalize("/bin/sh").unwrap();
        assert_eq!(config.binaries, BTreeMap::from([(id("fake-one"), shell)]));
        // `link` leads to a file of another name, as a shim of a version manager does.
        assert_eq!(config.renamed, BTreeSet::from([id("fake-one")]));
    }

    #[test]
    fn the_file_is_a_small_plain_file_of_this_user() {
        let tmp = TempDir::new();
        let path = tmp.path().join(NAME);
        assert_eq!(read(tmp.path()).ok().unwrap(), Config::default());
        let put = |text: &[u8], mode: u32| {
            // A file without the write bit could not be written again.
            let _ = fs::remove_file(&path);
            fs::write(&path, text).unwrap();
            fs::set_permissions(&path, Permissions::from_mode(mode)).unwrap();
        };
        let why = || match read(tmp.path()) {
            Err(Failure::Config(why)) => why,
            _ => panic!("accepted"),
        };
        for mode in [0o600, 0o644] {
            put(b"max_workers = 2\n", mode);
            assert_eq!(read(tmp.path()).ok().unwrap().max_workers, 2);
        }
        for mode in [0o664, 0o666, 0o400, 0o700] {
            put(b"max_workers = 2\n", mode);
            assert!(why().contains("mode 0600 or 0644"), "{mode:o}");
        }
        put(b"\n\nsecret = 1\n", 0o600);
        assert_eq!(why(), "daemon.toml line 3: not understood or repeated");
        put(&[b'#'; 65_537], 0o600);
        assert!(why().contains("larger than"));
        put(&[0xff], 0o600);
        assert!(why().contains("UTF-8"));
        fs::rename(&path, tmp.path().join("real")).unwrap();
        fs::write(tmp.path().join("real"), "").unwrap();
        symlink("real", &path).unwrap();
        assert!(why().contains("symbolic link"));
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(why().contains("regular file"));
    }
}
