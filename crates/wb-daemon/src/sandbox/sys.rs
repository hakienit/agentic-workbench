//! All `unsafe` code of the launcher: the system calls for which `rustix` has no safe function. The
//! security review reads this file line by line.

#![allow(unsafe_code)]

use std::io;
use std::os::fd::{AsRawFd as _, BorrowedFd};

use rustix::mount::MountAttrFlags;
use rustix::process::Pid;

/// The result of a call that returns -1 and sets the error number when it fails.
fn checked(result: libc::c_long) -> io::Result<libc::c_long> {
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

/// `unshare(2)`.
pub fn unshare(flags: libc::c_int) -> io::Result<()> {
    // SAFETY: the call takes a number. The launcher has one thread and never passes `CLONE_FILES`,
    // so no thread can be left with a descriptor table it does not expect.
    checked(unsafe { libc::unshare(flags) }.into()).map(drop)
}

/// `fork(2)`. `None` in the child.
pub fn fork() -> io::Result<Option<Pid>> {
    // SAFETY: the launcher has one thread, so the child holds no lock of a thread that it does not
    // have, and may go on like the parent.
    let pid = unsafe { libc::fork() };
    checked(pid.into())?;
    Ok(Pid::from_raw(pid))
}

/// `close_range(2)` over `first..=last`, with its flags.
///
/// A caller that closes must own no descriptor of the range: only the start of the launcher and the
/// waiting outer process do that. With `CLOSE_RANGE_CLOEXEC` nothing is closed here.
pub fn close_range(first: u32, last: u32, flags: u32) -> io::Result<()> {
    // SAFETY: the call takes three numbers. No value of this program owns a descriptor of the range
    // when it closes (see above), so none is used or closed again later.
    checked(unsafe { libc::syscall(libc::SYS_close_range, first, last, flags) }).map(drop)
}

/// `struct mount_attr` of `linux/mount.h`.
#[repr(C)]
struct MountAttr {
    attr_set: u64,
    attr_clr: u64,
    propagation: u64,
    userns_fd: u64,
}

/// `mount_setattr(2)`: adds `set` to the mount that `mount` holds, and with `recursive` to every
/// mount below it. It takes no attribute away.
pub fn mount_setattr(mount: BorrowedFd, set: MountAttrFlags, recursive: bool) -> io::Result<()> {
    let attributes = MountAttr {
        attr_set: set.bits().into(),
        attr_clr: 0,
        propagation: 0,
        userns_fd: 0,
    };
    let flags = libc::AT_EMPTY_PATH | if recursive { libc::AT_RECURSIVE } else { 0 };
    // SAFETY: the descriptor is borrowed and so open; the path is an empty C string; the pointer and
    // the size describe `attributes`, which lives until the call returns and is only read.
    checked(unsafe {
        libc::syscall(
            libc::SYS_mount_setattr,
            mount.as_raw_fd(),
            c"".as_ptr(),
            flags,
            &raw const attributes,
            size_of::<MountAttr>(),
        )
    })
    .map(drop)
}

/// Brings the loopback interface of the current network namespace up.
pub fn loopback_up() -> io::Result<()> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0")?;
    // SAFETY: `ifreq` is plain data of C, and all zero bytes are a value of it.
    let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
    for (to, from) in request.ifr_name.iter_mut().zip(b"lo") {
        *to = *from as libc::c_char;
    }
    request.ifr_ifru.ifru_flags = (libc::IFF_UP | libc::IFF_RUNNING) as libc::c_short;
    // SAFETY: the socket is open; `SIOCSIFFLAGS` reads one `ifreq`, which `request` is, with a name
    // that ends in a zero byte.
    checked(
        unsafe {
            libc::ioctl(
                socket.as_raw_fd(),
                libc::SIOCSIFFLAGS as _,
                &raw const request,
            )
        }
        .into(),
    )
    .map(drop)
}

/// The Landlock ABI of this kernel.
pub fn landlock_abi() -> io::Result<u32> {
    /// `LANDLOCK_CREATE_RULESET_VERSION`.
    const VERSION: u32 = 1;
    // SAFETY: with this flag the call takes a null pointer and the size 0, and reads no memory.
    let abi = checked(unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<u8>(),
            0usize,
            VERSION,
        )
    })?;
    u32::try_from(abi).map_err(io::Error::other)
}

/// A write past the file size limit fails with `EFBIG` instead of ending the process.
pub fn ignore_file_size_signal() -> io::Result<()> {
    // SAFETY: the call takes numbers and installs no code of ours as a handler.
    let before = unsafe { libc::signal(libc::SIGXFSZ, libc::SIG_IGN) };
    if before == libc::SIG_ERR {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Ends this process by `signal`, as its worker ended. Returns only if the signal did not end it.
pub fn die_by(signal: i32) {
    // SAFETY: both calls take numbers. The default action replaces a handler of this program, which
    // is not needed any more: the process has nothing left to do.
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
}
