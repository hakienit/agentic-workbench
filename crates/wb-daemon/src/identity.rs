//! The data directory, its start checks and the stored identity (docs/specs/WB-008-tasks.md 2.11).

use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::fs::{FlockOperation, OFlags};
use uuid::Uuid;

use crate::Failure;

const IDENTITY: &str = "identity";
const IDENTITY_NEW: &str = "identity.new";
const IDENTITY_OLD: &str = "identity.old";
/// `node.toml` is last: its presence means "enrolled".
const FILES: [&str; 4] = ["key.pem", "cert.pem", "ca.pem", "node.toml"];

/// `--data-dir`, else `WB_DAEMON_DATA_DIR`, else the default of docs/p0/01 section 9.2.
pub fn data_dir(
    flag: Option<PathBuf>,
    env: &dyn Fn(&str) -> Option<OsString>,
    macos: bool,
) -> Result<PathBuf, Failure> {
    let var = |name| env(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let absolute = |name| var(name).filter(|p| p.is_absolute());
    let path = match flag.or_else(|| var("WB_DAEMON_DATA_DIR")) {
        Some(path) => path,
        None if macos => absolute("HOME")
            .ok_or_else(|| Failure::Failed("HOME is not set; use --data-dir".to_owned()))?
            .join("Library/Application Support/wb-daemon"),
        None => absolute("XDG_STATE_HOME")
            .or_else(|| absolute("HOME").map(|h| h.join(".local/state")))
            .unwrap_or_else(|| PathBuf::from("/var/lib"))
            .join("wb-daemon"),
    };
    // `components` drops a trailing `/`, which would make `symlink_metadata` follow a link.
    let path: PathBuf = path.components().collect();
    if path.as_os_str().is_empty() {
        return Err(Failure::Usage(Some("--data-dir is empty")));
    }
    Ok(path)
}

fn check_user(euid: u32) -> Result<(), Failure> {
    if euid == 0 {
        return Err(Failure::Failed("refusing to run as root".to_owned()));
    }
    Ok(())
}

/// `is_dir` comes from `symlink_metadata`, so it is false for a link to a directory.
fn check_dir_meta(is_dir: bool, uid: u32, mode: u32, euid: u32) -> Result<(), &'static str> {
    if !is_dir {
        Err("is not a real directory (a symbolic link is not accepted)")
    } else if uid != euid {
        Err("is owned by another user")
    } else if mode & 0o077 != 0 {
        Err("is open to group or others (mode must be 0700)")
    } else {
        Ok(())
    }
}

