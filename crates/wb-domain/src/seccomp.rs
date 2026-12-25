//! The filter of the Linux sandbox (docs/specs/WB-010-tasks-c.md section 2; 08 section 6.1;
//! ADR-0029 point 3). One function for daemon and worker. It does no IO and no system call: the
//! caller installs every program, with `seccompiler::apply_filter`.
//!
//! Three programs, because `seccompiler` gives one error code per program and knows neither x32 nor
//! "above a number". The kernel runs all of them and takes the strongest answer.

use std::collections::BTreeMap;

use seccompiler::{
    BackendError, BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition,
    SeccompFilter, SeccompRule, TargetArch, sock_filter,
};

/// How many programs `filter` gives. The self-check of the worker counts them.
pub const PROGRAMS: usize = 3;

/// The highest call number that has been read; a higher one answers `ENOSYS`, so that a call of a
/// newer kernel is refused until somebody has read it. Read: the names of the numbers 0 to 462 of
/// the x86_64 table of Linux v6.12 (`seccompiler` 0.5.0, `src/syscall_table/x86_64.rs`). Which of
/// them are refused is the list of 08, not a judgement made while reading.
#[cfg(target_arch = "x86_64")]
pub const HIGHEST_CALL: u32 = 462;
/// `AUDIT_ARCH_X86_64`.
#[cfg(target_arch = "x86_64")]
const ARCH: (TargetArch, u32) = (TargetArch::x86_64, 0xc000_003e);

/// The highest call number that has been read; a higher one answers `ENOSYS`. Read: the numbers 0
/// to 462 of the aarch64 table of Linux v6.12 (`seccompiler` 0.5.0,
/// `src/syscall_table/aarch64.rs`), whose names are all among those of x86_64.
#[cfg(target_arch = "aarch64")]
pub const HIGHEST_CALL: u32 = 462;
/// `AUDIT_ARCH_AARCH64`.
#[cfg(target_arch = "aarch64")]
const ARCH: (TargetArch, u32) = (TargetArch::aarch64, 0xc000_00b7);

/// Numbers below `HIGHEST_CALL` that the table read gives to no call, first and last. A newer
/// kernel can give them one, so they answer `ENOSYS` too.
///
/// A newer x86_64 kernel has `uprobe` at 336. No filter reaches it, nor `uretprobe` (335): the
/// kernel marks both as allowed for every filter (`seccomp_uprobe_exception` in
/// `kernel/seccomp.c`, read at v7.0), on native x86_64 only. Outside a trampoline that the kernel
/// made for a probe, both only fail the caller. The range keeps 336 for the kernels without the
/// call.
#[cfg(target_arch = "x86_64")]
const UNUSED: &[(u32, u32)] = &[(336, 423)];
#[cfg(target_arch = "aarch64")]
const UNUSED: &[(u32, u32)] = &[(244, 259), (295, 423)];

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
compile_error!("nobody has read the system calls of this architecture");

/// Refused whatever the arguments are.
const REFUSED: &[(&str, i64)] = &[
    ("ptrace", libc::SYS_ptrace),
    ("process_vm_readv", libc::SYS_process_vm_readv),
    ("process_vm_writev", libc::SYS_process_vm_writev),
    ("pidfd_getfd", libc::SYS_pidfd_getfd),
    ("mount", libc::SYS_mount),
    ("umount2", libc::SYS_umount2),
    ("pivot_root", libc::SYS_pivot_root),
    ("open_tree", libc::SYS_open_tree),
    ("move_mount", libc::SYS_move_mount),
    ("fsopen", libc::SYS_fsopen),
    ("fsconfig", libc::SYS_fsconfig),
    ("fsmount", libc::SYS_fsmount),
    ("fspick", libc::SYS_fspick),
    ("mount_setattr", libc::SYS_mount_setattr),
    ("unshare", libc::SYS_unshare),
    ("setns", libc::SYS_setns),
    ("bpf", libc::SYS_bpf),
    ("perf_event_open", libc::SYS_perf_event_open),
    ("userfaultfd", libc::SYS_userfaultfd),
    ("keyctl", libc::SYS_keyctl),
    ("add_key", libc::SYS_add_key),
    ("request_key", libc::SYS_request_key),
    ("init_module", libc::SYS_init_module),
    ("finit_module", libc::SYS_finit_module),
    ("delete_module", libc::SYS_delete_module),
    ("kexec_load", libc::SYS_kexec_load),
    ("kexec_file_load", libc::SYS_kexec_file_load),
    ("reboot", libc::SYS_reboot),
    ("io_uring_setup", libc::SYS_io_uring_setup),
    ("io_uring_enter", libc::SYS_io_uring_enter),
    ("io_uring_register", libc::SYS_io_uring_register),
];

