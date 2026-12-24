//! Descriptors that the parent of this process left open (docs/specs/WB-010-tasks.md 10.1). The
//! only `unsafe` code of this crate.

use std::io;
use std::os::fd::{AsRawFd as _, BorrowedFd, RawFd};

use rustix::fs::{Dir, Mode, OFlags};
use rustix::io::FdFlags;

/// The open descriptors of this process. The Linux sandbox has no `/dev/fd`.
#[cfg(target_os = "linux")]
const LIST: &str = "/proc/self/fd";
#[cfg(not(target_os = "linux"))]
const LIST: &str = "/dev/fd";

/// Marks every descriptor above 2 as close-on-exec, so that no child gets one. It closes none.
/// Call it first in `main`: no other thread may exist.
#[allow(unsafe_code)]
pub fn close_on_exec() -> io::Result<()> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let folder = rustix::fs::open(LIST, flags, Mode::empty())?;
    // The list names the handle that reads it, which is closed when the marking starts.
    let own = folder.as_raw_fd();
    let mut open = Vec::new();
    for entry in Dir::new(folder)? {
        let name = entry?;
        let number = name.file_name().to_str().ok();
        if let Some(fd) = number.and_then(|n| n.parse::<RawFd>().ok())
            && fd > 2
            && fd != own
        {
            open.push(fd);
        }
    }
    for fd in open {
        // SAFETY: the list named `fd` as open and it is not the handle of the list, which alone was
        // closed since. No other thread exists that could close it or give its number to another
        // file, so it stays open for this call, which only sets a flag.
        let fd = unsafe { BorrowedFd::borrow_raw(fd) };
        rustix::io::fcntl_setfd(fd, FdFlags::CLOEXEC)?;
    }
    Ok(())
}