/// A missing path passes: the caller creates it or does not need it.
pub fn check_dir(path: &Path, euid: u32) -> Result<(), Failure> {
    let failed = |why: String| Failure::Failed(format!("{}: {why}", path.display()));
    match fs::symlink_metadata(path) {
        Ok(m) => check_dir_meta(m.is_dir(), m.uid(), m.mode(), euid)
            .map_err(|why| failed(why.to_owned())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(failed(e.to_string())),
    }
}

/// The checks at the start of `enroll` and `run`. Creates a missing data directory and finishes a
/// swap that a crash cut in two.
pub fn start_checks(data: &Path) -> Result<(), Failure> {
    let euid = rustix::process::geteuid().as_raw();
    check_user(euid)?;
    let failed = |e: io::Error| Failure::Failed(format!("{}: {e}", data.display()));
    if matches!(fs::symlink_metadata(data), Err(e) if e.kind() == io::ErrorKind::NotFound) {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(data)
            .map_err(failed)?;
    }
    for path in [
        data.to_path_buf(),
        data.join(IDENTITY),
        data.join(IDENTITY_NEW),
        data.join(IDENTITY_OLD),
        data.join("spool"),
        data.join("work"),
        data.join("workers"),
        data.join("artifacts"),
    ] {
        check_dir(&path, euid)?;
    }
    // Not while an `enroll` is in the middle of its swap: `recover` would move its files.
    match try_lock(data, "enroll.lock").map_err(|e| lock_failed(data, "enroll.lock", &e))? {
        Some(_lock) => recover(data).map_err(failed),
        None => Ok(()),
    }
}

pub fn present(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// The directory that holds the identity: `identity/`, or a complete `identity.new/` when
/// `identity/` is missing. `None`: not enrolled.
pub fn current(data: &Path) -> io::Result<Option<PathBuf>> {
    let dir = data.join(IDENTITY);
    if present(&dir)? {
        return Ok(present(&dir.join("node.toml"))?.then_some(dir));
    }
    let new = data.join(IDENTITY_NEW);
    for file in FILES {
        if !present(&new.join(file))? {
            return Ok(None);
        }
    }
    Ok(Some(new))
}

/// Finishes a swap of `store` that was cut in two. Only under `lock_enroll`.
pub fn recover(data: &Path) -> io::Result<()> {
    if current(data)?.is_some_and(|dir| dir == data.join(IDENTITY_NEW)) {
        fs::rename(data.join(IDENTITY_NEW), data.join(IDENTITY))?;
        sync_dir(data)?;
    }
    if present(&data.join(IDENTITY))? {
        remove_dir(&data.join(IDENTITY_OLD))?;
    }
    Ok(())
}

fn remove_dir(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

pub fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

/// A temporary file (exclusive create, 0600), `fsync`, rename, `fsync` of the directory.
pub fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let tmp = dir.join(format!(".{name}.tmp"));
    // Left by a process that was killed during a write; `create_new` below would fail for ever.
    // Removing a link removes the link only.
    match fs::remove_file(&tmp) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&tmp, dir.join(name))?;
    sync_dir(dir)
}

/// Writes the whole set into `identity.new/`, then swaps by rename: a crash leaves the old set or
/// the new one, never a mix. `contents` is in the order of [`FILES`].
pub fn store(data: &Path, contents: [&str; 4]) -> io::Result<()> {
    let (identity, new, old) = (
        data.join(IDENTITY),
        data.join(IDENTITY_NEW),
        data.join(IDENTITY_OLD),
    );
    remove_dir(&new)?;
    DirBuilder::new().mode(0o700).create(&new)?;
    for (name, content) in FILES.iter().zip(contents) {
        write_file(&new, name, content.as_bytes())?;
    }
    remove_dir(&old)?;
    if present(&identity)? {
        fs::rename(&identity, &old)?;
    }
    fs::rename(&new, &identity)?;
    sync_dir(data)?;
    remove_dir(&old)
}

/// `false`: somebody else holds the lock. Every other error is an error.
fn locked(result: rustix::io::Result<()>) -> io::Result<bool> {
    match result {
        Ok(()) => Ok(true),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// A held `flock`, released by name on drop. Closing is not enough: a child that another thread
/// starts holds a duplicate of the descriptor until its `exec`, and with it the lock.
pub struct Lock(File);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = rustix::fs::flock(&self.0, rustix::fs::FlockOperation::Unlock);
    }
}

fn lock_file(data: &Path, name: &str) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(OFlags::NOFOLLOW.bits().cast_signed())
        .open(data.join(name))
}

/// Waits until nobody else holds it.
pub fn wait_lock(data: &Path, name: &str) -> io::Result<Lock> {
    let file = lock_file(data, name)?;
    rustix::fs::flock(&file, FlockOperation::LockExclusive)?;
    Ok(Lock(file))
}

/// `None`: somebody else holds it.
fn try_lock(data: &Path, name: &str) -> io::Result<Option<Lock>> {
    let file = lock_file(data, name)?;
    let lock = FlockOperation::NonBlockingLockExclusive;
    Ok(locked(rustix::fs::flock(&file, lock))?.then(|| Lock(file)))
}

fn lock_failed(data: &Path, name: &str, error: &io::Error) -> Failure {
    Failure::Failed(format!("{}: cannot lock {name}: {error}", data.display()))
}

fn lock_or(data: &Path, name: &str, busy: &str) -> Result<Lock, Failure> {
    try_lock(data, name)
        .map_err(|e| lock_failed(data, name, &e))?
        .ok_or_else(|| Failure::Failed(format!("{}: {busy}", data.display())))
}

