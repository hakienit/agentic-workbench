//! Test-only switches (docs/specs/WB-008-tasks.md 2.2). This file is the only one that reads a
//! `WB_TEST_*` variable or `WB_FAILPOINTS`, and only with the feature `failpoints`: without it the
//! functions are constants and the names are not in the binary.

use std::ffi::OsString;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use uuid::Uuid;
use wb_proto::pb;

use crate::sandbox::Faults;
use crate::{Failure, spool};

#[cfg(all(feature = "failpoints", not(debug_assertions)))]
compile_error!("the failpoints feature is for debug and test builds only");

pub type Env<'a> = &'a dyn Fn(&str) -> Option<OsString>;

/// The version that `run` reports.
pub fn daemon_version(env: Env) -> String {
    #[cfg(feature = "failpoints")]
    if let Some(version) = env("WB_TEST_DAEMON_VERSION").and_then(|v| v.into_string().ok()) {
        return version;
    }
    let _ = env;
    env!("CARGO_PKG_VERSION").to_owned()
}

/// The fault of the launcher that the file of `WB_TEST_SANDBOX_FAULT_FILE` names, read at every
/// start of the launcher, the probe too (WB-010 part C, section 9). None in a normal build.
pub fn sandbox_faults(env: Env) -> Faults {
    #[cfg(feature = "failpoints")]
    if let Some(file) = env("WB_TEST_SANDBOX_FAULT_FILE")
        && let Ok(name) = std::fs::read_to_string(file)
    {
        return Faults::from_name(name.trim()).unwrap_or_default();
    }
    let _ = env;
    Faults::default()
}

/// `daemon.renew_discard` in `WB_FAILPOINTS`: every renewed certificate is dropped before anything
/// is written, and this line is printed.
pub fn renew_discard(env: Env) -> Option<&'static str> {
    #[cfg(feature = "failpoints")]
    if listed(env, "daemon.renew_discard") {
        return Some("the new certificate was discarded (failpoint)");
    }
    let _ = env;
    None
}

/// `WB_TEST_SPOOL_CAP_BYTES` replaces the cap of the spool.
pub fn spool_cap(env: Env) -> u64 {
    #[cfg(feature = "failpoints")]
    if let Some(bytes) = env("WB_TEST_SPOOL_CAP_BYTES").and_then(|v| v.to_str()?.parse().ok()) {
        return bytes;
    }
    let _ = env;
    spool::CAP
}

/// `WB_TEST_EMIT_EVENTS=<n>[:<payload bytes>]`: `n` invented `EXECUTION_FAILED` events of this
/// node, for the own stream, and the line to print once they are in the spool. The server files
/// them as not dispatched.
pub fn test_events(env: Env, node_id: Uuid) -> Option<(Vec<pb::PlatformEvent>, String)> {
    #[cfg(feature = "failpoints")]
    if let Some(value) = env("WB_TEST_EMIT_EVENTS").and_then(|v| v.into_string().ok()) {
        let (count, bytes) = value.split_once(':').unwrap_or((&value, "16"));
        let (count, bytes) = (count.parse::<usize>().ok()?, bytes.parse().ok()?);
        let events = (0..count).map(|_| invented(node_id, bytes)).collect();
        return Some((events, format!("{count} test events are in the spool")));
    }
    let _ = (env, node_id);
    None
}

#[cfg(feature = "failpoints")]
fn invented(node_id: Uuid, bytes: usize) -> pb::PlatformEvent {
    let id = || Some(Uuid::now_v7().to_string());
    let run = id();
    let error = pb::ErrorInfo {
        code: "worker.orphaned".to_owned(),
        message: "x".repeat(bytes),
    };
    let mut event = pb::PlatformEvent {
        event_id: Uuid::now_v7().to_string(),
        event_type: pb::EventType::ExecutionFailed.into(),
        schema_version: 1,
        organization_id: Uuid::now_v7().to_string(),
        workspace_id: id(),
        project_id: id(),
        // The correlation id of an event of a run is the run.
        correlation_id: run.clone().unwrap_or_default(),
        workflow_run_id: run,
        task_id: id(),
        execution_id: id(),
        node_id: Some(node_id.to_string()),
        fence: Some(1),
        source: Some(pb::EventSource {
            r#type: "daemon".to_owned(),
            id: node_id.to_string(),
        }),
        payload: Some(pb::platform_event::Payload::ExecutionFailed(
            pb::ExecutionFailedPayload {
                error: Some(error),
                ..Default::default()
            },
        )),
        ..Default::default()
    };
    let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
    event.occurred_at.get_or_insert_default().seconds = now.as_secs().cast_signed();
    event
}