/// `clone` is refused with any of these flags.
const NAMESPACES: &[(&str, libc::c_int)] = &[
    ("clone:newuser", libc::CLONE_NEWUSER),
    ("clone:newns", libc::CLONE_NEWNS),
    ("clone:newpid", libc::CLONE_NEWPID),
    ("clone:newnet", libc::CLONE_NEWNET),
    ("clone:newipc", libc::CLONE_NEWIPC),
    ("clone:newuts", libc::CLONE_NEWUTS),
    ("clone:newcgroup", libc::CLONE_NEWCGROUP),
];

/// The only socket families; `socket` and `socketpair` are refused for every other one.
const FAMILIES: [libc::c_int; 3] = [libc::AF_UNIX, libc::AF_INET, libc::AF_INET6];

pub struct Filter {
    /// All of them are installed.
    pub programs: [BpfProgram; PROGRAMS],
    /// Every rule by name, for the tests that try each one (10C-16).
    pub entries: Vec<&'static str>,
}

/// `errno`: what a refused call returns. `clone3`, so that libc falls back to `clone`, a call
/// above `HIGHEST_CALL` and an unused number below it answer `ENOSYS` whatever it is.
pub fn filter(errno: u16) -> Result<Filter, BackendError> {
    let errno = u32::from(errno);
    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = REFUSED
        .iter()
        .map(|&(_, number)| (number, Vec::new()))
        .collect();

    let mut flags = Vec::new();
    for &(_, flag) in NAMESPACES {
        let flag = flag as u64;
        let set = SeccompCondition::new(
            0,
            SeccompCmpArgLen::Qword,
            SeccompCmpOp::MaskedEq(flag),
            flag,
        )?;
        flags.push(SeccompRule::new(vec![set])?);
    }
    rules.insert(libc::SYS_clone, flags);

    // The limits of another process: the agent has the user of the worker, and the kernel lets it
    // lower those of process 1, dumpable or not. 0 is the caller itself. `pid_t` is 32 bits wide.
    let another = SeccompCondition::new(0, SeccompCmpArgLen::Dword, SeccompCmpOp::Ne, 0)?;
    rules.insert(libc::SYS_prlimit64, vec![SeccompRule::new(vec![another])?]);

    // The conditions of one rule are ANDed: a family that is none of the three.
    let mut other = Vec::new();
    for family in FAMILIES {
        other.push(SeccompCondition::new(
            0,
            SeccompCmpArgLen::Dword,
            SeccompCmpOp::Ne,
            family as u64,
        )?);
    }
    let other = SeccompRule::new(other)?;
    rules.insert(libc::SYS_socket, vec![other.clone()]);
    rules.insert(libc::SYS_socketpair, vec![other]);

    let clone3 = BTreeMap::from([(libc::SYS_clone3, Vec::new())]);
    let programs = [
        by_number(errno),
        compiled(clone3, libc::ENOSYS as u32)?,
        compiled(rules, errno)?,
    ];

    let mut entries: Vec<&str> = REFUSED.iter().map(|&(name, _)| name).collect();
    entries.extend(NAMESPACES.iter().map(|&(name, _)| name));
    entries.extend([
        "socket:family",
        "socketpair:family",
        "prlimit64",
        "clone3",
        "above-highest",
        "unused",
    ]);
    if cfg!(target_arch = "x86_64") {
        entries.push("x32");
    }
    Ok(Filter { programs, entries })
}

fn compiled(
    rules: BTreeMap<i64, Vec<SeccompRule>>,
    errno: u32,
) -> Result<BpfProgram, BackendError> {
    SeccompFilter::new(
        rules,
        SeccompAction::Allow,
        SeccompAction::Errno(errno),
        ARCH.0,
    )?
    .try_into()
}