/// "One daemon": `run` holds it for its whole life. `enroll` never takes it, and a process that
/// needs both locks takes this one first.
pub fn lock_run(data: &Path) -> Result<Lock, Failure> {
    // `status` holds it for the moment in which it tests it.
    for _ in 1..5 {
        if let Some(lock) = try_lock(data, "lock").map_err(|e| lock_failed(data, "lock", &e))? {
            return Ok(lock);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    lock_or(
        data,
        "lock",
        "another wb-daemon runs on this data directory",
    )
}

/// The `process:` line of `status`: whether somebody holds `lock`. It creates no file, and its
/// shared lock ends here, so two `status` at once do not see each other.
pub fn daemon_process(data: &Path) -> &'static str {
    let lock = rustix::fs::FlockOperation::NonBlockingLockShared;
    let free = File::open(data.join("lock")).and_then(|file| {
        let free = locked(rustix::fs::flock(&file, lock))?;
        if free {
            drop(Lock(file));
        }
        Ok(free)
    });
    match free {
        Ok(true) => "not running",
        Ok(false) => "running",
        Err(e) if e.kind() == io::ErrorKind::NotFound => "not running",
        Err(_) => "unknown",
    }
}

/// Guards every read-then-write of the identity directories; held until the returned lock is
/// dropped. Not the `lock` of `run`: an `enroll --force` beside a running daemon stays possible.
pub fn lock_enroll(data: &Path) -> Result<Lock, Failure> {
    lock_or(
        data,
        "enroll.lock",
        "an enroll or a renewal is running on this data directory, try again",
    )
}

/// The most that `read_own` takes.
pub const OWN_FILE_MAX: usize = 64 * 1024;

/// The text of a file that only this user may have written: a regular file of this user, not a
/// link, with mode 0600, or also 0644 if it may be `readable`. `None`: there is no file.
pub fn read_own(path: &Path, readable: bool) -> Result<Option<String>, &'static str> {
    let flags = (OFlags::NOFOLLOW | OFlags::NONBLOCK).bits();
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags.cast_signed())
        .open(path);
    let file = match file {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("cannot be opened (a symbolic link is not accepted)"),
    };
    let meta = file.metadata().map_err(|_| "cannot be read")?;
    let mode = meta.mode() & 0o7777;
    let euid = rustix::process::geteuid().as_raw();
    if !meta.is_file() || meta.uid() != euid || !(mode == 0o600 || readable && mode == 0o644) {
        return Err(if readable {
            "must be a regular file of this user with mode 0600 or 0644"
        } else {
            "must be a regular file of this user with mode 0600"
        });
    }
    let mut text = String::new();
    file.take(OWN_FILE_MAX as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|_| "cannot be read as UTF-8 text")?;
    if text.len() > OWN_FILE_MAX {
        return Err("is larger than 64 KiB");
    }
    Ok(Some(text))
}

/// At most `max` bytes of a text file.
pub fn read_small(path: &Path, max: u64) -> io::Result<String> {
    let mut text = String::new();
    File::open(path)?.take(max).read_to_string(&mut text)?;
    Ok(text)
}

/// A validated control plane URL.
pub struct Url {
    /// `https://host[:port]`, host in lower case.
    pub text: String,
    pub host: String,
    pub port: Option<u16>,
}

/// The rules of `WB_NODE_GATEWAY_URL` (2.1), a copy of `parse_gateway_url` of `wb-server` (the
/// crates cannot share code). Only letters, digits, `.` and `-` pass in the host, so no quote,
/// backslash or control character reaches `node.toml`.
pub fn parse_url(value: &str) -> Option<Url> {
    let (scheme, authority) = value.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    let host_ok = host.split('.').all(|label| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    if !host_ok {
        return None;
    }
    let port = match port {
        None => None,
        Some(p) if p.bytes().all(|b| b.is_ascii_digit()) => {
            Some(p.parse::<u16>().ok().filter(|n| *n > 0)?)
        }
        Some(_) => return None,
    };
    let host = host.to_ascii_lowercase();
    let text = match port {
        Some(p) => format!("https://{host}:{p}"),
        None => format!("https://{host}"),
    };
    Some(Url { text, host, port })
}

/// Who may give work to this node, as `node.toml` says (docs/p0/04 section 6 and 8.2). One value:
/// an owner never stands without its kind, and "not known" is a value of its own that no check
/// reads as `Shared`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The two old lines: the node was enrolled before the kind was stored. It refuses all work
    /// until it is enrolled again.
    Unknown,
    Shared,
    /// Only the owner may submit. The nil UUID is no owner: no submitter is accepted for it.
    Personal(Uuid),
}

/// An owner id as the control plane writes it: canonical form, and not the nil UUID.
pub fn owner_id(text: &str) -> Option<Uuid> {
    Uuid::parse_str(text)
        .ok()
        .filter(|id| !id.is_nil() && id.to_string() == text)
}