/// The test feed (docs/specs/WB-010-tasks.md 10.1). No variant: a normal build cannot have one.
#[cfg(not(feature = "failpoints"))]
pub enum Feed {}

#[cfg(not(feature = "failpoints"))]
impl Feed {
    pub fn next(&mut self) -> io::Result<Option<pb::Command>> {
        match *self {}
    }

    /// Label and value of each secret that the daemon "knows".
    pub fn secrets(&self) -> Vec<(String, String)> {
        match *self {}
    }
}

/// The test feed: frames of 4 bytes of length, big-endian, and one C1 `Command`.
#[cfg(feature = "failpoints")]
pub struct Feed {
    /// Its cursor is the position that is kept in memory.
    file: std::fs::File,
    /// Read and not taken yet: an incomplete last frame waits here.
    read: Vec<u8>,
    secrets: Vec<(String, String)>,
    skip: bool,
    /// The folder of the daemon's executable.
    home: PathBuf,
}

/// The largest frame of the feed.
#[cfg(feature = "failpoints")]
const FRAME_MAX: usize = 4 << 20;

#[cfg(feature = "failpoints")]
impl Feed {
    /// The next command; `None` when the file has no whole frame left for now.
    pub fn next(&mut self) -> io::Result<Option<pb::Command>> {
        use std::io::Read as _;
        use wb_proto::Message as _;

        loop {
            if let Some((length, rest)) = self.read.split_first_chunk::<4>() {
                let length = u32::from_be_bytes(*length) as usize;
                if length > FRAME_MAX {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                if let Some(body) = rest.get(..length) {
                    let command = pb::Command::decode(body)
                        .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
                    self.read.drain(..4 + length);
                    return Ok(Some(command));
                }
            }
            let mut chunk = [0; 8192];
            match self.file.read(&mut chunk)? {
                0 => return Ok(None),
                n => self.read.extend_from_slice(&chunk[..n]),
            }
        }
    }

    /// Label and value of each secret that the daemon "knows".
    pub fn secrets(&self) -> Vec<(String, String)> {
        self.secrets.clone()
    }
}

/// A regular file of this user with mode 0600, opened without following a link.
#[cfg(feature = "failpoints")]
fn own_file(path: OsString) -> Result<std::fs::File, Failure> {
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};

    let refused = Failure::Usage(Some(
        "a file of the test feed must have an absolute path and be a regular file of this user \
         with mode 0600",
    ));
    let path = PathBuf::from(path);
    let flags = (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits();
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags.cast_signed())
        .open(&path);
    let euid = rustix::process::geteuid().as_raw();
    match file.and_then(|file| Ok((file.metadata()?, file))) {
        Ok((meta, file))
            if path.is_absolute()
                && meta.is_file()
                && meta.uid() == euid
                && meta.mode() & 0o7777 == 0o600 =>
        {
            Ok(file)
        }
        _ => Err(refused),
    }
}

/// Whether the resolved path of `binary` is `wb-fake-agent` in the folder `home`.
#[cfg(feature = "failpoints")]
fn is_fake_agent(binary: &Path, home: &Path) -> bool {
    std::fs::canonicalize(binary).is_ok_and(|resolved| resolved == home.join("wb-fake-agent"))
}

/// Looks at the path of the binary again, at each call.
#[cfg(feature = "failpoints")]
pub fn skip_isolation(feed: &Feed, binary: &Path) -> bool {
    feed.skip && is_fake_agent(binary, &feed.home)
}

/// The line for a start with isolation off.
pub fn skip_warning(feed: Option<&Feed>) -> Option<&'static str> {
    #[cfg(feature = "failpoints")]
    if feed.is_some_and(|feed| feed.skip) {
        return Some("warning: isolation is off (test build)");
    }
    let _ = feed;
    None
}

