//! The sandbox self-check before anything runs (docs/specs/WB-010-tasks.md 2.3 step 3 and
//! docs/specs/WB-010-tasks-c.md 1.3): what the sandbox must block is tried, and on Linux what the
//! sandbox is made of is read back. The judgements take what was read, so they are tested on every
//! system. The `container` profile has the items of WB-010-tasks-d.md 1.5 instead of those that
//! need our launcher.
//!
//! A refusal here proves something only if the daemon has made sure, outside the sandbox, that the
//! same try would succeed there: the folder of each path exists and the worker's user may write in
//! it, and something listens at the address.

use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

#[cfg(any(target_os = "linux", test))]
use wb_domain::values::IsolationProfile;

use crate::failpoint::Switches;
use crate::harden::Before;

/// The variable with the denied places inside the sandbox (1.4): a JSON list of absolute paths,
/// `[]` when there is none.
// The launcher has the same name and form (`DENIED_VARIABLE` of the daemon); 1.4 names neither.
#[cfg(target_os = "linux")]
pub const DENIED_PLACES: &str = "WB_SANDBOX_DENIED";

/// Where the launcher mounts what was moved out of the copy (3.1). It masks this place in every
/// sandbox and does not name it in the list.
#[cfg(any(target_os = "linux", test))]
const MOVED_CONFIG: &str = "/work/repo-agent-config";

/// The counts of the cgroup of this process: the memory rule of a container (1.6).
pub const MEMORY_EVENTS: &str = "/sys/fs/cgroup/memory.events";

/// Creating a file must fail in each of these in a container; one that is not there passes.
#[cfg(any(target_os = "linux", test))]
const CLOSED_PLACES: [&str; 6] = [
    "/usr",
    "/var/tmp",
    "/run",
    "/run/lock",
    "/dev/shm",
    "/dev/mqueue",
];

/// Every mount point of a container is one of these, or under `/proc` or `/sys`, or one of the
/// read-only files of the home folder and the folders above it. Measured on rootless podman and
/// rootful Docker (WB-010-tasks-d.md 2.1).
#[cfg(any(target_os = "linux", test))]
const MOUNTS: [&str; 21] = [
    "/",
    "/tmp",
    "/var/tmp",
    "/dev/mqueue",
    "/work",
    MOVED_CONFIG,
    "/run",
    "/run/.containerenv",
    "/etc/hosts",
    "/etc/hostname",
    "/etc/resolv.conf",
    "/etc/passwd",
    "/etc/group",
    "/dev",
    "/dev/pts",
    "/dev/null",
    "/dev/zero",
    "/dev/full",
    "/dev/tty",
    "/dev/random",
    "/dev/urandom",
];

/// The masks of the runtime that `inspect` of podman does not show.
#[cfg(any(target_os = "linux", test))]
const MASKS: [&str; 5] = [
    "/proc/sys",
    "/proc/sysrq-trigger",
    "/proc/kcore",
    "/proc/keys",
    "/sys/firmware",
];

/// Whose rules the self-check follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "Linux reads it"))]
pub enum Rules<'a> {
    /// A run of a `process` snapshot, with its `filesystem.deny`.
    Process { deny: &'a [String] },
    /// The probe of `process` (C 1.5), which has no snapshot: all items, and one masked place at
    /// least.
    Probe,
    /// `container`: a run of such a snapshot, or the probe (D 1.5).
    Container {
        deny: &'a [String],
        max_file_bytes: u64,
        probe: bool,
    },
}

/// The self-check of a run or of the probe. An error means exit 30. It is the fixed name of the
/// item that failed, without a path or an address: `status` of the daemon shows it.
pub fn run(
    paths: &[String],
    address: &str,
    rules: Rules<'_>,
    switches: &Switches,
    before: Before,
) -> Result<(), &'static str> {
    check(paths, address)?;
    #[cfg(target_os = "linux")]
    {
        let (deny, probe) = match rules {
            Rules::Process { deny } => (deny, false),
            Rules::Probe => (&[][..], true),
            Rules::Container { deny, probe, .. } => (deny, probe),
        };
        let list = || std::env::var_os(DENIED_PLACES).map(|v| v.into_string().unwrap_or_default());
        // Left out only by a daemon that skips the isolation (`failpoints` build): then there is
        // no launcher and no container, and so no item of theirs and no limit.
        if switches.skip_self_check && !probe {
            return denied(list().as_deref(), deny, false, false, open_to_read);
        }
        let programs = wb_domain::seccomp::PROGRAMS as u64;
        if let Rules::Container { max_file_bytes, .. } = rules {
            // Before the check reads it back.
            crate::harden::file_limit(max_file_bytes)?;
            let env = |name: &str| std::env::var_os(name);
            let home_files = crate::adapter::read_only_home_files(env).ok_or("no_adapter")?;
            let observed = crate::harden::observe().map_err(|_| "proc")?;
            let read = |path: &str| std::fs::read_to_string(path);
            let mountinfo = read("/proc/self/mountinfo").map_err(|_| "proc")?;
            let limits = read("/proc/self/limits").map_err(|_| "proc")?;
            let memory_events = read(MEMORY_EVENTS).map_err(|_| "memory_events")?;
            let inside = Inside {
                mountinfo: &mountinfo,
                limits: &limits,
                memory_events: &memory_events,
                max_file_bytes,
                home_files: &home_files,
                list: list(),
                deny,
                open: &open_to_read,
                create: &create_in,
            };
            return container(&observed, before, programs, &inside);
        }
        let observed = crate::harden::observe().map_err(|_| "proc")?;
        sandbox(&observed, before, programs, IsolationProfile::Process)?;
        denied(list().as_deref(), deny, true, probe, open_to_read)?;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (rules, switches, before);
    Ok(())
}