/// Two, three or four lines. The values are UUIDs, a validated URL and two fixed words, so nothing
/// needs escaping.
pub fn node_toml(node_id: Uuid, url: &Url, kind: Kind) -> String {
    let tail = match kind {
        Kind::Unknown => String::new(),
        Kind::Shared => "node_kind = \"shared\"\n".to_owned(),
        Kind::Personal(owner) => {
            format!("node_kind = \"personal\"\nowner_user_id = \"{owner}\"\n")
        }
    };
    format!(
        "node_id = \"{node_id}\"\ncontrol_plane_url = \"{}\"\n{tail}",
        url.text
    )
}

/// The value of the line `key = "value"`.
fn field<'a>(line: Option<&'a str>, key: &str) -> Option<&'a str> {
    line?
        .strip_prefix(key)?
        .strip_prefix(" = \"")?
        .strip_suffix('"')
}

/// Exactly the shapes of [`node_toml`]: the two old lines (kind unknown), three lines with
/// `shared`, four with `personal` and a valid owner. Everything else is `None`.
pub fn parse_node_toml(text: &str) -> Option<(Uuid, Url, Kind)> {
    let mut lines = text.strip_suffix('\n')?.split('\n');
    let node_id = Uuid::parse_str(field(lines.next(), "node_id")?).ok()?;
    let url = parse_url(field(lines.next(), "control_plane_url")?)?;
    let rest: Vec<&str> = lines.collect();
    let kind = match rest.as_slice() {
        [] => Kind::Unknown,
        [kind] if field(Some(kind), "node_kind") == Some("shared") => Kind::Shared,
        [kind, owner] if field(Some(kind), "node_kind") == Some("personal") => {
            Kind::Personal(owner_id(field(Some(owner), "owner_user_id")?)?)
        }
        _ => return None,
    };
    Some((node_id, url, kind))
}

#[cfg(test)]
pub mod testing {
    use std::os::unix::fs::DirBuilderExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A directory of mode 0700 under the temporary directory, removed on drop.
    pub struct TempDir(PathBuf);

    impl TempDir {
        pub fn new() -> Self {
            Self::under(&std::env::temp_dir())
        }

        /// Below `/tmp`, for a test that binds a Unix socket: its path holds about 100 bytes, and
        /// the temporary directory of macOS is long already.
        pub fn short() -> Self {
            Self::under(Path::new("/tmp"))
        }

        /// Next to the test binary: on Linux everyone can write the temporary directory, and no
        /// program may be under it.
        pub fn beside_the_tests() -> Self {
            Self::under(std::env::current_exe().unwrap().parent().unwrap())
        }

