//! `daemon.toml` (docs/specs/WB-010-tasks.md 10.8, WB-010-tasks-d.md 1.7): a few keys, and a small
//! strict parser for them.
//! Anything that it does not understand ends the start with exit 2 and names the line. So does a
//! program that others can change: the daemon would run it as its own user.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
use std::path::{Component, Path, PathBuf};
use std::sync::Once;

use wb_domain::values::AgentFrameworkId;

use crate::container::Socket;
use crate::{Failure, identity};

const NAME: &str = "daemon.toml";
const MAX_WORKERS: u32 = 64;

/// `[container]`: where the runtime of the containers is.
pub type Container = Socket;

/// The pin of an image: `sha256:` and 64 lower-case hex digits. Never a name or a tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageId(String);

impl ImageId {
    pub fn parse(text: &str) -> Option<ImageId> {
        let hex = text.strip_prefix("sha256:")?;
        (hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .then(|| ImageId(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub max_workers: u32,
    pub binaries: BTreeMap<AgentFrameworkId, PathBuf>,
    /// Adapters whose binary leads to a file of another name than the configured one.
    pub renamed: BTreeSet<AgentFrameworkId>,
    /// The adapters that run in a container. None of them has a binary.
    pub images: BTreeMap<AgentFrameworkId, ImageId>,
    pub container: Option<Container>,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            max_workers: 1,
            binaries: BTreeMap::new(),
            renamed: BTreeSet::new(),
            images: BTreeMap::new(),
            container: None,
        }
    }
}

impl Config {
    fn has(&self, id: &AgentFrameworkId) -> bool {
        self.binaries.contains_key(id) || self.images.contains_key(id)
    }
}

/// `[container]` of `daemon.toml` alone, without a look at the programs of the adapters. `None` also
/// for a file that is not valid: `run` refuses that one at its start.
pub fn container(data: &Path) -> Option<Container> {
    let text = identity::read_own(&data.join(NAME), true).ok()??;
    parse(&text).ok()?.container
}

/// The file of the data directory; without one, the defaults.
pub fn read(data: &Path) -> Result<Config, Failure> {
    let refused = |why: &str| Failure::Config(format!("{NAME}: {why}"));
    let own = identity::read_own(&data.join(NAME), true);
    let Some(text) = own.map_err(refused)? else {
        return Ok(Config::default());
    };
    let mut config = parse(&text).map_err(|line| {
        Failure::Config(format!("{NAME} line {line}: not understood or repeated"))
    })?;
    if !config.images.is_empty() && config.container.is_none() {
        return Err(refused(
            "an adapter with an image needs a [container] section",
        ));
    }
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

/// The socket of the runtime, looked at before each connect (part D, 1.2). Its path is that of
/// `daemon.toml` or of a record; `DOCKER_HOST` is never read. Gives the resolved path, which is the
/// one to connect to. `Err`: a word for `status`.
pub fn socket(at: &Socket) -> Result<PathBuf, &'static str> {
    static GROUP: Once = Once::new();
    let euid = rustix::process::geteuid().as_raw();
    // Docker's own socket is writable by its group: said once, not at each connect.
    checked_socket(at, euid, &mut |line| GROUP.call_once(|| warn(line)))
}

fn checked_socket(
    at: &Socket,
    euid: u32,
    warn: &mut dyn FnMut(&str),
) -> Result<PathBuf, &'static str> {
    if !at.path.is_absolute() {
        return Err("socket_path_not_absolute");
    }
    let unseen = |e: io::Error| match e.kind() {
        io::ErrorKind::NotFound => "no_socket",
        _ => "socket_not_readable",
    };
    let (path, group) = match walk(&at.path, euid).map_err(unseen)? {
        Walked::Refused(_) => return Err("socket_open_to_others"),
        Walked::Resolved { path, group } => (path, group),
    };
    let meta = fs::symlink_metadata(&path).map_err(unseen)?;
    if !meta.file_type().is_socket() {
        return Err("not_a_socket");
    }
    socket_owner(meta.uid(), euid, at.accept_rootful)?;
    if let Some(at) = group {
        warn(&format!("{} is writable by its group", at.display()));
    }
    Ok(path)
}

/// Stricter than for a folder or a program: who owns the socket answers as the runtime. Root does
/// that only when the administrator accepts a rootful runtime, also for a daemon that is root.
fn socket_owner(uid: u32, euid: u32, accept_rootful: bool) -> Result<(), &'static str> {
    match uid {
        0 if accept_rootful => Ok(()),
        0 => Err("rootful_not_accepted"),
        uid if uid == euid => Ok(()),
        _ => Err("socket_of_another_user"),
    }
}