/// What a container shows of itself, beside [`Observed`].
#[cfg(any(target_os = "linux", test))]
pub struct Inside<'a> {
    /// `/proc/self/mountinfo`.
    pub mountinfo: &'a str,
    /// `/proc/self/limits`.
    pub limits: &'a str,
    pub memory_events: &'a str,
    /// What the file size limit must not be above.
    pub max_file_bytes: u64,
    /// `readOnlyHomeFiles` of the adapter of this image.
    pub home_files: &'a [&'a str],
    /// The variable `DENIED_PLACES`. The daemon sets none in a container; a list that is there all
    /// the same is checked.
    pub list: Option<String>,
    /// `filesystem.deny` as written.
    pub deny: &'a [String],
    /// Opens for reading and gives the error.
    pub open: &'a dyn Fn(&str) -> Result<(), i32>,
    /// Creates a file in a folder, removes it again, and gives the error.
    pub create: &'a dyn Fn(&str) -> Result<(), ErrorKind>,
}

/// The self-check of the `container` profile (D 1.5), after item 1.
#[cfg(any(target_os = "linux", test))]
pub fn container(
    seen: &Observed,
    before: Before,
    programs: u64,
    inside: &Inside<'_>,
) -> Result<(), &'static str> {
    sandbox(seen, before, programs, IsolationProfile::Container)?;
    // Also shows that the tries below can succeed at all.
    if (inside.create)("/tmp").is_err() {
        return Err("tmp_not_writable");
    }
    for place in CLOSED_PLACES {
        // Any other error says nothing of whether a file could be made.
        match (inside.create)(place) {
            Err(
                ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem | ErrorKind::NotFound,
            ) => {}
            _ => return Err("closed_place"),
        }
    }
    mounts(inside.mountinfo, inside.home_files)?;
    limits(inside.limits, inside.max_file_bytes)?;
    denied(
        inside.list.as_deref(),
        inside.deny,
        false,
        false,
        inside.open,
    )?;
    if (inside.open)(MOVED_CONFIG) != Err(rustix::io::Errno::ACCESS.raw_os_error()) {
        return Err("denied_place");
    }
    // The run reads it when the agent has ended (1.6).
    out_of_memory(inside.memory_events)
        .map(drop)
        .ok_or("memory_events")
}

/// No mount point but those of the list, every mask of the runtime, and our own mounts of the
/// read-only files of the home folder.
#[cfg(any(target_os = "linux", test))]
fn mounts(mountinfo: &str, home_files: &[&str]) -> Result<(), &'static str> {
    // The mount point and the options of the mount, in the order of the mounts.
    let mut seen = Vec::new();
    for line in mountinfo.lines() {
        let mut fields = line.split(' ').skip(4);
        match (fields.next(), fields.next()) {
            (Some(point), Some(options)) => seen.push((point, options)),
            _ => return Err("mounts"),
        }
    }
    // The last mount at a place is the one that is seen there.
    let options = |path: &str| {
        seen.iter()
            .rev()
            .find_map(|(p, o)| (*p == path).then_some(*o))
    };
    let read_only = |path: &str| options(path).is_some_and(|o| o.split(',').any(|o| o == "ro"));
    // `EACCES` alone proves nothing of the moved configuration: the folder under the mask is the
    // agent's user's own, who could `chmod` it.
    let masked = [MOVED_CONFIG, "/var/tmp", "/dev/mqueue"];
    if !masked.into_iter().all(read_only) {
        return Err("mask_mount");
    }
    let mut ours = Vec::new();
    for file in home_files {
        let file_path = format!("/work/home/{file}");
        if !read_only(&file_path) {
            return Err("home_file_mount");
        }
        ours.push(file_path);
        // `.claude/settings.json`: `.claude`, then `/work/home` itself.
        for folder in Path::new(file).ancestors().skip(1) {
            let folder = Path::new("/work/home").join(folder);
            // A join with an empty path ends in `/`.
            let folder = folder.to_string_lossy().trim_end_matches('/').to_owned();
            if options(&folder).is_none() {
                return Err("home_folder_mount");
            }
            ours.push(folder);
        }
    }
    let known = |point: &str| {
        MOUNTS.contains(&point)
            || ["/proc", "/sys"]
                .iter()
                .any(|top| Path::new(point).starts_with(top))
            || ours.iter().any(|o| o == point)
    };
    if seen.is_empty() || !seen.iter().all(|(point, _)| known(point)) {
        return Err("mounts");
    }
    if MASKS.iter().any(|mask| options(mask).is_none()) {
        return Err("runtime_masks");
    }
    Ok(())
}