        fn under(parent: &Path) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = parent.join(format!(
                "wb-daemon-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&path)
                .unwrap();
            TempDir(path)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::testing::TempDir;
    use super::*;

    // The two case lists are those of `parse_gateway_url` in `wb-server/src/config.rs`.
    #[test]
    fn url_accepts_https_host_and_optional_port_only() {
        for (input, url, host, port) in [
            (
                "https://wb.example.com",
                "https://wb.example.com",
                "wb.example.com",
                None,
            ),
            (
                "HTTPS://WB.Example.COM:8443",
                "https://wb.example.com:8443",
                "wb.example.com",
                Some(8443),
            ),
            (
                "https://127.0.0.1:18443",
                "https://127.0.0.1:18443",
                "127.0.0.1",
                Some(18443),
            ),
            (
                "https://localhost:8443",
                "https://localhost:8443",
                "localhost",
                Some(8443),
            ),
            ("https://10.0.0.5", "https://10.0.0.5", "10.0.0.5", None),
        ] {
            let g = parse_url(input).unwrap_or_else(|| panic!("{input}"));
            assert_eq!(
                (g.text.as_str(), g.host.as_str(), g.port),
                (url, host, port),
                "{input}"
            );
        }
    }

    #[test]
    fn url_refuses_everything_else() {
        for input in [
            "http://wb.example.com",
            "http://127.0.0.1:8443",
            "wb.example.com:8443",
            "ftp://wb.example.com",
            "https://",
            "https://:8443",
            "https://wb.example.com/",
            "https://wb.example.com/app",
            "https://wb.example.com?x=1",
            "https://wb.example.com#zz9fr",
            "https://user:pw@wb.example.com",
            "https://user@wb.example.com",
            "https://wb.example.com:",
            "https://wb.example.com:0",
            "https://wb.example.com:65536",
            "https://wb.example.com:+443",
            "https://[::1]:8443",
            "https://wb example.com",
            "https://wb..example.com",
            "https://-wb.example.com",
            "https://wb.example.com\n",
            "https://wb.example.com\\app",
            "https://wb.example.com\"",
        ] {
            assert!(parse_url(input).is_none(), "{input:?}");
        }
    }

    #[test]
    fn root_is_refused() {
        assert!(check_user(0).is_err());
        assert!(check_user(501).is_ok());
    }

    #[test]
    fn a_directory_must_be_real_owned_and_closed() {
        assert_eq!(check_dir_meta(true, 501, 0o40700, 501), Ok(()));
        assert!(check_dir_meta(false, 501, 0o120700, 501).is_err());
        assert!(check_dir_meta(true, 502, 0o40700, 501).is_err());
        assert!(check_dir_meta(true, 0, 0o40700, 501).is_err());
        for bit in [0o040, 0o020, 0o010, 0o004, 0o002, 0o001] {
            assert!(
                check_dir_meta(true, 501, 0o40700 | bit, 501).is_err(),
                "{bit:o}"
            );
        }
    }

    #[test]
    fn data_dir_order_and_defaults() {
        let env = |pairs: &'static [(&str, &str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| OsString::from(v))
            }
        };
        let get = |flag: Option<&str>, pairs, macos| {
            data_dir(flag.map(PathBuf::from), &env(pairs), macos)
                .unwrap()
                .into_os_string()
        };
        const ALL: &[(&str, &str)] = &[
            ("WB_DAEMON_DATA_DIR", "/e"),
            ("HOME", "/h"),
            ("XDG_STATE_HOME", "/x"),
        ];
        assert_eq!(get(Some("/f/"), ALL, false), "/f");
        assert_eq!(get(None, ALL, false), "/e");
        assert_eq!(
            get(None, &[("HOME", "/h")], true),
            "/h/Library/Application Support/wb-daemon"
        );
        assert_eq!(
            get(None, &[("HOME", "/h"), ("XDG_STATE_HOME", "/x")], false),
            "/x/wb-daemon"
        );
        assert_eq!(
            get(None, &[("HOME", "/h")], false),
            "/h/.local/state/wb-daemon"
        );
        assert_eq!(get(None, &[], false), "/var/lib/wb-daemon");
        assert!(data_dir(None, &env(&[]), true).is_err());
        assert!(data_dir(Some(PathBuf::new()), &env(&[]), false).is_err());
    }

    #[test]
    fn a_complete_identity_new_wins_only_when_identity_is_missing() {
        let tmp = TempDir::new();
        let data = tmp.path();
        store(data, ["k", "c", "a", "n"]).unwrap();
        fs::rename(data.join(IDENTITY), data.join(IDENTITY_NEW)).unwrap();
        fs::remove_file(data.join(IDENTITY_NEW).join("node.toml")).unwrap();
        start_checks(data).unwrap();
        assert!(current(data).unwrap().is_none(), "incomplete: ignored");

        fs::write(data.join(IDENTITY_NEW).join("node.toml"), "n").unwrap();
        start_checks(data).unwrap();
        assert_eq!(current(data).unwrap(), Some(data.join(IDENTITY)));
        assert!(!data.join(IDENTITY_NEW).exists());
    }

    #[test]
    fn a_leftover_identity_old_is_closed_and_removed_at_the_next_start() {
        let tmp = TempDir::new();
        let data = tmp.path();
        let mode = |path: PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        // The crash point between the two renames of `store`.
        store(data, ["k", "c", "a", "n"]).unwrap();
        fs::rename(data.join(IDENTITY), data.join(IDENTITY_OLD)).unwrap();
        assert_eq!(mode(data.join(IDENTITY_OLD)), 0o700);
        for file in FILES {
            assert_eq!(mode(data.join(IDENTITY_OLD).join(file)), 0o600, "{file}");
        }
        // The crash point after the second rename.
        DirBuilder::new()
            .mode(0o700)
            .create(data.join(IDENTITY))
            .unwrap();

        let held = lock_enroll(data).unwrap();
        start_checks(data).unwrap();
        assert!(data.join(IDENTITY_OLD).exists(), "an enroll is running");
        drop(held);
        start_checks(data).unwrap();
        assert!(!data.join(IDENTITY_OLD).exists());
    }

