//! The sandbox self-check before anything runs (docs/specs/WB-010-tasks.md 2.3 step 3 and
//! docs/specs/WB-010-tasks-c.md 1.3): what the sandbox must block is tried, and on Linux what the
//! sandbox is made of is read back. The judgements take what was read, so they are tested on every
//! system.
//!
//! A refusal here proves something only if the daemon has made sure, outside the sandbox, that the
//! same try would succeed there: the folder of each path exists and the worker's user may write in
//! it, and something listens at the address.

use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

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

/// Whose rules the self-check follows.
#[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "Linux reads it"))]
pub enum Rules<'a> {
    /// A run: the profile and `filesystem.deny` of the snapshot.
    Run { process: bool, deny: &'a [String] },
    /// The probe (1.5), which has no snapshot: those of `process`, all items, and one masked place
    /// at least.
    Probe,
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
        let (process, deny, probe) = match rules {
            Rules::Run { process, deny } => (process, deny, false),
            Rules::Probe => (true, &[][..], true),
        };
        // Left out only by a daemon that skips the isolation (`failpoints` build): then there is
        // no launcher, and so no list.
        let full = probe || !switches.skip_self_check;
        let list = if full {
            let observed = crate::harden::observe().map_err(|_| "proc")?;
            let programs = wb_domain::seccomp::PROGRAMS as u64;
            sandbox(&observed, before, programs, process)?;
            std::env::var_os(DENIED_PLACES).map(|v| v.into_string().unwrap_or_default())
        } else {
            None
        };
        denied(list.as_deref(), deny, full && process, probe, open_to_read)?;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (rules, switches, before);
    Ok(())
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

/// Items 2 to 6 of 1.3. `programs`: how many the own filter has. `process`: the profile.
#[cfg(any(target_os = "linux", test))]
pub fn sandbox(
    seen: &Observed,
    before: Before,
    programs: u64,
    process: bool,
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
    if !process {
        return Ok(());
    }
    if before.unshare != refusal {
        return Err("launcher_filter");
    }
    if seen.pid != 1 {
        return Err("pid_one");
    }
    if !seen.parent_death_kill {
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

    /// Items 2 to 6, each from a sample that is right except for one thing.
    #[test]
    fn each_thing_that_the_sandbox_lacks_fails_the_check() {
        let (seen, before) = sealed();
        assert_eq!(sandbox(&seen, before, 3, true), Ok(()));
        // Outside `process`, item 6 and the `unshare` of step 1 are not asked.
        let other = |edit: fn(&mut Observed, &mut Before), process| {
            let (mut seen, mut before) = sealed();
            edit(&mut seen, &mut before);
            sandbox(&seen, before, 3, process)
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
        for (n, edit) in always.into_iter().enumerate() {
            assert!(other(edit, true).is_err(), "{n}");
            assert!(other(edit, false).is_err(), "{n}");
        }
        let in_process: [Edit; 5] = [
            |_, b| b.unshare = None,
            |s, _| s.pid = 2,
            |s, _| s.parent_death_kill = false,
            |s, _| s.net_dev.push_str("  eth0:       0       0\n"),
            |s, _| s.net_dev.truncate(s.net_dev.find("    lo").unwrap()),
        ];
        for (n, edit) in in_process.into_iter().enumerate() {
            assert!(other(edit, true).is_err(), "{n}");
            assert_eq!(other(edit, false), Ok(()), "{n}");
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