/// `Err`: the number of the first line that is refused.
fn parse(text: &str) -> Result<Config, usize> {
    let mut config = Config::default();
    let mut workers = false;
    // The open section, `None` for `[container]`, and its line: without its key that line is the
    // wrong one.
    let mut section: Option<(Option<AgentFrameworkId>, usize)> = None;
    // Of `[container]`: its line, and its two keys.
    let mut container = None;
    let (mut socket, mut rootful) = (None, None);
    for (line, number) in text.lines().zip(1..) {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            complete(&config, section.as_ref())?;
            let (name, _) = rest
                .split_once(']')
                .filter(|(_, after)| nothing(after))
                .ok_or(number)?;
            let id = if name == "container" && container.is_none() {
                container = Some(number);
                None
            } else {
                let id = name
                    .strip_prefix("adapters.")
                    .and_then(|id| AgentFrameworkId::parse(id).ok())
                    .filter(|id| !config.has(id))
                    .ok_or(number)?;
                Some(id)
            };
            section = Some((id, number));
            continue;
        }
        let (key, value) = line.split_once('=').ok_or(number)?;
        let value = value.trim();
        // A value without quotes, before its comment.
        let bare = value.split_once('#').map_or(value, |v| v.0).trim_end();
        match (key.trim(), &section) {
            ("max_workers", None) if !workers => {
                workers = true;
                config.max_workers = Some(bare)
                    .filter(|v| v.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|v| v.parse().ok())
                    .filter(|n| (1..=MAX_WORKERS).contains(n))
                    .ok_or(number)?;
            }
            ("binary", Some((Some(id), _))) if !config.has(id) => {
                let path = absolute_path(value).ok_or(number)?;
                config.binaries.insert(id.clone(), path);
            }
            ("image", Some((Some(id), _))) if !config.has(id) => {
                let image = string(value).and_then(ImageId::parse).ok_or(number)?;
                config.images.insert(id.clone(), image);
            }
            // A path, so a Unix socket: an address of TCP is none.
            ("socket", Some((None, _))) if socket.is_none() => {
                socket = Some(absolute_path(value).ok_or(number)?);
            }
            ("accept_rootful", Some((None, _))) if rootful.is_none() => {
                rootful = Some(bare.parse::<bool>().map_err(|_| number)?);
            }
            _ => return Err(number),
        }
    }
    complete(&config, section.as_ref())?;
    if let Some(line) = container {
        config.container = Some(Socket {
            path: socket.ok_or(line)?,
            accept_rootful: rootful.unwrap_or(false),
        });
    }
    Ok(config)
}

/// A basic string without escapes: a value that needs one is refused.
fn string(value: &str) -> Option<&str> {
    value
        .strip_prefix('"')
        .and_then(|rest| rest.split_once('"'))
        .filter(|(text, after)| {
            nothing(after) && !text.contains(|c: char| c == '\\' || c.is_control())
        })
        .map(|(text, _)| text)
}