/// The two blocked targets of `Start`: a path below a folder that does not exist, and a loopback
/// port that was just closed. `None` in a normal build.
pub fn self_check_targets(attempt: &Path) -> Option<(PathBuf, SocketAddr)> {
    #[cfg(feature = "failpoints")]
    {
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .ok()?;
        Some((attempt.join("no-such-folder/target"), closed))
    }
    #[cfg(not(feature = "failpoints"))]
    {
        let _ = attempt;
        None
    }
}

/// The feed and its switches, or the refusal that ends the start with exit 2. `binaries`: every
/// configured agent binary. `None` in a normal build: nothing else starts a worker before M4.
pub fn feed(env: Env, binaries: &[PathBuf]) -> Result<Option<Feed>, Failure> {
    #[cfg(feature = "failpoints")]
    {
        use std::io::Read as _;

        let refused = |why| Err(Failure::Usage(Some(why)));
        let skip = env("WB_TEST_SKIP_ISOLATION").is_some_and(|v| v == "1");
        let worker = env("WB_TEST_WORKER_BIN");
        let secrets = env("WB_TEST_FEED_SECRETS");
        let Some(path) = env("WB_TEST_FEED") else {
            if skip || worker.is_some() || secrets.is_some() {
                return refused("a test switch of the supervisor needs WB_TEST_FEED");
            }
            return Ok(None);
        };
        if worker.is_some_and(|path| !Path::new(&path).is_absolute()) {
            return refused("WB_TEST_WORKER_BIN must be an absolute path");
        }
        let file = own_file(path)?;
        let secrets = match secrets {
            None => Vec::new(),
            Some(path) => {
                let mut text = Vec::new();
                let read = own_file(path)?.take(1 << 20).read_to_end(&mut text);
                let map: Option<std::collections::BTreeMap<String, String>> =
                    read.ok().and_then(|_| serde_json::from_slice(&text).ok());
                let Some(map) = map else {
                    return refused("the secrets of the test feed are no JSON object of strings");
                };
                let secrets: Vec<(String, String)> = map.into_iter().collect();
                // A short one would destroy normal text: never ignored.
                if wb_domain::redact::Redactor::with_secrets(secrets.clone()).is_err() {
                    return refused("a secret of the test feed is too short to redact");
                }
                secrets
            }
        };
        let exe = std::env::current_exe().and_then(std::fs::canonicalize);
        let Some(home) = exe.ok().and_then(|exe| exe.parent().map(Path::to_owned)) else {
            return Err(Failure::Failed(
                "cannot find the daemon's own folder".to_owned(),
            ));
        };
        if skip && !binaries.iter().all(|b| is_fake_agent(b, &home)) {
            return refused(
                "WB_TEST_SKIP_ISOLATION needs every agent binary to be the wb-fake-agent next to \
                 the daemon",
            );
        }
        Ok(Some(Feed {
            file,
            read: Vec::new(),
            secrets,
            skip,
            home,
        }))
    }
    #[cfg(not(feature = "failpoints"))]
    {
        let _ = (env, binaries);
        Ok(None)
    }
}

/// Another worker than the one next to the daemon, for tests.
pub fn worker_bin(env: Env) -> Option<PathBuf> {
    #[cfg(feature = "failpoints")]
    if let Some(path) = env("WB_TEST_WORKER_BIN") {
        return Some(path.into());
    }
    let _ = env;
    None
}

/// The sleep before each `fsync` of the spool.
pub fn disk_delay(env: Env) -> Duration {
    #[cfg(feature = "failpoints")]
    if let Some(ms) = env("WB_TEST_DISK_DELAY_MS").and_then(|v| v.to_str()?.parse().ok()) {
        return Duration::from_millis(ms);
    }
    let _ = env;
    Duration::ZERO
}

/// A place where a test build kills itself. An enum, so that no name stands in a normal build.
#[derive(Clone, Copy)]
pub enum Point {
    AfterExitHandled,
    CrashInWorkspacePrep,
}