    #[test]
    fn only_would_block_means_that_the_lock_is_held() {
        assert!(locked(Ok(())).unwrap());
        assert!(!locked(Err(rustix::io::Errno::WOULDBLOCK)).unwrap());
        assert!(locked(Err(rustix::io::Errno::NOLCK)).is_err());
    }

    #[test]
    fn a_lock_that_cannot_be_taken_is_reported_not_skipped() {
        let tmp = TempDir::new();
        fs::create_dir(tmp.path().join("enroll.lock")).unwrap();
        for result in [start_checks(tmp.path()), lock_enroll(tmp.path()).map(drop)] {
            let Err(Failure::Failed(message)) = result else {
                panic!("{result:?}");
            };
            assert!(message.contains("cannot lock enroll.lock: "), "{message}");
        }
    }

    /// The duplicate stands for a child between its start and its `exec`.
    #[test]
    fn a_dropped_lock_is_free_while_a_duplicate_of_its_descriptor_is_open() {
        let tmp = TempDir::new();
        let data = tmp.path();
        let run = lock_run(data).ok().unwrap();
        let child = run.0.try_clone().unwrap();
        drop(run);
        assert_eq!(daemon_process(data), "not running");
        drop(child);
        let enroll = lock_enroll(data).ok().unwrap();
        let child = enroll.0.try_clone().unwrap();
        drop(enroll);
        assert!(lock_enroll(data).is_ok());
        drop(child);
    }

    #[test]
    fn status_tells_whether_the_lock_is_held_and_run_waits_for_a_moment() {
        let tmp = TempDir::new();
        let data = tmp.path();
        assert_eq!(daemon_process(data), "not running");
        assert!(!present(&data.join("lock")).unwrap(), "status made a file");

        let held = lock_run(data).ok().unwrap();
        assert_eq!(daemon_process(data), "running");
        drop(held);
        assert_eq!(daemon_process(data), "not running");

        // Another `status` at the same moment holds the same kind of lock.
        let other = File::open(data.join("lock")).unwrap();
        rustix::fs::flock(&other, rustix::fs::FlockOperation::NonBlockingLockShared).unwrap();
        assert_eq!(daemon_process(data), "not running");
        // And a daemon that starts now takes the lock as soon as it is free.
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            drop(other);
        });
        assert!(lock_run(data).is_ok());
        release.join().unwrap();