fn absolute_path(value: &str) -> Option<PathBuf> {
    string(value)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// Nothing but a comment follows.
fn nothing(after: &str) -> bool {
    let after = after.trim_start();
    after.is_empty() || after.starts_with('#')
}

/// An adapter has `binary` or `image`; the parser takes no second one.
fn complete(
    config: &Config,
    section: Option<&(Option<AgentFrameworkId>, usize)>,
) -> Result<(), usize> {
    match section {
        Some((Some(id), line)) if !config.has(id) => Err(*line),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::fs::Permissions;
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    use std::os::unix::net::UnixListener;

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
            // Not built in part C (tasks of part C, section 5): the proxy of the daemon goes
            // to the target itself.
            ("[upstream_proxy]".to_owned(), 1),
            (with("binary = \"/b\"\n[upstream_proxy]"), 3),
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

    const HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn the_container_table_and_the_image_of_an_adapter() {
        let text = format!(
            "[container]  # here\nsocket = \"/run/user/7/podman/podman.sock\" # path\n\
             [adapters.fake-one]\nimage = \"sha256:{HEX}\" # pin\n\
             [adapters.fake-two]\nbinary = \"/b\"\n"
        );
        let config = parse(&text).unwrap();
        let socket = PathBuf::from("/run/user/7/podman/podman.sock");
        let want = Socket {
            path: socket.clone(),
            accept_rootful: false,
        };
        assert_eq!(config.container, Some(want));
        let image = ImageId::parse(&format!("sha256:{HEX}")).unwrap();
        assert_eq!(config.images, BTreeMap::from([(id("fake-one"), image)]));
        assert_eq!(
            config.binaries,
            BTreeMap::from([(id("fake-two"), PathBuf::from("/b"))])
        );
        for (value, accept_rootful) in [("true # yes", true), ("false", false)] {
            let text =
                format!("max_workers = 2\n[container]\naccept_rootful = {value}\nsocket = \"/s\"");
            let want = Socket {
                path: PathBuf::from("/s"),
                accept_rootful,
            };
            assert_eq!(parse(&text).unwrap().container, Some(want), "{value}");
        }
        assert_eq!(parse("").unwrap().container, None);
    }

    #[test]
    fn each_refused_line_of_the_container_keys_is_named() {
        let table = "[container]\nsocket = \"/s\"\n";
        let adapter = "[adapters.fake-one]\n";
        let pin = format!("image = \"sha256:{HEX}\"");
        let mut cases = vec![
            ("[container]".to_owned(), 1),
            ("[container]\naccept_rootful = true".to_owned(), 1),
            ("[container] x".to_owned(), 1),
            ("[containers]".to_owned(), 1),
            (format!("{table}[container]"), 3),
            ("socket = \"/s\"".to_owned(), 1),
            ("accept_rootful = true".to_owned(), 1),
            (pin.clone(), 1),
            (format!("{table}{pin}"), 3),
            (format!("{table}binary = \"/b\""), 3),
            (format!("{table}tls = true"), 3),
            (format!("{table}socket = \"/t\""), 3),
            (
                format!("{table}accept_rootful = true\naccept_rootful = true"),
                4,
            ),
            (format!("{table}max_workers = 2"), 3),
            (format!("{adapter}socket = \"/s\""), 2),
            (format!("{adapter}accept_rootful = true"), 2),
            // Both keys of an adapter, in both orders, and a key twice.
            (format!("{adapter}binary = \"/b\"\n{pin}"), 3),
            (format!("{adapter}{pin}\nbinary = \"/b\""), 3),
            (format!("{adapter}{pin}\n{pin}"), 3),
            (format!("{adapter}{pin}\n{adapter}binary = \"/b\""), 3),
        ];
        // A relative path, and each way to write an address that is no path.
        for socket in [
            "\"run/podman.sock\"",
            "\"tcp://127.0.0.1:2375\"",
            "\"127.0.0.1:2375\"",
            "\"unix:///run/docker.sock\"",
            "\"\"",
            "/run/docker.sock",
            "\"/run/a\\tb\"",
        ] {
            cases.push((format!("[container]\nsocket = {socket}"), 2));
        }
        for value in ["yes", "\"true\"", "1", "True", ""] {
            cases.push((format!("{table}accept_rootful = {value}"), 3));
        }
        let upper = HEX.to_uppercase();
        for image in [
            "\"wb-worker:latest\"".to_owned(),
            "\"sha256:0123456789ab\"".to_owned(),
            format!("\"sha256:{upper}\""),
            format!("\"SHA256:{HEX}\""),
            format!("\"{HEX}\""),
            format!("\"sha256:{HEX}0\""),
            format!("\"sha256:{}g\"", &HEX[1..]),
            format!("\"sha512:{HEX}\""),
            format!("\"sha256:{HEX} \""),
            format!("\"repo@sha256:{HEX}\""),
            format!("sha256:{HEX}"),
        ] {
            cases.push((format!("{adapter}image = {image}"), 2));
        }
        for (text, line) in cases {
            assert_eq!(parse(&text), Err(line), "{text:?}");
        }
    }

    #[test]
    fn an_image_needs_the_container_table() {
        let tmp = TempDir::new();
        let path = tmp.path().join(NAME);
        let text = format!("[adapters.fake-one]\nimage = \"sha256:{HEX}\"\n");
        fs::write(&path, &text).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
        match read(tmp.path()) {
            Err(Failure::Config(why)) => assert!(why.ends_with("needs a [container] section")),
            _ => panic!("accepted"),
        }
        fs::write(&path, format!("{text}[container]\nsocket = \"/s\"\n")).unwrap();
        let config = read(tmp.path()).ok().unwrap();
        assert_eq!(config.images.len(), 1);
        assert!(config.binaries.is_empty());
    }

    #[test]
    fn a_socket_belongs_to_this_user_or_to_an_accepted_root() {
        for (uid, euid, accept, want) in [
            (7, 7, false, Ok(())),
            (7, 7, true, Ok(())),
            (0, 7, false, Err("rootful_not_accepted")),
            (0, 7, true, Ok(())),
            (0, 0, false, Err("rootful_not_accepted")),
            (8, 7, false, Err("socket_of_another_user")),
            (8, 7, true, Err("socket_of_another_user")),
            (7, 0, true, Err("socket_of_another_user")),
        ] {
            assert_eq!(
                socket_owner(uid, euid, accept),
                want,
                "{uid} {euid} {accept}"
            );
        }
    }

    /// A socket `folder/s`. It is bound through a short link: the path of a socket holds about 100
    /// bytes, and `/tmp` itself is open to everyone.
    fn listener(folder: &Path) -> UnixListener {
        let short = TempDir::short();
        let link = short.path().join("d");
        symlink(folder, &link).unwrap();
        UnixListener::bind(link.join("s")).unwrap()
    }

    #[test]
    fn a_socket_is_checked_with_every_folder_on_the_way_to_it() {
        let tmp = TempDir::beside_the_tests();
        let folder = fs::canonicalize(tmp.path()).unwrap().join("run");
        fs::create_dir(&folder).unwrap();
        let _listener = listener(&folder);
        let path = folder.join("s");
        let euid = rustix::process::geteuid().as_raw();
        let mode =
            |path: &Path, mode| fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
        mode(&folder, 0o700);
        mode(&path, 0o600);
        let mut lines = Vec::new();
        let mut asked = |path: &Path, euid| {
            let at = Socket {
                path: path.to_owned(),
                accept_rootful: false,
            };
            checked_socket(&at, euid, &mut |line| lines.push(line.to_owned()))
        };
        assert_eq!(asked(&path, euid), Ok(path.clone()));
        // Through a link: the answer is where it leads, and that is what gets connected.
        let link = folder.join("link");
        symlink("s", &link).unwrap();
        assert_eq!(asked(&link, euid), Ok(path.clone()));
        for (target, bits) in [(&folder, 0o777), (&folder, 0o1777), (&path, 0o666)] {
            mode(target, bits);
            let got = asked(&path, euid);
            assert_eq!(got, Err("socket_open_to_others"), "{bits:o}");
            mode(target, 0o700);
        }
        // To a daemon of another user the folders are not its own.
        assert_eq!(asked(&path, euid + 1), Err("socket_open_to_others"));
        assert_eq!(asked(&folder.join("none"), euid), Err("no_socket"));
        assert_eq!(asked(&path.join("x"), euid), Err("socket_not_readable"));
        fs::write(folder.join("file"), "").unwrap();
        mode(&folder.join("file"), 0o600);
        assert_eq!(asked(&folder.join("file"), euid), Err("not_a_socket"));
        assert_eq!(asked(&folder, euid), Err("not_a_socket"));
        assert_eq!(
            asked(Path::new("run/s"), euid),
            Err("socket_path_not_absolute")
        );
        assert!(lines.is_empty(), "{lines:?}");
        mode(&path, 0o660);
        let at = Socket {
            path: path.clone(),
            accept_rootful: false,
        };
        let mut said = Vec::new();
        let got = checked_socket(&at, euid, &mut |line| said.push(line.to_owned()));
        assert_eq!(got, Ok(path.clone()));
        assert!(said.len() == 1 && said[0].ends_with("is writable by its group"));
        // The real user of this process.
        assert_eq!(socket(&at), Ok(path));
    }

    /// A run of its own: a test cannot set a variable of this process.
    #[test]
    fn docker_host_is_not_read() {
        const CHILD: &str = "DAEMON_DOCKER_HOST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let tmp = TempDir::new();
            assert_eq!(read(tmp.path()).ok().unwrap().container, None);
            let path = tmp.path().join(NAME);
            fs::write(&path, "[container]\nsocket = \"/of/the/file\"\n").unwrap();
            fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
            let socket = read(tmp.path()).ok().unwrap().container.unwrap();
            assert_eq!(socket.path, PathBuf::from("/of/the/file"));
            return;
        }
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "config::tests::docker_host_is_not_read"])
            .env(CHILD, "1")
            .env("DOCKER_HOST", "unix:///of/the/environment")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && said.contains("1 passed"),
            "{said}"
        );
    }
}
