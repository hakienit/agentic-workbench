//! PR_SET_DUMPABLE, no_new_privs and the filter in the worker itself, and the system calls of its
//! self-check (docs/specs/WB-010-tasks-c.md 1.3). With `inherited.rs`, the only files of this
//! crate with `unsafe` code.

use crate::failpoint::Switches;

/// What `asked` comes to under the hard limit that is there: a limit cannot be raised.
#[cfg(any(target_os = "linux", test))]
fn lower(asked: u64, hard: Option<u64>) -> u64 {
    hard.map_or(asked, |hard| hard.min(asked))
}

/// The file size limit of a container, soft and hard, set by the worker itself: no launcher of
/// ours is there, and podman ignores what the create call asks (WB-010-tasks-d.md 1.5).
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
pub fn file_limit(asked: u64) -> Result<(), &'static str> {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    // First: a write past the limit then fails with `EFBIG` instead of ending the process. The
    // agent inherits it.
    // SAFETY: the call takes numbers and installs no code of ours as a handler.
    if unsafe { libc::signal(libc::SIGXFSZ, libc::SIG_IGN) } == libc::SIG_ERR {
        return Err("file_limit");
    }
    let size = Some(lower(asked, getrlimit(Resource::Fsize).maximum));
    let limit = Rlimit {
        current: size,
        maximum: size,
    };
    setrlimit(Resource::Fsize, limit).map_err(|_| "file_limit")
}

/// What `apply` found before it changed anything, for the self-check.
#[derive(Debug, Default, Clone, Copy)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "Linux reads it"))]
pub struct Before {
    /// `Seccomp_filters` before the own filter.
    pub filters: Option<u64>,
    /// The error of `unshare` before the own filter; `None` when it succeeded.
    pub unshare: Option<i32>,
}

#[cfg(not(target_os = "linux"))]
pub fn apply(_: &Switches) -> Result<Before, &'static str> {
    Ok(Before::default())
}

/// Call it before a second thread exists: the filter is put on this thread, and only threads made
/// later inherit it.
#[cfg(target_os = "linux")]
pub fn apply(switches: &Switches) -> Result<Before, &'static str> {
    use rustix::process::{DumpableBehavior, Resource, Rlimit, set_dumpable_behavior, setrlimit};

    // Exactly 1, soft and hard: 0 does not stop a core dump that goes to a program (C 1.2 step
    // 11). The launcher of `process` has set it already; in a container nobody has.
    if !switches.skip_self_check {
        let one = Rlimit {
            current: Some(1),
            maximum: Some(1),
        };
        setrlimit(Resource::Core, one).map_err(|_| "core_limit_refused")?;
    }
    let status = std::fs::read_to_string("/proc/self/status").ok();
    let before = Before {
        unshare: unshare_nothing(),
        filters: status.and_then(|s| crate::self_check::filters(&s)),
    };
    rustix::thread::set_no_new_privs(true).map_err(|_| "no_new_privs")?;
    if !switches.keep_dumpable {
        set_dumpable_behavior(DumpableBehavior::NotDumpable).map_err(|_| "dumpable")?;
    }
    if !switches.no_own_filter {
        let filter = wb_domain::seccomp::filter(libc::EPERM as u16).map_err(|_| "own_filter")?;
        for program in &filter.programs {
            seccompiler::apply_filter(program).map_err(|_| "own_filter")?;
        }
    }
    Ok(before)
}

#[cfg(target_os = "linux")]
fn last_error() -> Option<i32> {
    std::io::Error::last_os_error().raw_os_error()
}

/// `unshare` without a flag changes nothing: it succeeds unless a filter refuses the call.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn unshare_nothing() -> Option<i32> {
    // SAFETY: no flag is given, so nothing is unshared and no memory is involved.
    if unsafe { libc::unshare(0) } == 0 {
        None
    } else {
        last_error()
    }
}

/// `ptrace` on no process: without a filter the kernel answers `ESRCH`.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn ptrace_nothing() -> Option<i32> {
    let request = libc::c_long::from(libc::PTRACE_CONT);
    // SAFETY: `PTRACE_CONT` takes no pointer, and -1 names no process.
    let result = unsafe { libc::syscall(libc::SYS_ptrace, request, -1i64, 0i64, 0i64) };
    if result == -1 { last_error() } else { None }
}

/// What the sandbox shows of itself now.
#[cfg(target_os = "linux")]
pub fn observe() -> std::io::Result<crate::self_check::Observed> {
    use rustix::net::{AddressFamily, SocketFlags, SocketType, socket_with};
    use rustix::process::{DumpableBehavior, Signal};
    use rustix::process::{dumpable_behavior, parent_process_death_signal};

    let netlink = socket_with(
        AddressFamily::NETLINK,
        SocketType::RAW,
        SocketFlags::CLOEXEC,
        None,
    );
    Ok(crate::self_check::Observed {
        status: std::fs::read_to_string("/proc/self/status")?,
        net_dev: std::fs::read_to_string("/proc/self/net/dev")?,
        dumpable: dumpable_behavior()? != DumpableBehavior::NotDumpable,
        refused: [
            ptrace_nothing(),
            unshare_nothing(),
            netlink.err().map(|e| e.raw_os_error()),
        ],
        pid: std::process::id(),
        parent_death_kill: parent_process_death_signal()? == Some(Signal::KILL),
    })
}

/// SIGKILL to every other process of the pid namespace. It reads its own pid and does nothing
/// unless it is 1: anywhere else this call would kill every process of the user.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
pub fn kill_all_others() {
    if std::process::id() == 1 {
        // SAFETY: no memory is involved. The caller is process 1, so only its namespace is reached.
        let _ = unsafe { libc::kill(-1, libc::SIGKILL) };
    }
}

#[cfg(not(target_os = "linux"))]
pub fn kill_all_others() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hard_limit_that_is_already_lower_is_kept() {
        assert_eq!(lower(100, None), 100);
        assert_eq!(lower(100, Some(200)), 100);
        assert_eq!(lower(100, Some(100)), 100);
        assert_eq!(lower(100, Some(7)), 7);
        assert_eq!(lower(100, Some(0)), 0);
    }
}