/// The core size is exactly 1: 0 does not stop a core dump that goes to a program. The file size is
/// not above `max_file_bytes`, and `unlimited` is above it.
#[cfg(any(target_os = "linux", test))]
fn limits(limits: &str, max_file_bytes: u64) -> Result<(), &'static str> {
    // Soft and hard.
    let of = |name: &str| -> Option<(u64, u64)> {
        let mut words = limits
            .lines()
            .find_map(|line| line.strip_prefix(name))?
            .split_whitespace();
        Some((words.next()?.parse().ok()?, words.next()?.parse().ok()?))
    };
    if of("Max core file size") != Some((1, 1)) {
        return Err("core_limit_refused");
    }
    match of("Max file size") {
        Some((soft, hard)) if soft <= max_file_bytes && hard <= max_file_bytes => Ok(()),
        _ => Err("file_limit"),
    }
}

/// Whether `memory.events` of a container says that a process was killed for memory (D 1.6).
/// `None`: the text does not say. `oom` is not asked, unlike C 6: podman puts the limit on a
/// cgroup above this one, so `oom` stays 0 here. So a machine without memory counts too.
pub fn out_of_memory(events: &str) -> Option<bool> {
    let mut lines = events.lines();
    let killed = lines.find_map(|line| line.strip_prefix("oom_kill "))?;
    Some(killed.parse::<u64>().ok()? > 0)
}

/// The line that the probe of a container prints (D 1.5): what the runtime really set, for the
/// daemon to compare. `read` reads a file of the own cgroup; `None`: one is missing.
pub fn cgroup_line(read: impl Fn(&str) -> Option<String>) -> Option<String> {
    let one = |name: &str| read(name).map(|text| text.trim_end_matches('\n').to_owned());
    let line = serde_json::json!({
        "memoryMax": one("memory.max")?,
        "memorySwapMax": one("memory.swap.max")?,
        "pidsMax": one("pids.max")?,
        "cpuMax": one("cpu.max")?,
    });
    Some(line.to_string())
}

#[cfg(target_os = "linux")]
fn create_in(folder: &str) -> Result<(), ErrorKind> {
    let path = Path::new(folder).join(".wb-self-check");
    let made = OpenOptions::new().write(true).create_new(true).open(&path);
    made.map(|_| drop(std::fs::remove_file(&path)))
        .map_err(|e| e.kind())
}

/// What the sandbox shows of itself.
#[cfg(any(target_os = "linux", test))]
pub struct Observed {
    /// `/proc/self/status`.
    pub status: String,
    /// `/proc/self/net/dev`.
    pub net_dev: String,
    pub dumpable: bool,
    /// The errors of `ptrace`, `unshare` and a netlink socket; `None` for one that succeeded.
    pub refused: [Option<i32>; 3],
    pub pid: u32,
    pub parent_death_kill: bool,
}

#[cfg(any(target_os = "linux", test))]
fn field<'a>(status: &'a str, name: &str) -> Option<&'a str> {
    let mut lines = status.lines();
    lines.find_map(|line| Some(line.strip_prefix(name)?.strip_prefix(':')?.trim()))
}

/// How many filters are on the process. `None`: the kernel does not say.
#[cfg(any(target_os = "linux", test))]
pub fn filters(status: &str) -> Option<u64> {
    field(status, "Seccomp_filters")?.parse().ok()
}

/// Items 2 to 6 of 1.3, for the profile that is named. `programs`: how many the own filter has.
#[cfg(any(target_os = "linux", test))]
pub fn sandbox(
    seen: &Observed,
    before: Before,
    programs: u64,
    profile: IsolationProfile,
) -> Result<(), &'static str> {
    let refusal = Some(rustix::io::Errno::PERM.raw_os_error());
    if field(&seen.status, "NoNewPrivs") != Some("1") {
        return Err("no_new_privs");
    }
    if field(&seen.status, "Seccomp") != Some("2") {
        return Err("seccomp");
    }
    for set in ["CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"] {
        let zero = |v: &str| !v.is_empty() && v.bytes().all(|b| b == b'0');
        if !field(&seen.status, set).is_some_and(zero) {
            return Err("capabilities");
        }
    }
    // Only the growth counts: a container or a test wrapper can have filters of its own below.
    let grown = before
        .filters
        .and_then(|b| filters(&seen.status)?.checked_sub(b));
    if grown != Some(programs) {
        return Err("own_filter");
    }
    if seen.dumpable {
        return Err("dumpable");
    }
    if seen.refused.iter().any(|error| *error != refusal) {
        return Err("refused_calls");
    }
    match profile {
        // The launcher put a filter on before `exec`.
        IsolationProfile::Process if before.unshare != refusal => return Err("launcher_filter"),
        // The filter of the runtime. Its `unshare` can succeed: podman's profile lets it through.
        IsolationProfile::Container if before.filters == Some(0) => return Err("runtime_filter"),
        _ => {}
    }
    if seen.pid != 1 {
        return Err("pid_one");
    }
    // In a container no launcher of ours is the parent.
    if profile == IsolationProfile::Process && !seen.parent_death_kill {
        return Err("parent_death_signal");
    }
    // Two lines of headings, then one line for each interface.
    let names = seen.net_dev.lines().skip(2);
    if !names
        .map(|line| line.split(':').next().unwrap_or("").trim())
        .eq(["lo"])
    {
        return Err("interfaces");
    }
    Ok(())
}