        // A link to itself cannot be opened, also not by root.
        fs::remove_file(data.join("lock")).unwrap();
        std::os::unix::fs::symlink("lock", data.join("lock")).unwrap();
        assert_eq!(daemon_process(data), "unknown");
    }

    #[test]
    fn a_folder_of_the_supervisor_that_is_a_link_or_open_to_others_stops_the_start() {
        for name in ["work", "workers", "artifacts"] {
            let tmp = TempDir::new();
            let data = tmp.path();
            let folder = data.join(name);
            fs::create_dir(&folder).unwrap();
            for (mode, ok) in [(0o700, true), (0o750, false), (0o701, false)] {
                fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
                assert_eq!(start_checks(data).is_ok(), ok, "{name} {mode:o}");
            }
            fs::remove_dir(&folder).unwrap();
            std::os::unix::fs::symlink("elsewhere", &folder).unwrap();
            assert!(start_checks(data).is_err(), "{name}");
        }
    }

    #[test]
    fn a_spool_that_is_a_link_or_open_to_others_stops_the_start() {
        let tmp = TempDir::new();
        let data = tmp.path();
        let spool = data.join("spool");
        fs::create_dir(&spool).unwrap();
        for (mode, ok) in [(0o700, true), (0o750, false), (0o701, false)] {
            fs::set_permissions(&spool, fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(start_checks(data).is_ok(), ok, "{mode:o}");
        }
        fs::remove_dir(&spool).unwrap();
        std::os::unix::fs::symlink("elsewhere", &spool).unwrap();
        assert!(start_checks(data).is_err());
    }

    #[test]
    fn a_leftover_temporary_file_is_removed_and_never_followed() {
        let tmp = TempDir::new();
        let outside = tmp.path().join("outside");
        fs::write(&outside, "kept").unwrap();
        let dir = tmp.path();
        for round in ["a file", "a link"] {
            let left = dir.join(".state.json.tmp");
            match round {
                "a file" => fs::write(&left, "half").unwrap(),
                _ => std::os::unix::fs::symlink(&outside, &left).unwrap(),
            }
            write_file(dir, "state.json", round.as_bytes()).unwrap();
            assert_eq!(fs::read_to_string(dir.join("state.json")).unwrap(), round);
            assert!(!present(&left).unwrap());
        }
        assert_eq!(fs::read_to_string(outside).unwrap(), "kept");
    }

    #[test]
    fn a_missing_data_dir_is_created_closed() {
        let tmp = TempDir::new();
        let data = tmp.path().join("a/b");
        start_checks(&data).unwrap();
        assert_eq!(
            fs::metadata(&data).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    #[test]
    fn node_toml_round_trips_and_refuses_other_shapes() {
        let id = Uuid::from_u128(7);
        let owner = Uuid::from_u128(0x0195_c3a0_0000_7000_8000_0000_0000_0042);
        let url = parse_url("https://wb.example.com:8443").unwrap();
        for kind in [Kind::Unknown, Kind::Shared, Kind::Personal(owner)] {
            let text = node_toml(id, &url, kind);
            let (got, got_url, got_kind) = parse_node_toml(&text).unwrap();
            assert_eq!(
                (got, got_url.text.as_str(), got_kind),
                (id, "https://wb.example.com:8443", kind)
            );
            let lines = match kind {
                Kind::Unknown => 2,
                Kind::Shared => 3,
                Kind::Personal(_) => 4,
            };
            assert_eq!(text.lines().count(), lines, "{kind:?}");
            for bad in [
                text.trim_end().to_owned(),
                format!("{text}x = \"1\"\n"),
                text.replace(&id.to_string(), "../x"),
                text.replace("https://", "http://"),
            ] {
                assert!(parse_node_toml(&bad).is_none(), "{bad:?}");
            }
        }
    }

    /// The old file has two lines and reads as "kind unknown", never as `shared`.
    #[test]
    fn the_old_file_has_an_unknown_kind() {
        let old = "node_id = \"00000000-0000-0000-0000-000000000007\"\n\
                   control_plane_url = \"https://wb.example.com\"\n";
        let (_, _, kind) = parse_node_toml(old).unwrap();
        assert_eq!(kind, Kind::Unknown);
        assert_ne!(kind, Kind::Shared);
    }

    #[test]
    fn a_kind_line_that_is_not_one_of_the_three_shapes_is_refused() {
        let head = "node_id = \"00000000-0000-0000-0000-000000000007\"\n\
                    control_plane_url = \"https://wb.example.com\"\n";
        let owner = "0195c3a0-0000-7000-8000-000000000042";
        let personal = "node_kind = \"personal\"\n";
        let owned = |owner: &str| format!("owner_user_id = \"{owner}\"\n");
        let mut bad = vec![
            // A kind that is no word of the closed list, or a word in another case.
            "node_kind = \"admin\"\n".to_owned(),
            "node_kind = \"Shared\"\n".to_owned(),
            "node_kind = \"\"\n".to_owned(),
            // `personal` without an owner, `shared` with one.
            personal.to_owned(),
            format!("node_kind = \"shared\"\n{}", owned(owner)),
            // An owner without a kind, and the lines in another order.
            owned(owner),
            format!("{}{personal}", owned(owner)),
            // Five lines, and a fourth line that is no owner.
            format!("{personal}{}extra = \"1\"\n", owned(owner)),
            format!("{personal}other_user_id = \"{owner}\"\n"),
        ];
        // An owner that is no valid one: nil, empty, not a UUID, not in the canonical form.
        for owner in [
            "00000000-0000-0000-0000-000000000000",
            "",
            "not-a-uuid",
            "0195C3A0-0000-7000-8000-000000000042",
            "0195c3a0000070008000000000000042",
            "{0195c3a0-0000-7000-8000-000000000042}",
        ] {
            bad.push(format!("{personal}{}", owned(owner)));
        }
        for tail in bad {
            assert!(
                parse_node_toml(&format!("{head}{tail}")).is_none(),
                "{tail:?}"
            );
        }
        // Control: the same lines with a good owner pass.
        let good = parse_node_toml(&format!("{head}{personal}{}", owned(owner)));
        assert!(matches!(good, Some((_, _, Kind::Personal(o))) if o.to_string() == owner));
    }

    #[test]
    fn the_nil_owner_is_no_owner() {
        assert_eq!(owner_id("00000000-0000-0000-0000-000000000000"), None);
        assert!(owner_id("00000000-0000-0000-0000-000000000001").is_some());
    }
}