/// The two places where a test build waits for the test, so that it can look at the process table
/// before anything is read or deleted (WB-010 part C, section 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// Before the first evidence file is copied.
    Evidence,
    /// Before the first deletion in a workspace.
    Delete,
}

#[cfg(test)]
thread_local! {
    /// The stops that this thread has passed.
    pub static PASSED: std::cell::RefCell<Vec<Stop>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// With `WB_TEST_STOP_DIR` the daemon makes the file `<folder>/<name>` and waits for
/// `<folder>/<name>.go`.
pub fn stop(at: Stop) {
    #[cfg(test)]
    PASSED.with_borrow_mut(|passed| passed.push(at));
    #[cfg(feature = "failpoints")]
    if let Some(dir) = std::env::var_os("WB_TEST_STOP_DIR") {
        wait_in(Path::new(&dir), at);
    }
    let _ = at;
}

#[cfg(feature = "failpoints")]
fn wait_in(dir: &Path, at: Stop) {
    let name = match at {
        Stop::Evidence => "evidence",
        Stop::Delete => "delete",
    };
    if std::fs::write(dir.join(name), "").is_err() {
        return;
    }
    let go = dir.join(format!("{name}.go"));
    // A test that is gone takes its folder with it, and holds nothing up.
    while !go.exists() && dir.exists() {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The switches of the worker, as its `failpoints` build knows them. Read them through `black_box`:
/// an optimized build would else handle them as numbers, and the search of a release build for the
/// names (scripts/switch-texts.sh) would not find them even where they are.
#[cfg(feature = "failpoints")]
pub const WORKER_SWITCHES: [&str; 3] = [
    "--failpoint-skip-self-check",
    "--failpoint-keep-dumpable",
    "--failpoint-no-filter",
];

/// What the daemon tells the worker after `run --id <id>` when it starts it without the sandbox:
/// the worker then leaves out the checks of it. A normal build never does that.
pub fn worker_switches(isolation_off: bool) -> &'static [&'static str] {
    #[cfg(feature = "failpoints")]
    if isolation_off {
        return &std::hint::black_box(&WORKER_SWITCHES)[..1];
    }
    let _ = isolation_off;
    &[]
}

/// Whether `rest` is only what may follow `run --id <id>` of a worker that the search of a start
/// takes for one: nothing, and in a test build the known switches.
#[cfg(any(target_os = "linux", test))]
pub fn only_worker_switches(rest: &[&[u8]]) -> bool {
    #[cfg(feature = "failpoints")]
    {
        let known = std::hint::black_box(&WORKER_SWITCHES);
        rest.iter()
            .all(|arg| known.iter().any(|name| name.as_bytes() == *arg))
    }
    #[cfg(not(feature = "failpoints"))]
    {
        rest.is_empty()
    }
}

/// Sends SIGKILL to the daemon itself when `WB_FAILPOINTS` names `point`; else nothing.
pub fn hit(point: Point) {
    #[cfg(feature = "failpoints")]
    {
        let name = match point {
            Point::AfterExitHandled => "daemon.after_exit_handled",
            Point::CrashInWorkspacePrep => "daemon.crash_in_workspace_prep",
        };
        if listed(&|n| std::env::var_os(n), name) {
            let me = rustix::process::getpid();
            if rustix::process::kill_process(me, rustix::process::Signal::KILL).is_ok() {
                // With more than one thread `kill` can return before the process is gone.
                loop {
                    std::thread::park();
                }
            }
        }
    }
    let _ = point;
}

/// Whether `WB_FAILPOINTS`, a list with commas, holds `name`.
#[cfg(feature = "failpoints")]
fn listed(env: Env, name: &str) -> bool {
    env("WB_FAILPOINTS")
        .and_then(|v| v.into_string().ok())
        .is_some_and(|v| v.split(',').any(|listed| listed == name))
}

/// Interval and timeout of the HTTP/2 keepalive (ADR-0002).
pub fn keepalive(env: Env) -> (Duration, Duration) {
    #[cfg(feature = "failpoints")]
    if let Some(ms) = env("WB_TEST_KEEPALIVE_MS")
        .and_then(|v| v.to_str()?.parse().ok())
        .filter(|ms| *ms > 0)
    {
        return (Duration::from_millis(ms), Duration::from_millis(ms));
    }
    let _ = env;
    (Duration::from_secs(60), Duration::from_secs(20))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(name: &str) -> Option<OsString> {
        Some(OsString::from(if name.ends_with("MS") {
            "250"
        } else {
            "0.0.9"
        }))
    }

    #[test]
    #[cfg(not(feature = "failpoints"))]
    fn a_default_build_ignores_the_environment() {
        assert_eq!(daemon_version(&set), env!("CARGO_PKG_VERSION"));
        assert_eq!(keepalive(&set).0, Duration::from_secs(60));
        let names = |_: &str| Some(OsString::from("daemon.renew_discard"));
        assert_eq!(renew_discard(&names), None);
        let all = |_: &str| Some(OsString::from("3:10"));
        assert_eq!(spool_cap(&all), spool::CAP);
        assert!(test_events(&all, Uuid::nil()).is_none());
        let path = |_: &str| Some(OsString::from("/nowhere"));
        assert!(matches!(feed(&path, &[]), Ok(None)));
        assert_eq!(worker_bin(&path), None);
        assert_eq!(disk_delay(&set), Duration::ZERO);
        assert_eq!(skip_warning(None), None);
        assert!(self_check_targets(Path::new("/nowhere")).is_none());
    }

    #[test]
    #[cfg(feature = "failpoints")]
    fn a_failpoints_build_takes_the_two_variables() {
        assert_eq!(daemon_version(&set), "0.0.9");
        let quarter = Duration::from_millis(250);
        assert_eq!(keepalive(&set), (quarter, quarter));
        assert_eq!(keepalive(&|_| None).0, Duration::from_secs(60));
        let list = |names: &'static str| move |_: &str| Some(OsString::from(names));
        assert!(renew_discard(&list("x,daemon.renew_discard")).is_some());
        assert_eq!(renew_discard(&list("daemon.renew_discard2")), None);
        assert_eq!(renew_discard(&|_| None), None);
        let text = |value: &'static str| move |_: &str| Some(OsString::from(value));
        assert_eq!(spool_cap(&text("7")), 7);
        assert_eq!(spool_cap(&|_| None), spool::CAP);
        let count = |value| test_events(&text(value), Uuid::nil()).map(|e| e.0.len());
        assert_eq!(
            (count("3"), count("2:5"), count("x"), count("1:x")),
            (Some(3), Some(2), None, None)
        );
        assert!(test_events(&|_| None, Uuid::nil()).is_none());
    }

    /// Every source file of this crate, this one excepted.
    #[test]
    fn no_other_file_names_a_test_variable() {
        let names = [concat!("WB_", "TEST_"), concat!("WB_", "FAILPOINTS")];
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let (mut folders, mut read) = (vec![src.clone()], Vec::new());
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if path != src.join("failpoint.rs") {
                    let source = std::fs::read_to_string(&path).unwrap();
                    for name in names {
                        assert!(!source.contains(name), "{}: {name}", path.display());
                    }
                    read.push(path);
                }
            }
        }
        for file in ["main.rs", "session.rs", "supervisor/mod.rs"] {
            assert!(read.contains(&src.join(file)), "{file} was not read");
        }
    }

    #[cfg(feature = "failpoints")]
    mod supervisor_switches {
        use std::fs::{self, Permissions};
        use std::io::Write as _;
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        use std::os::unix::process::ExitStatusExt as _;

        use wb_proto::Message as _;

        use super::*;
        use crate::identity::testing::TempDir;

        fn private(path: &Path, bytes: &[u8]) -> PathBuf {
            fs::write(path, bytes).unwrap();
            fs::set_permissions(path, Permissions::from_mode(0o600)).unwrap();
            path.to_owned()
        }

        /// `feed` with these variables, given without their common start.
        fn start(set: &[(&str, &Path)], binaries: &[PathBuf]) -> Result<Option<Feed>, Failure> {
            let env = |name: &str| {
                let short = name.strip_prefix("WB_TEST_")?;
                let found = set.iter().find(|(key, _)| *key == short);
                found.map(|(_, value)| value.as_os_str().to_owned())
            };
            feed(&env, binaries)
        }

        fn refused(set: &[(&str, &Path)], binaries: &[PathBuf]) -> bool {
            matches!(start(set, binaries), Err(Failure::Usage(Some(_))))
        }

        #[test]
        fn a_switch_without_the_feed_is_refused() {
            let one = Path::new("1");
            assert!(matches!(start(&[], &[]), Ok(None)));
            for name in ["SKIP_ISOLATION", "WORKER_BIN", "FEED_SECRETS"] {
                assert!(refused(&[(name, one)], &[]), "{name}");
            }
        }

        #[test]
        fn the_feed_and_the_secrets_are_private_files_of_this_user() {
            let tmp = TempDir::new();
            let good = private(&tmp.path().join("feed"), b"");
            assert!(start(&[("FEED", &good)], &[]).unwrap().is_some());
            let wide = private(&tmp.path().join("wide"), b"{}");
            fs::set_permissions(&wide, Permissions::from_mode(0o644)).unwrap();
            let link = tmp.path().join("link");
            symlink(&good, &link).unwrap();
            let relative = Path::new("feed");
            let missing = tmp.path().join("missing");
            for bad in [
                &wide,
                &link,
                &missing,
                &tmp.path().to_owned(),
                &relative.to_owned(),
            ] {
                assert!(refused(&[("FEED", bad)], &[]), "{}", bad.display());
                let secrets = [("FEED", good.as_path()), ("FEED_SECRETS", bad)];
                assert!(refused(&secrets, &[]), "{}", bad.display());
            }
            assert!(refused(&[("FEED", &good), ("WORKER_BIN", relative)], &[]));
        }

        #[test]
        fn the_secrets_are_read_and_a_short_one_is_refused() {
            let tmp = TempDir::new();
            let feed_file = private(&tmp.path().join("feed"), b"");
            let with = |text: &[u8]| {
                let path = private(&tmp.path().join("secrets"), text);
                start(&[("FEED", &feed_file), ("FEED_SECRETS", &path)], &[])
            };
            let feed = with(br#"{"ref-1":"long-enough-value"}"#).unwrap().unwrap();
            assert_eq!(
                feed.secrets(),
                [("ref-1".to_owned(), "long-enough-value".to_owned())]
            );
            for bad in [&br#"{"ref-1":"short"}"#[..], b"[]", br#"{"a":1}"#, b"{"] {
                let Err(Failure::Usage(Some(why))) = with(bad) else {
                    panic!("accepted");
                };
                assert!(!why.contains("short\""), "{why}");
            }
        }

        #[test]
        fn isolation_is_skipped_only_for_the_fake_agent_next_to_the_daemon() {
            let tmp = TempDir::new();
            let home = fs::canonicalize(tmp.path()).unwrap();
            let fake = private(&home.join("wb-fake-agent"), b"");
            let other = private(&home.join("claude"), b"");
            fs::create_dir(home.join("elsewhere")).unwrap();
            let far = private(&home.join("elsewhere/wb-fake-agent"), b"");
            let link = home.join("link");
            symlink(&fake, &link).unwrap();
            assert!(is_fake_agent(&fake, &home) && is_fake_agent(&link, &home));
            for binary in [&other, &far, &home.join("missing")] {
                assert!(!is_fake_agent(binary, &home), "{}", binary.display());
            }

            // At the start: the folder is that of this test program.
            let feed_file = private(&home.join("feed"), b"");
            let set = [
                ("FEED", feed_file.as_path()),
                ("SKIP_ISOLATION", Path::new("1")),
            ];
            assert!(start(&set, &[]).unwrap().is_some());
            for binary in [other, far, fake] {
                let one = std::slice::from_ref(&binary);
                assert!(refused(&set, one), "{}", binary.display());
            }

            // And again at each call: the binary can be replaced while the daemon runs.
            let mut feed = start(&set, &[]).unwrap().unwrap();
            assert!(skip_warning(Some(&feed)).is_some());
            feed.home.clone_from(&home);
            assert!(skip_isolation(&feed, &link));
            fs::remove_file(&link).unwrap();
            symlink(home.join("claude"), &link).unwrap();
            assert!(!skip_isolation(&feed, &link));
            feed.skip = false;
            assert!(!skip_isolation(&feed, &home.join("wb-fake-agent")));
            assert_eq!(skip_warning(Some(&feed)), None);
        }

        #[test]
        fn a_half_frame_waits_and_a_frame_that_is_no_command_is_an_error() {
            let tmp = TempDir::new();
            let path = private(&tmp.path().join("feed"), b"");
            let mut feed = start(&[("FEED", &path)], &[]).unwrap().unwrap();
            let mut append = fs::OpenOptions::new().append(true).open(&path).unwrap();
            let command = pb::Command {
                command_id: "c".repeat(20_000),
                ..Default::default()
            };
            let body = command.encode_to_vec();
            let mut frame = u32::try_from(body.len()).unwrap().to_be_bytes().to_vec();
            frame.extend(&body);
            assert_eq!(feed.next().unwrap(), None);
            for (part, whole) in [
                (&frame[..2], false),
                (&frame[2..9], false),
                (&frame[9..], true),
            ] {
                append.write_all(part).unwrap();
                assert_eq!(feed.next().unwrap(), whole.then(|| command.clone()));
            }
            // Two at once come one at a time.
            append
                .write_all(&[&frame[..], &frame[..]].concat())
                .unwrap();
            assert!(feed.next().unwrap().is_some() && feed.next().unwrap().is_some());
            assert_eq!(feed.next().unwrap(), None);
            append.write_all(&[0, 0, 0, 1, 0xff]).unwrap();
            assert_eq!(feed.next().unwrap_err().kind(), io::ErrorKind::InvalidData);
            let mut large = start(
                &[("FEED", &private(&tmp.path().join("big"), &[1, 0, 0, 0]))],
                &[],
            )
            .unwrap()
            .unwrap();
            assert_eq!(large.next().unwrap_err().kind(), io::ErrorKind::InvalidData);
        }

        #[test]
        fn the_targets_of_the_self_check_are_blocked() {
            let tmp = TempDir::new();
            let (path, address) = self_check_targets(tmp.path()).unwrap();
            assert!(path.starts_with(tmp.path()) && !path.parent().unwrap().exists());
            assert!(address.ip().is_loopback() && address.port() != 0);
            // A test that runs beside this one can take the free port: try more than once.
            let refused = || {
                let (_, address) = self_check_targets(tmp.path()).unwrap();
                std::net::TcpStream::connect(address).is_err()
            };
            assert!((0..3).any(|_| refused()));
        }

        /// A run of its own: the process ends by SIGKILL.
        #[test]
        fn a_listed_point_kills_and_no_other_does() {
            const CHILD: &str = "DAEMON_HIT_CHILD";
            if std::env::var_os(CHILD).is_some() {
                hit(Point::AfterExitHandled);
                std::process::exit(0);
            }
            let name = std::thread::current().name().unwrap().to_owned();
            let ended = |points: &str| {
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", &name])
                    .env(CHILD, "1")
                    .env("WB_FAILPOINTS", points)
                    .output()
                    .unwrap()
                    .status
            };
            assert_eq!(ended("x,daemon.after_exit_handled").signal(), Some(9));
            assert_eq!(ended("daemon.crash_in_workspace_prep").code(), Some(0));
        }
    }

    /// Only the `failpoints` build reads the file, at every call.
    #[test]
    fn a_fault_of_the_launcher_is_named_by_a_file() {
        let tmp = crate::identity::testing::TempDir::new();
        let file = tmp.path().join("fault");
        let env = |name: &str| {
            (name == "WB_TEST_SANDBOX_FAULT_FILE").then(|| file.clone().into_os_string())
        };
        assert_eq!(sandbox_faults(&env), Faults::default());
        std::fs::write(&file, "drop_deny\n").unwrap();
        let named = sandbox_faults(&env);
        #[cfg(feature = "failpoints")]
        assert_eq!(named, Faults::DROP_DENY);
        #[cfg(not(feature = "failpoints"))]
        assert_eq!(named, Faults::default());
    }
}