/// Item 7 of 1.3. `list`: the variable `DENIED_PLACES`; `entries`: `filesystem.deny` as written;
/// `one_at_least`: the list must name a place. `open` tries to open for reading and gives the
/// error.
#[cfg(any(target_os = "linux", test))]
pub fn denied(
    list: Option<&str>,
    entries: &[String],
    required: bool,
    one_at_least: bool,
    open: impl Fn(&str) -> Result<(), i32>,
) -> Result<(), &'static str> {
    let masked = Err(rustix::io::Errno::ACCESS.raw_os_error());
    match list {
        Some(list) => {
            let places: Vec<String> = serde_json::from_str(list).map_err(|_| "denied_list")?;
            let in_repo = |entry: &String| Path::new(entry).starts_with("/work/repo");
            if places.is_empty() && (one_at_least || entries.iter().any(in_repo)) {
                return Err("denied_list");
            }
            // "Not found" is a failure too: then the mask is missing.
            if !places
                .iter()
                .all(|p| Path::new(p).is_absolute() && open(p) == masked)
            {
                return Err("denied_place");
            }
        }
        None if required => return Err("denied_list"),
        None => {}
    }
    if required && open(MOVED_CONFIG) != masked {
        return Err("denied_place");
    }
    if entries.iter().any(|entry| open(entry).is_ok()) {
        return Err("denied_entry");
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn open_to_read(path: &str) -> Result<(), i32> {
    use rustix::fs::{Mode, OFlags};
    // `NONBLOCK`: a FIFO must not hold the check.
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
    rustix::fs::open(path, flags, Mode::empty())
        .map(drop)
        .map_err(|e| e.raw_os_error())
}

/// Item 1: the blocked path and the blocked address of `Start`.
fn check(paths: &[String], address: &str) -> Result<(), &'static str> {
    // Everything is read before anything is tried: a check that tests nothing must not pass.
    if paths.is_empty() || !paths.iter().all(|p| Path::new(p).is_absolute()) {
        return Err("blocked_path_target");
    }
    let address: SocketAddr = address.parse().map_err(|_| "blocked_address_target")?;
    let ip = address.ip().to_canonical();
    if address.port() == 0 || ip.is_unspecified() || ip.is_multicast() {
        return Err("blocked_address_target");
    }
    for path in paths {
        let opened = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path);
        match opened {
            Ok(_) => return Err("blocked_path"),
            // Refused by a rule, a read-only mount, or not there at all.
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::PermissionDenied
                        | ErrorKind::ReadOnlyFilesystem
                        | ErrorKind::NotFound
                ) => {}
            Err(_) => return Err("blocked_path_target"),
        }
    }
    match TcpStream::connect_timeout(&address, Duration::from_secs(1)) {
        Ok(_) => Err("blocked_address"),
        Err(e) if unreachable(e.kind()) => Ok(()),
        Err(_) => Err("blocked_address_target"),
    }
}