/// What `seccompiler` cannot say: every x32 call is refused, and every number that was not read,
/// above the highest one or unused below it, answers `ENOSYS`. The x32 rule comes first: those numbers are high ones.
fn by_number(errno: u32) -> BpfProgram {
    let op = |code: u32, jt: u8, jf: u8, k: u32| sock_filter {
        code: code as u16,
        jt,
        jf,
        k,
    };
    // Offsets in `struct seccomp_data`: the number at 0, the architecture at 4.
    let load = |offset| op(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, 0, 0, offset);
    let answer = |what| op(libc::BPF_RET | libc::BPF_K, 0, 0, what);
    let jump = |test, jt, jf, k| op(libc::BPF_JMP | test | libc::BPF_K, jt, jf, k);
    let mut program = vec![
        load(4),
        jump(libc::BPF_JEQ, 1, 0, ARCH.1),
        answer(libc::SECCOMP_RET_KILL_PROCESS),
        load(0),
    ];
    if cfg!(target_arch = "x86_64") {
        // `__X32_SYSCALL_BIT`.
        program.push(jump(libc::BPF_JGE, 0, 1, 0x4000_0000));
        program.push(answer(libc::SECCOMP_RET_ERRNO | errno));
    }
    program.push(jump(libc::BPF_JGT, 0, 1, HIGHEST_CALL));
    program.push(answer(libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32));
    for &(first, last) in UNUSED {
        program.push(jump(libc::BPF_JGE, 0, 2, first));
        program.push(jump(libc::BPF_JGT, 1, 0, last));
        program.push(answer(libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32));
    }
    program.push(answer(libc::SECCOMP_RET_ALLOW));
    program
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A number that the kernel never gives for these calls, so that only our filter can.
    const REFUSAL: i32 = libc::ECHRNG;

    /// Written from 08 section 6.1 and section 2 of the tasks, not from the table above: an entry
    /// that somebody removes is missed here.
    #[test]
    fn the_list_is_the_one_of_the_design() {
        let mut expected = vec![
            "ptrace",
            "process_vm_readv",
            "process_vm_writev",
            "mount",
            "umount2",
            "pivot_root",
            "open_tree",
            "move_mount",
            "fsopen",
            "fsconfig",
            "fsmount",
            "mount_setattr",
            "unshare",
            "setns",
            "clone:newuser",
            "clone:newns",
            "clone:newpid",
            "clone:newnet",
            "clone:newipc",
            "clone:newuts",
            "clone:newcgroup",
            "bpf",
            "perf_event_open",
            "keyctl",
            "add_key",
            "request_key",
            "init_module",
            "finit_module",
            "delete_module",
            "kexec_load",
            "reboot",
            "io_uring_setup",
            "io_uring_enter",
            "io_uring_register",
            "kexec_file_load",
            "pidfd_getfd",
            "fspick",
            "userfaultfd",
            "socket:family",
            "socketpair:family",
            "prlimit64",
            "clone3",
            "above-highest",
            "unused",
        ];
        if cfg!(target_arch = "x86_64") {
            expected.push("x32");
        }
        let mut entries = filter(1).unwrap().entries;
        entries.sort_unstable();
        expected.sort_unstable();
        assert_eq!(entries, expected);
    }

    /// The error number of one call, or 0.
    fn call(number: i64, args: [i64; 3]) -> i32 {
        let [a, b, c] = args;
        // SAFETY: every try below passes values that the kernel refuses without the filter too, or
        // only opens a descriptor in a process that ends right after.
        let result = unsafe { libc::syscall(number, a, b, c, -1i64, -1i64, -1i64) };
        if result == -1 {
            std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
        } else {
            0
        }
    }

    /// Runs in the child, with the programs installed on this thread.
    fn try_every_entry(entries: &[&str]) {
        let pair = &mut [0i32; 2];
        let pair = pair.as_mut_ptr() as i64;
        let netlink = [libc::AF_NETLINK.into(), libc::SOCK_RAW.into(), 0];
        for &name in entries {
            let (number, args, expected) = match name {
                "socket:family" => (libc::SYS_socket, netlink, REFUSAL),
                "socketpair:family" => (libc::SYS_socketpair, netlink, REFUSAL),
                // No process has the pid -1: without the rule the answer is `ESRCH`.
                "prlimit64" => (libc::SYS_prlimit64, [-1, 0, 0], REFUSAL),
                "clone3" => (libc::SYS_clone3, [0; 3], libc::ENOSYS),
                "above-highest" => (i64::from(HIGHEST_CALL) + 1, [0; 3], libc::ENOSYS),
                "x32" => (0x4000_0000 | libc::SYS_getpid, [0; 3], REFUSAL),
                "unused" => {
                    for (mut first, last) in unused() {
                        // 336 alone: a kernel that has `uprobe` there runs no filter for it (see
                        // `UNUSED`, `seccomp_uprobe_exception`) and answers itself: `ENXIO` on
                        // 6.18 and 7.0, `EPROTO` on newer ones. 337 is the first that the rule
                        // must catch.
                        if cfg!(target_arch = "x86_64") && first == 336 {
                            let said = call(first, [0; 3]);
                            assert!(
                                matches!(said, libc::ENOSYS | libc::ENXIO | libc::EPROTO),
                                "{name} {first}: {said}"
                            );
                            first += 1;
                        }
                        for number in [first, last] {
                            assert_eq!(call(number, [0; 3]), libc::ENOSYS, "{name} {number}");
                        }
                    }
                    continue;
                }
                name => match NAMESPACES.iter().find(|(n, _)| *n == name) {
                    // `CLONE_SIGHAND` without `CLONE_VM` is refused by the kernel, so that a filter
                    // that misses the flag starts no process.
                    Some(&(_, flag)) => {
                        let flags = i64::from(flag | libc::CLONE_SIGHAND);
                        (libc::SYS_clone, [flags, 0, 0], REFUSAL)
                    }
                    None => {
                        let found = REFUSED.iter().find(|(n, _)| *n == name);
                        let &(_, number) = found.unwrap_or_else(|| panic!("no try for {name}"));
                        // Invalid everywhere, should the filter miss the call.
                        (number, [-1; 3], REFUSAL)
                    }
                },
            };
            assert_eq!(call(number, args), expected, "{name}");
        }
        // Controls: what the filter lets through still works. A thread starts, because libc falls
        // back from `clone3` to `clone`.
        assert_eq!(call(libc::SYS_getpid, [0; 3]), 0);
        let mut own = libc::rlimit64 {
            rlim_cur: 0,
            rlim_max: 0,
        };
        let (no_new, old) = (std::ptr::null::<libc::rlimit64>(), &raw mut own);
        // SAFETY: nothing is set, and `old` is room for one limit.
        let read =
            unsafe { libc::syscall(libc::SYS_prlimit64, 0, libc::RLIMIT_NOFILE, no_new, old) };
        assert_eq!(read, 0, "the own limits");
        std::thread::spawn(|| {}).join().unwrap();
        for family in [libc::AF_INET, libc::AF_INET6] {
            let args = [family.into(), libc::SOCK_STREAM.into(), 0];
            assert_eq!(call(libc::SYS_socket, args), 0, "family {family}");
        }
        let unix = [libc::AF_UNIX.into(), libc::SOCK_STREAM.into(), 0];
        assert_eq!(call(libc::SYS_socket, unix), 0);
        let [family, kind, protocol] = unix;
        // SAFETY: `pair` is room for two descriptors.
        let made = unsafe { libc::syscall(libc::SYS_socketpair, family, kind, protocol, pair) };
        assert_eq!(made, 0);
    }

    /// The ranges again, written here, so that a range that somebody narrows is missed.
    fn unused() -> Vec<(i64, i64)> {
        if cfg!(target_arch = "x86_64") {
            vec![(336, 423)]
        } else {
            vec![(244, 259), (295, 423)]
        }
    }

    /// Answers `ENODATA` for every call that ours answers `ENOSYS`: what a kernel or the filter
    /// of a container says `ENOSYS` to could otherwise pass without our rule. It is installed
    /// first, so that the `ENOSYS` of ours, which wins as the newer one, is told from it.
    fn sentinel() -> BpfProgram {
        let op = |code: u32, jt: u8, jf: u8, k: u32| sock_filter {
            code: code as u16,
            jt,
            jf,
            k,
        };
        let jump = |test, jt, jf, k| op(libc::BPF_JMP | test | libc::BPF_K, jt, jf, k);
        let answer = |what| op(libc::BPF_RET | libc::BPF_K, 0, 0, what);
        let no_data = || answer(libc::SECCOMP_RET_ERRNO | libc::ENODATA as u32);
        let mut program = vec![
            op(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, 0, 0, 0),
            jump(libc::BPF_JEQ, 0, 1, libc::SYS_clone3 as u32),
            no_data(),
            jump(libc::BPF_JGT, 0, 1, HIGHEST_CALL),
            no_data(),
        ];
        for (first, last) in unused() {
            program.push(jump(libc::BPF_JGE, 0, 2, first as u32));
            program.push(jump(libc::BPF_JGT, 1, 0, last as u32));
            program.push(no_data());
        }
        program.push(answer(libc::SECCOMP_RET_ALLOW));
        program
    }

    #[test]
    fn the_kernel_takes_each_program_and_answers_every_entry() {
        const CHILD: &str = "WB_SECCOMP_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let filter = filter(REFUSAL as u16).unwrap();
            seccompiler::apply_filter(&sentinel()).expect("the sentinel");
            for program in &filter.programs {
                seccompiler::apply_filter(program).expect("a program of the filter");
            }
            return try_every_entry(&filter.entries);
        }
        // A process of its own: a filter cannot be taken off again.
        let name = "seccomp::tests::the_kernel_takes_each_program_and_answers_every_entry";
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && said.contains("1 passed"),
            "{:?}\n{said}\n{}",
            child.status,
            String::from_utf8_lossy(&child.stderr)
        );
    }
}