/// What a connection that was blocked fails with: a filter, or a network namespace without a way.
fn unreachable(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::PermissionDenied
            | ErrorKind::ConnectionRefused
            | ErrorKind::TimedOut
            | ErrorKind::NetworkUnreachable
            | ErrorKind::HostUnreachable
            | ErrorKind::NetworkDown
            | ErrorKind::AddrNotAvailable
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Temp;
    use std::net::TcpListener;

    #[test]
    fn blocked_targets_pass_and_one_open_target_fails() {
        let temp = Temp::new();
        let blocked = vec![temp.path("no-such-folder/x").display().to_string()];
        let closed = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let closed = closed.to_string();
        assert_eq!(check(&blocked, &closed), Ok(()));

        let open = temp.path("kept");
        std::fs::write(&open, "content").unwrap();
        for writable in [open.clone(), temp.path("new")] {
            let mut paths = blocked.clone();
            paths.push(writable.display().to_string());
            assert!(check(&paths, &closed).is_err());
        }
        assert_eq!(std::fs::read_to_string(&open).unwrap(), "content");

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let reachable = listener.local_addr().unwrap().to_string();
        assert!(check(&blocked, &reachable).is_err());
    }

    #[test]
    fn a_try_that_was_wrong_in_itself_is_no_refusal() {
        let temp = Temp::new();
        // A directory, and a name no system call takes.
        let directory = temp.path("").display().to_string();
        for path in [directory, "/a\0b".to_owned()] {
            assert!(
                check(std::slice::from_ref(&path), "192.0.2.1:9").is_err(),
                "{path:?}"
            );
        }
        assert!(unreachable(ErrorKind::ConnectionRefused));
        for kind in [ErrorKind::InvalidInput, ErrorKind::Other] {
            assert!(!unreachable(kind), "{kind:?}");
        }
    }

    const STATUS: &str = "Name:\twb-worker\nCapInh:\t0000000000000000\nCapPrm:\t0000000000000000\n\
        CapEff:\t0000000000000000\nCapBnd:\t0000000000000000\nCapAmb:\t0000000000000000\n\
        NoNewPrivs:\t1\nSeccomp:\t2\nSeccomp_filters:\t6\n";
    const NET: &str = "Inter-|   Receive\n face |bytes    packets\n    lo:       0       0\n";

    fn perm() -> Option<i32> {
        Some(rustix::io::Errno::PERM.raw_os_error())
    }

    fn sealed() -> (Observed, Before) {
        let seen = Observed {
            status: STATUS.into(),
            net_dev: NET.into(),
            dumpable: false,
            refused: [perm(); 3],
            pid: 1,
            parent_death_kill: true,
        };
        let before = Before {
            filters: Some(3),
            unshare: perm(),
        };
        (seen, before)
    }

    const IN_PROCESS: IsolationProfile = IsolationProfile::Process;
    const IN_CONTAINER: IsolationProfile = IsolationProfile::Container;

    /// Items 2 to 6, each from a sample that is right except for one thing.
    #[test]
    fn each_thing_that_the_sandbox_lacks_fails_the_check() {
        let (seen, before) = sealed();
        assert_eq!(sandbox(&seen, before, 3, IN_PROCESS), Ok(()));
        assert_eq!(sandbox(&seen, before, 3, IN_CONTAINER), Ok(()));
        let other = |edit: fn(&mut Observed, &mut Before), profile| {
            let (mut seen, mut before) = sealed();
            edit(&mut seen, &mut before);
            sandbox(&seen, before, 3, profile)
        };
        type Edit = fn(&mut Observed, &mut Before);
        fn status(seen: &mut Observed, from: &str, to: &str) {
            assert!(seen.status.contains(from), "{from}");
            seen.status = seen.status.replace(from, to);
        }
        let always: [Edit; 15] = [
            |s, _| status(s, "NoNewPrivs:\t1", "NoNewPrivs:\t0"),
            |s, _| status(s, "Seccomp:\t2", "Seccomp:\t0"),
            |s, _| status(s, "CapInh:\t0000000000000000", "CapInh:\t0000000000000001"),
            |s, _| status(s, "CapPrm:\t0000000000000000", "CapPrm:\t0000000000000400"),
            |s, _| status(s, "CapEff:\t0000000000000000", "CapEff:\t000001ffffffffff"),
            |s, _| status(s, "CapBnd:\t0000000000000000", "CapBnd:\t000001ffffffffff"),
            |s, _| status(s, "CapAmb:\t0000000000000000\n", ""),
            // One program too few, one too many, a kernel without the field, no baseline.
            |s, _| status(s, "Seccomp_filters:\t6", "Seccomp_filters:\t5"),
            |s, _| status(s, "Seccomp_filters:\t6", "Seccomp_filters:\t7"),
            |s, _| status(s, "Seccomp_filters:\t6\n", ""),
            |_, b| b.filters = None,
            |s, _| s.dumpable = true,
            |s, _| s.refused[0] = Some(rustix::io::Errno::SRCH.raw_os_error()),
            |s, _| s.refused[1] = None,
            |s, _| s.refused[2] = None,
        ];
        let both: [Edit; 3] = [
            |s, _| s.pid = 2,
            |s, _| s.net_dev.push_str("  eth0:       0       0\n"),
            |s, _| s.net_dev.truncate(s.net_dev.find("    lo").unwrap()),
        ];
        for (n, edit) in always.into_iter().chain(both).enumerate() {
            assert!(other(edit, IN_PROCESS).is_err(), "{n}");
            assert!(other(edit, IN_CONTAINER).is_err(), "{n}");
        }
        // A container has no launcher: nothing of its filter, and it is not the parent.
        let launcher: [Edit; 2] = [|_, b| b.unshare = None, |s, _| s.parent_death_kill = false];
        for (n, edit) in launcher.into_iter().enumerate() {
            assert!(other(edit, IN_PROCESS).is_err(), "{n}");
            assert_eq!(other(edit, IN_CONTAINER), Ok(()), "{n}");
        }
        // No filter before ours, with the right growth: the runtime gave none.
        let none_before: Edit = |s, b| {
            status(s, "Seccomp_filters:\t6", "Seccomp_filters:\t3");
            b.filters = Some(0);
        };
        assert_eq!(other(none_before, IN_CONTAINER), Err("runtime_filter"));
        assert_eq!(other(none_before, IN_PROCESS), Ok(()));
        for filters in ["Seccomp_filters:\t5", "Seccomp_filters:\t7"] {
            let (mut seen, before) = sealed();
            status(&mut seen, "Seccomp_filters:\t6", filters);
            assert_eq!(sandbox(&seen, before, 3, IN_CONTAINER), Err("own_filter"));
        }
    }

    #[test]
    fn a_denied_place_must_be_masked_and_no_entry_can_be_opened() {
        use rustix::io::Errno;
        // What can be opened, what is masked; anything else does not exist.
        let open = |path: &str| match path {
            "/open" => Ok(()),
            "/masked" | "/work/repo/masked" | MOVED_CONFIG => Err(Errno::ACCESS.raw_os_error()),
            _ => Err(Errno::NOENT.raw_os_error()),
        };
        let entries = |list: &[&str]| list.iter().map(|e| (*e).to_owned()).collect::<Vec<_>>();
        let none = entries(&[]);
        let outside = entries(&["/masked", "/absent"]);
        let inside = entries(&["/work/repo/masked"]);
        let good = [
            (Some(r#"["/masked"]"#), &outside, true),
            (Some("[]"), &outside, true),
            (Some(r#"["/work/repo/masked"]"#), &inside, true),
            (None, &outside, false),
        ];
        for (list, entries, required) in good {
            assert_eq!(
                denied(list, entries, required, false, open),
                Ok(()),
                "{list:?}"
            );
        }
        let bad = [
            (Some(r#"["/open"]"#), &none),
            (Some(r#"["/masked","/absent"]"#), &none),
            (Some(r#"["masked"]"#), &none),
            (Some("/masked"), &none),
            (Some(""), &none),
            (Some("[]"), &inside),
            (None, &none),
        ];
        for (list, entries) in bad {
            assert!(
                denied(list, entries, true, false, open).is_err(),
                "{list:?}"
            );
        }
        // The place that no list names: in `process` it must be masked, too.
        for found in [Ok(()), Err(Errno::NOENT.raw_os_error())] {
            let open = |path: &str| match path {
                MOVED_CONFIG => found,
                path => open(path),
            };
            let list = Some(r#"["/masked"]"#);
            assert!(denied(list, &none, true, false, open).is_err(), "{found:?}");
            assert_eq!(denied(None, &none, false, false, open), Ok(()));
        }
        // As written, with or without the list.
        let opens = entries(&["/absent", "/open"]);
        assert!(denied(None, &opens, false, false, open).is_err());
        assert!(denied(Some("[]"), &opens, true, false, open).is_err());
        // The probe names one masked place.
        assert!(denied(Some("[]"), &none, true, true, open).is_err());
        assert_eq!(
            denied(Some(r#"["/masked"]"#), &none, true, true, open),
            Ok(())
        );
    }

    /// The mount points of the measurement (WB-010-tasks-d.md 2.1), with those of 1.3 that the
    /// measuring script had not, and without its own `/opt/wb`.
    const PODMAN: &str = "/ /proc /dev /dev/pts /sys /sys/fs/cgroup /tmp /run \
        /run/.containerenv /work /etc/hosts /etc/passwd /etc/group /etc/hostname /dev/null /dev/zero \
        /dev/full /dev/tty /dev/random /dev/urandom /proc/acpi /proc/kcore /proc/keys \
        /proc/latency_stats /proc/timer_list /proc/scsi /sys/firmware /sys/dev/block /proc/bus \
        /proc/fs /proc/irq /proc/sys /proc/sysrq-trigger";
    const DOCKER: &str = "/ /proc /dev /dev/pts /sys /sys/fs/cgroup /tmp /work \
        /etc/resolv.conf /etc/hostname /etc/hosts /proc/bus /proc/fs /proc/irq /proc/sys \
        /proc/sysrq-trigger /proc/acpi /proc/interrupts /proc/kcore /proc/keys /proc/latency_stats \
        /proc/timer_list /proc/scsi /sys/firmware";
    /// The mounts of the daemon's making, as a container of it has them.
    const OWN: [(&str, &str); 6] = [
        ("/var/tmp", "ro,relatime"),
        ("/dev/mqueue", "ro,relatime"),
        ("/work/repo-agent-config", "ro,relatime"),
        ("/work/home", "rw,relatime"),
        ("/work/home/.claude", "rw,relatime"),
        ("/work/home/.claude/settings.json", "ro,relatime"),
    ];
    const HOME: [&str; 1] = [".claude/settings.json"];
    const EVENTS: &str = "low 0\nhigh 0\nmax 0\noom 0\noom_kill 0\noom_group_kill 0\n";

    fn mount(point: &str, options: &str) -> String {
        format!("36 35 0:31 / {point} {options} shared:1 - tmpfs tmpfs rw\n")
    }

    fn mountinfo(runtime: &str) -> String {
        let theirs = runtime.split_whitespace().map(|p| mount(p, "rw,nosuid"));
        theirs.chain(OWN.iter().map(|(p, o)| mount(p, o))).collect()
    }

    fn without(mountinfo: &str, point: &str) -> String {
        let point = format!(" {point} ");
        assert!(mountinfo.contains(&point), "{point}");
        let kept = mountinfo.lines().filter(|line| !line.contains(&point));
        kept.map(|line| format!("{line}\n")).collect()
    }

    fn limits_of(core: &str, file: &str) -> String {
        format!(
            "Limit                     Soft Limit           Hard Limit           Units\n\
             Max file size             {file}            bytes\n\
             Max core file size        {core}            bytes\n"
        )
    }

    /// One right sample of a container, and what a test changes of it.
    struct Sample {
        mountinfo: String,
        limits: String,
        memory_events: String,
        list: Option<String>,
        deny: Vec<String>,
        dumpable: bool,
        /// The answer to the try to open the moved configuration.
        moved: Result<(), i32>,
        /// One folder with its own answer to the try to create a file.
        creates: (&'static str, Result<(), ErrorKind>),
    }

    fn sample(runtime: &str) -> Sample {
        Sample {
            mountinfo: mountinfo(runtime),
            limits: limits_of("1 1", "100 100"),
            memory_events: EVENTS.into(),
            list: None,
            deny: vec!["/absent".into()],
            dumpable: false,
            moved: Err(rustix::io::Errno::ACCESS.raw_os_error()),
            creates: ("/usr", Err(ErrorKind::ReadOnlyFilesystem)),
        }
    }

    fn judged(s: &Sample, home_files: &[&str]) -> Result<(), &'static str> {
        let open = |path: &str| match path {
            MOVED_CONFIG => s.moved,
            "/open" => Ok(()),
            _ => Err(rustix::io::Errno::NOENT.raw_os_error()),
        };
        let create = |folder: &str| match folder {
            folder if folder == s.creates.0 => s.creates.1,
            "/tmp" => Ok(()),
            "/run/lock" | "/dev/shm" => Err(ErrorKind::NotFound),
            _ => Err(ErrorKind::PermissionDenied),
        };
        let inside = Inside {
            mountinfo: &s.mountinfo,
            limits: &s.limits,
            memory_events: &s.memory_events,
            max_file_bytes: 100,
            home_files,
            list: s.list.clone(),
            deny: &s.deny,
            open: &open,
            create: &create,
        };
        let (mut seen, before) = sealed();
        seen.dumpable = s.dumpable;
        container(&seen, before, 3, &inside)
    }

    fn changed(edit: impl Fn(&mut Sample)) -> Result<(), &'static str> {
        let mut s = sample(PODMAN);
        edit(&mut s);
        judged(&s, &HOME)
    }

    #[test]
    fn a_container_of_either_runtime_passes() {
        for runtime in [PODMAN, DOCKER] {
            assert_eq!(judged(&sample(runtime), &HOME), Ok(()), "{runtime}");
        }
        // A file size limit below the asked one is kept.
        assert_eq!(changed(|s| s.limits = limits_of("1 1", "7 7")), Ok(()));
        // The items 2 to 6 are asked here too.
        assert_eq!(changed(|s| s.dumpable = true), Err("dumpable"));
    }

    #[test]
    fn a_place_that_is_not_closed_fails() {
        for place in CLOSED_PLACES {
            for found in [Ok(()), Err(ErrorKind::StorageFull), Err(ErrorKind::Other)] {
                let got = changed(|s| s.creates = (place, found));
                assert_eq!(got, Err("closed_place"), "{place} {found:?}");
            }
            let gone = changed(|s| s.creates = (place, Err(ErrorKind::NotFound)));
            assert_eq!(gone, Ok(()), "{place}");
        }
    }

    #[test]
    fn a_tmp_that_cannot_be_written_fails() {
        for kind in [ErrorKind::PermissionDenied, ErrorKind::NotFound] {
            let got = changed(|s| s.creates = ("/tmp", Err(kind)));
            assert_eq!(got, Err("tmp_not_writable"), "{kind:?}");
        }
    }

    #[test]
    fn a_mask_that_is_no_read_only_mount_fails() {
        for point in [MOVED_CONFIG, "/var/tmp", "/dev/mqueue"] {
            let got = changed(|s| s.mountinfo = without(&s.mountinfo, point));
            assert_eq!(got, Err("mask_mount"), "{point}");
            let got = changed(|s| s.mountinfo.push_str(&mount(point, "rw,relatime")));
            assert_eq!(got, Err("mask_mount"), "{point}");
        }
    }

    #[test]
    fn a_mount_point_that_is_not_on_the_list_fails() {
        // The first is what the measuring script had mounted.
        for point in [
            "/opt/wb",
            "/work/other",
            "/work/home/.ssh",
            "/procfs",
            "/etc",
            "/etc/shadow",
            "/dev/shm",
            "/run/lock",
            "/var/tmp/x",
            "/work\\040",
        ] {
            let got = changed(|s| s.mountinfo.push_str(&mount(point, "rw")));
            assert_eq!(got, Err("mounts"), "{point}");
        }
        let short = changed(|s| s.mountinfo.push_str("short\n"));
        assert_eq!(short, Err("mounts"));
        // No adapter, so no file of the home folder: its mounts are then not ours.
        assert_eq!(judged(&sample(PODMAN), &[]), Err("mounts"));
        for mask in MASKS {
            let got = changed(|s| s.mountinfo = without(&s.mountinfo, mask));
            assert_eq!(got, Err("runtime_masks"), "{mask}");
        }
    }

    #[test]
    fn a_file_of_the_home_folder_without_its_own_mounts_fails() {
        const FILE: &str = "/work/home/.claude/settings.json";
        let got = changed(|s| s.mountinfo = without(&s.mountinfo, FILE));
        assert_eq!(got, Err("home_file_mount"));
        // Writable, also when a read-only mount lies under it.
        let got = changed(|s| s.mountinfo.push_str(&mount(FILE, "rw,relatime")));
        assert_eq!(got, Err("home_file_mount"));
        for folder in ["/work/home/.claude", "/work/home"] {
            let got = changed(|s| s.mountinfo = without(&s.mountinfo, folder));
            assert_eq!(got, Err("home_folder_mount"), "{folder}");
        }
    }

    #[test]
    fn a_limit_that_is_not_there_fails() {
        // The first is what podman gives by itself.
        for core in ["0 unlimited", "0 0", "0 1", "1 2", "unlimited unlimited"] {
            let got = changed(|s| s.limits = limits_of(core, "100 100"));
            assert_eq!(got, Err("core_limit_refused"), "{core}");
        }
        for file in ["101 101", "100 101", "unlimited unlimited", "100 unlimited"] {
            let got = changed(|s| s.limits = limits_of("1 1", file));
            assert_eq!(got, Err("file_limit"), "{file}");
        }
        assert_eq!(changed(|s| s.limits.clear()), Err("core_limit_refused"));
    }

    #[test]
    fn a_container_hides_the_moved_config_and_no_entry_opens() {
        use rustix::io::Errno;
        for found in [Ok(()), Err(Errno::NOENT.raw_os_error())] {
            let got = changed(|s| s.moved = found);
            assert_eq!(got, Err("denied_place"), "{found:?}");
        }
        let got = changed(|s| s.deny = vec!["/open".into()]);
        assert_eq!(got, Err("denied_entry"));
        // The daemon sets no list; one that is there is checked all the same.
        let got = changed(|s| s.list = Some(r#"["/open"]"#.into()));
        assert_eq!(got, Err("denied_place"));
    }

    #[test]
    fn the_memory_events_say_whether_the_limit_killed() {
        assert_eq!(out_of_memory(EVENTS), Some(false));
        let of = |oom: &str, killed: &str| {
            out_of_memory(&format!("oom {oom}\noom_kill {killed}\noom_group_kill 0\n"))
        };
        // Podman, then Docker: the agent killed. Then a limit that killed nothing.
        assert_eq!(of("0", "1"), Some(true));
        assert_eq!(of("1", "1"), Some(true));
        assert_eq!(of("1", "0"), Some(false));
        for unread in ["", "oom 1\n", "oom_kill x\n", "oom_group_kill 1\n"] {
            assert_eq!(out_of_memory(unread), None, "{unread:?}");
        }
        let got = changed(|s| s.memory_events = "oom 0\n".into());
        assert_eq!(got, Err("memory_events"));
    }

    #[test]
    fn the_line_of_the_probe_has_the_four_limits_or_is_not_there() {
        let files = [
            ("memory.max", "268435456\n"),
            ("memory.swap.max", "0\n"),
            ("pids.max", "416\n"),
            ("cpu.max", "100000 100000\n"),
        ];
        let read = |name: &str| {
            let found = files.iter().find(|(n, _)| *n == name);
            found.map(|(_, text)| (*text).to_owned())
        };
        let line = cgroup_line(read).unwrap();
        assert!(!line.contains('\n'), "{line}");
        let line: serde_json::Value = serde_json::from_str(&line).unwrap();
        let expected = serde_json::json!({
            "memoryMax": "268435456", "memorySwapMax": "0",
            "pidsMax": "416", "cpuMax": "100000 100000",
        });
        assert_eq!(line, expected);
        for (missing, _) in files {
            let read = |name: &str| read(name).filter(|_| name != missing);
            assert_eq!(cgroup_line(read), None, "{missing}");
        }
    }

    #[test]
    fn the_home_files_are_those_of_the_adapter_that_is_configured() {
        let set = |value: &'static str| {
            crate::adapter::read_only_home_files(move |name| {
                (name == "WB_ADAPTER_CLAUDE_CODE_BINARY").then(|| value.into())
            })
        };
        assert_eq!(set("/opt/wb/adapters/claude-code"), Some(HOME.to_vec()));
        // No adapter: the self-check of a container fails with it.
        assert_eq!(set(""), None);
        assert_eq!(crate::adapter::read_only_home_files(|_| None), None);
    }

    #[test]
    fn a_check_that_could_not_test_anything_fails() {
        let temp = Temp::new();
        let blocked = vec![temp.path("no-such-folder/x").display().to_string()];
        let ok = "192.0.2.1:9";
        assert!(check(&[], ok).is_err());
        assert!(check(&["relative/x".to_owned()], ok).is_err());
        for address in [
            "",
            "host:80",
            "192.0.2.1",
            "192.0.2.1:0",
            "0.0.0.0:80",
            "[::]:80",
            "[::ffff:0.0.0.0]:80",
            "224.0.0.1:80",
            "[ff02::1]:80",
        ] {
            assert!(check(&blocked, address).is_err(), "{address}");
        }
    }
}
