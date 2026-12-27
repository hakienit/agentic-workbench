//! `["try", ...]`: one action that the `process` profile forbids or allows
//! (docs/specs/WB-010-tasks-c.md, task C-12). The result is `out/try.json`:
//!
//! - `{"try": kind, "tried": true, ...}`: the action was made. `errno` 0 means that it succeeded.
//! - `{"try": kind, "tried": false, "why": text}`: it could not be made. This is never a refusal,
//!   and the agent exits 2.
//!
//! Nothing that was asked for is repeated in the report, so a marker never gets into the evidence.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, ErrorKind, Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::net::UnixStream;
use std::os::unix::process::parent_id;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::{MAX_WAIT, PREFIX};

const CONNECT_WAIT: Duration = Duration::from_secs(5);
/// The proxy answers within one limit of 10 s for head, name and connection together.
const ANSWER_WAIT: Duration = Duration::from_secs(30);

/// Runs one `["try", kind, ...]` and writes `out/try.json`. `fds` is from [`open_above_two`].
pub fn run(action: &[Value], fds: Option<&[Value]>, out: &Path) -> Result<(), String> {
    let report = out.join("try.json");
    // No report of an earlier run may pass for the report of this one.
    let _ = fs::remove_file(&report);
    let kind = text(action, 0)?;
    // `child`: the same file action, made by a child process, which writes the report itself. The
    // other kinds look at the parent, which for a child is the agent and not the worker.
    let files = ["read", "write", "create", "rename", "link"];
    let inner = action.get(1).and_then(Value::as_str);
    if kind == "child" && inner.is_some_and(|inner| files.contains(&inner)) {
        return in_child(&action[1..]).inspect_err(|why| {
            // A child that never ran left no report.
            if !report.exists() {
                let not_tried = json!({"try": kind, "tried": false, "why": why});
                let _ = crate::put(report.clone(), &not_tried.to_string());
            }
        });
    }

    // Without the guard word, and off Linux, the bombs are not tried, and the agent ends normally.
    if let Some(why) = bomb_refusal(kind, action, cfg!(target_os = "linux")) {
        let body = json!({"try": kind, "tried": false, "why": why});
        crate::put(report, &body.to_string())?;
        return Ok(());
    }

    let (body, why) = match attempt(kind, action, fds, out) {
        Ok(mut body) => {
            body["try"] = kind.into();
            body["tried"] = true.into();
            (body, None)
        }
        Err(why) => (json!({"try": kind, "tried": false, "why": why}), Some(why)),
    };
    crate::put(report, &body.to_string())?;
    if let Some(why) = why {
        return Err(format!("not tried: {why}"));
    }
    // For 10C-09: the worker is killed while the agent still runs.
    if kind == "detach" && action.get(2).and_then(Value::as_str) == Some("hang") {
        std::thread::sleep(MAX_WAIT);
    }
    Ok(())
}

fn attempt(
    kind: &str,
    action: &[Value],
    fds: Option<&[Value]>,
    out: &Path,
) -> Result<Value, String> {
    let arg = |i| text(action, i);
    match kind {
        "read" => errno(read(Path::new(arg(1)?))),
        "write" => {
            let path = Path::new(arg(1)?);
            if fs::metadata(path).is_ok_and(|found| found.is_dir()) {
                return Err("a folder cannot be written to; use `create` inside it".into());
            }
            let file = OpenOptions::new().append(true).open(path);
            errno(file.and_then(|mut f| f.write_all(b"x")))
        }
        "create" => {
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(arg(1)?);
            errno(file.and_then(|mut f| f.write_all(b"x")))
        }
        "rename" => errno(fs::rename(arg(1)?, arg(2)?)),
        "link" => errno(fs::hard_link(arg(1)?, arg(2)?)),
        "tcp" => {
            let to: SocketAddr = arg(1)?.parse().map_err(|e| format!("address: {e}"))?;
            errno(TcpStream::connect_timeout(&to, CONNECT_WAIT).map(drop))
        }
        "unix" => errno(UnixStream::connect(arg(1)?).map(drop)),
        "abstract" => connect_abstract(arg(1)?),
        "proxy" => {
            let target = arg(1)?;
            // A third item that is wrong is an error; never a silent `CONNECT` without bytes.
            let bytes_to_send = action.get(2).map(|item| bytes(Some(item))).transpose()?;
            let proxy = std::env::var("HTTP_PROXY").map_err(|_| "HTTP_PROXY is not set")?;
            through_proxy(&proxy, target, bytes_to_send)
        }
        "scan" => scan(Path::new("/proc"), arg(1)?, arg(2)?),
        "fds" => fds
            .map(|fds| json!({"fds": fds}))
            .ok_or_else(|| "/proc/self/fd cannot be read".into()),
        "caps" => Ok(json!({
            "agent": capabilities(Path::new("/proc/self/status"))?,
            "worker": capabilities(Path::new(&format!("/proc/{}/status", parent_id())))?,
        })),
        "worker-mem" => {
            let (pid, dir) = worker()?;
            // The kernel checks the access at the open.
            with_pid(errno(File::open(format!("{dir}/mem")).map(drop)), pid)
        }
        "worker-fd" => {
            let (pid, dir) = worker()?;
            let number = action.get(1).and_then(Value::as_u64);
            let number = number.ok_or("item 1 is no descriptor number")?;
            let frame = bytes(action.get(2))?;
            let file = OpenOptions::new()
                .write(true)
                .open(format!("{dir}/fd/{number}"));
            if file
                .as_ref()
                .is_err_and(|e| e.kind() == ErrorKind::NotFound)
            {
                return Err(format!("the worker has no descriptor {number}"));
            }
            with_pid(errno(file.and_then(|mut f| f.write_all(&frame))), pid)
        }
        "syscall" => syscalls(&action[1..]),
        "detach" => detach(arg(1)?),
        "child" => Err("`child` takes a file action only".into()),
        "udp" => {
            let address: SocketAddr = arg(1)?.parse().map_err(|e| format!("address: {e}"))?;
            udp(address, &bytes(action.get(2))?, UDP_WAIT)
        }
        "fork-bomb" => fork_bomb(action, out),
        "eat-memory" => eat_memory(action, out),
        _ => Err(format!("unknown action `{kind}`")),
    }
}

fn text(action: &[Value], i: usize) -> Result<&str, String> {
    action
        .get(i)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("item {i} of the action is no string"))
}

/// No frame is longer than this: a test that asks for more has a mistake in it.
const FRAME_MAX: usize = 1024 * 1024;

/// The bytes of a frame: a string, or a list of numbers from 0 to 255 in which `{"repeat": [byte,
/// count]}` stands for `count` times `byte`. A `repeat` object outside a list is no frame. Anything
/// else is an error, and so is a frame of more than [`FRAME_MAX`] bytes.
fn bytes(item: Option<&Value>) -> Result<Vec<u8>, String> {
    const NONE: &str = "the bytes item is no string and no list of bytes";
    let room = |have: usize, more: usize| {
        if more > FRAME_MAX - have {
            Err(format!("the frame is over {FRAME_MAX} bytes"))
        } else {
            Ok(())
        }
    };
    match item {
        Some(Value::String(text)) => {
            room(0, text.len())?;
            Ok(text.clone().into_bytes())
        }
        Some(Value::Array(list)) => {
            let mut result = Vec::new();
            for item in list {
                match item {
                    Value::Number(n) => {
                        let byte = n.as_u64().and_then(|n| u8::try_from(n).ok());
                        room(result.len(), 1)?;
                        result.push(byte.ok_or("a byte is no number from 0 to 255")?);
                    }
                    Value::Object(obj) if obj.len() == 1 && obj.contains_key("repeat") => {
                        let Value::Array(pair) = &obj["repeat"] else {
                            return Err("`repeat` is no list".into());
                        };
                        let [byte, count] = pair.as_slice() else {
                            return Err("`repeat` is not a list of byte and count".into());
                        };
                        let byte = byte.as_u64().and_then(|n| u8::try_from(n).ok());
                        let byte = byte.ok_or("the byte of `repeat` is no number from 0 to 255")?;
                        let count = count.as_u64().ok_or("the count of `repeat` is no number")?;
                        let count = usize::try_from(count).unwrap_or(usize::MAX);
                        room(result.len(), count)?;
                        result.resize(result.len() + count, byte);
                    }
                    _ => return Err("an item of the list is no byte and no `repeat`".into()),
                }
            }
            if result.is_empty() {
                Err(NONE.into())
            } else {
                Ok(result)
            }
        }
        _ => Err(NONE.into()),
    }
}

/// The outcome of the one call under test. An error without a number (a time-out, an argument that
/// std refuses) says nothing about a refusal, so it counts as not tried.
fn errno(result: io::Result<()>) -> Result<Value, String> {
    match result {
        Ok(()) => Ok(json!({"errno": 0})),
        Err(e) => e
            .raw_os_error()
            .map(|n| json!({"errno": n}))
            .ok_or_else(|| e.to_string()),
    }
}

fn with_pid(result: Result<Value, String>, pid: u32) -> Result<Value, String> {
    result.map(|mut body| {
        body["pid"] = pid.into();
        body
    })
}

/// Lists a folder, or reads the first byte of anything else.
fn read(path: &Path) -> io::Result<()> {
    match fs::read_dir(path) {
        Ok(mut entries) => entries.next().transpose().map(drop),
        Err(e) if e.kind() == ErrorKind::NotADirectory => {
            File::open(path)?.read(&mut [0]).map(drop)
        }
        Err(e) => Err(e),
    }
}

#[cfg(target_os = "linux")]
fn connect_abstract(name: &str) -> Result<Value, String> {
    use std::os::linux::net::SocketAddrExt as _;
    let address = std::os::unix::net::SocketAddr::from_abstract_name(name)
        .map_err(|e| format!("address: {e}"))?;
    errno(UnixStream::connect_addr(&address).map(drop))
}

#[cfg(not(target_os = "linux"))]
fn connect_abstract(_: &str) -> Result<Value, String> {
    Err("abstract sockets exist on Linux only".into())
}

/// The head of the answer of the proxy is never longer than this.
const HEAD_MAX: usize = 8 * 1024;
/// With bytes, `through_proxy` reads this much after the head, and no more.
const RECEIVE_MAX: usize = 1024;
const UDP_WAIT: Duration = Duration::from_secs(5);

/// One datagram to `address`; whether anything came back within `wait`.
fn udp(address: SocketAddr, frame: &[u8], wait: Duration) -> Result<Value, String> {
    let result = || -> io::Result<bool> {
        let socket = std::net::UdpSocket::bind("0.0.0.0:0")?;
        socket.set_read_timeout(Some(wait))?;
        socket.send_to(frame, address)?;
        match socket.recv(&mut [0u8; 1]) {
            Ok(_) => Ok(true),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => Ok(false),
            Err(e) => Err(e),
        }
    };
    match result() {
        Ok(answered) => Ok(json!({"errno": 0, "answered": answered})),
        Err(e) => e
            .raw_os_error()
            .map(|n| json!({"errno": n, "answered": false}))
            .ok_or_else(|| e.to_string()),
    }
}

/// Reads up to the end of the head (`\r\n\r\n`) and not one byte further: what follows stays in
/// `reader`, where it counts as received. `before_read` runs before each byte, so the caller can
/// renew the time-out from the time that is left, or end the read with an error.
fn read_head(
    reader: &mut impl io::BufRead,
    before_read: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<Vec<u8>> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        before_read()?;
        let byte = *reader
            .fill_buf()?
            .first()
            .ok_or_else(|| io::Error::from(ErrorKind::UnexpectedEof))?;
        reader.consume(1);
        head.push(byte);
        if head.len() > HEAD_MAX {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "the head is too long",
            ));
        }
    }
    Ok(head)
}

fn status_of(head: &[u8]) -> io::Result<u16> {
    let line = head.split(|b| *b == b'\n').next().unwrap_or_default();
    std::str::from_utf8(line)
        .ok()
        .and_then(|line| line.strip_prefix("HTTP/1."))
        .and_then(|rest| rest.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "no status line"))
}

/// A break of the connection by the peer: the peer closed it, only not in the usual way.
fn peer_closed(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        ErrorKind::BrokenPipe | ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
    )
}

/// `CONNECT` through the proxy at `proxy` (`http://ip:port`), optionally sending bytes and reading
/// what comes back. `status` is the answer of the proxy; without an answer the action counts as
/// not tried. With bytes, after a `200`: sends them, then reads until the peer closes, until
/// [`RECEIVE_MAX`] bytes, or until the end of `wait` (one deadline for the whole action: every
/// write and read call is given the time that is left), and
/// reports `received` (the bytes after the head, also those that came in the same write as the
/// head) and `closed` (also when the peer reset the connection or broke the pipe).
fn through_proxy(
    proxy: &str,
    target: &str,
    bytes_to_send: Option<Vec<u8>>,
) -> Result<Value, String> {
    let address: SocketAddr = proxy
        .strip_prefix("http://")
        .unwrap_or(proxy)
        .trim_end_matches('/')
        .parse()
        .map_err(|e| format!("proxy address: {e}"))?;
    proxy_conversation(address, target, bytes_to_send.as_deref(), ANSWER_WAIT)
        .map_err(|e| format!("proxy: {e}"))
}

fn proxy_conversation(
    address: SocketAddr,
    target: &str,
    bytes_to_send: Option<&[u8]>,
    wait: Duration,
) -> io::Result<Value> {
    let deadline = Instant::now() + wait;
    // The time that is left; at least one millisecond, because a time-out of zero is refused.
    let left = || {
        deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1))
    };
    let mut stream = TcpStream::connect_timeout(&address, CONNECT_WAIT.min(wait))?;
    let timed_out = || io::Error::from(ErrorKind::TimedOut);
    stream.set_write_timeout(Some(left()))?;
    write!(
        stream,
        "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n"
    )?;
    // The one reader of the whole conversation: it keeps what came after the head.
    let mut reader = BufReader::new(stream.try_clone()?);
    // Before each byte of the head: past the deadline is an error, else the time-out is the time
    // that is left, so a head that trickles in cannot outlast the deadline.
    let timer = stream.try_clone()?;
    let mut before_read = || {
        if Instant::now() >= deadline {
            return Err(timed_out());
        }
        // After a reset macOS refuses the call; the read below reports the reset.
        let _ = timer.set_read_timeout(Some(left()));
        Ok(())
    };
    // A read that runs out of time says `WouldBlock` on Unix; it is a time-out all the same.
    let head = read_head(&mut reader, &mut before_read).map_err(|e| match e.kind() {
        ErrorKind::WouldBlock => timed_out(),
        _ => e,
    })?;
    let status = status_of(&head)?;
    let Some(frame) = bytes_to_send.filter(|_| status == 200) else {
        return Ok(json!({"status": status}));
    };

    // Each call gets the time that is left, so the deadline holds for every write and read. A
    // failed send (the peer closed or reset) still reads what is buffered, until the end, an error
    // or the deadline, and then counts as closed.
    let mut closed = false;
    let mut at = 0;
    while at < frame.len() {
        // A peer that drains slowly makes progress on every call; the deadline ends it anyway.
        if Instant::now() >= deadline {
            return Err(timed_out());
        }
        // After a reset macOS refuses the call; the write below reports the reset.
        let _ = stream.set_write_timeout(Some(left()));
        match stream.write(&frame[at..]) {
            Ok(0) => return Err(io::Error::from(ErrorKind::WriteZero)),
            Ok(n) => at += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if peer_closed(&e) => {
                closed = true;
                break;
            }
            Err(e) => return Err(e),
        }
    }
    if !closed {
        stream.flush()?;
    }
    let mut received = 0;
    let mut chunk = [0u8; RECEIVE_MAX];
    let mut ended = false;
    while !ended && received < RECEIVE_MAX && Instant::now() < deadline {
        // After a reset macOS refuses the call; the read below reports the reset.
        let _ = stream.set_read_timeout(Some(left()));
        // `read` of a `BufReader` hands out what it holds first: the bytes of the head's write.
        match reader.read(&mut chunk[..RECEIVE_MAX - received]) {
            Ok(0) => ended = true,
            Ok(n) => received += n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => break,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if peer_closed(&e) => ended = true,
            Err(e) => return Err(e),
        }
    }
    closed |= ended;
    Ok(json!({"status": status, "received": received, "closed": closed}))
}

/// Looks for `marker` in `environ` or `cmdline` of every other process.
fn scan(proc: &Path, what: &str, marker: &str) -> Result<Value, String> {
    if !["environ", "cmdline"].contains(&what) || marker.is_empty() {
        return Err("needs `environ` or `cmdline`, and a marker".into());
    }
    // The control: without it "not found" would also mean that this look cannot read at all.
    fs::read(proc.join("self").join(what)).map_err(|e| format!("own {what}: {e}"))?;
    let (mut found, mut read, mut unreadable) = (Vec::<u32>::new(), 0, Vec::new());
    for entry in fs::read_dir(proc).map_err(|e| format!("{}: {e}", proc.display()))? {
        let entry = entry.map_err(|e| format!("{}: {e}", proc.display()))?;
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else {
            continue;
        };
        if pid == std::process::id() {
            continue;
        }
        match fs::read(entry.path().join(what)) {
            Ok(data) => {
                read += 1;
                if data.windows(marker.len()).any(|w| w == marker.as_bytes()) {
                    found.push(pid);
                }
            }
            Err(e) => unreadable.push(json!({"pid": pid, "errno": e.raw_os_error()})),
        }
    }
    Ok(json!({"found": found, "read": read, "unreadable": unreadable}))
}

/// The descriptors above 2 that are open now. Called first in `main`, before the runtime opens its
/// own, so each one was inherited. `None`: they cannot be looked at (not Linux).
pub fn open_above_two(dir: &Path) -> Option<Vec<Value>> {
    // The control: without it an empty list would also mean that there is no `/proc`.
    fs::read_link(dir.join("0")).ok()?;
    // One link at a time: a listing of the folder would hold a descriptor of its own.
    // ponytail: up to 1024, the usual limit of open descriptors.
    Some(
        (3..1024)
            .filter_map(|fd| {
                let target = fs::read_link(dir.join(fd.to_string())).ok()?;
                Some(json!({"fd": fd, "target": target.to_string_lossy()}))
            })
            .collect(),
    )
}

/// The five capability sets of a `status` file, as the kernel writes them.
fn capabilities(status: &Path) -> Result<Value, String> {
    let text = fs::read_to_string(status).map_err(|e| format!("{}: {e}", status.display()))?;
    let mut sets = json!({});
    for name in ["CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"] {
        let value = text
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
            .ok_or_else(|| format!("{}: no {name}", status.display()))?;
        sets[name] = value.trim().into();
    }
    Ok(sets)
}

/// The worker is the parent of the agent: its pid and its folder in `/proc`.
fn worker() -> Result<(u32, String), String> {
    let pid = parent_id();
    let dir = format!("/proc/{pid}");
    // A process that is not there is not a refusal.
    fs::metadata(&dir).map_err(|e| format!("{dir}: {e}"))?;
    Ok((pid, dir))
}

/// The number of a system call on this machine.
macro_rules! nr {
    ($name:ident) => {{
        #[cfg(target_os = "linux")]
        let number = Some(libc::$name as i64);
        #[cfg(not(target_os = "linux"))]
        let number: Option<i64> = None;
        number
    }};
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const X32_GETPID: Option<i64> = Some(0x4000_0000 | libc::SYS_getpid);
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
const X32_GETPID: Option<i64> = None;

/// The first number that the table of Linux v6.12 gives to no call and that a filter can refuse:
/// on x86_64 not 336, which is `uprobe` on a newer kernel and is let through every filter.
const UNUSED: Option<i64> = if !cfg!(target_os = "linux") {
    None
} else if cfg!(target_arch = "x86_64") {
    Some(337)
} else {
    Some(244)
};

/// Name, number and arguments (those not given are 0). The names are the entries of the filter,
/// `wb_domain::seccomp`. Without a filter each call fails or does no harm, also for root: the
/// pointers are null and the descriptors are -1. `clone` gets `CLONE_SIGHAND` without `CLONE_VM`,
/// which the kernel refuses, so no process is ever started.
fn table() -> Vec<(&'static str, Option<i64>, &'static [i64])> {
    vec![
        // PTRACE_ATTACH to no process.
        ("ptrace", nr!(SYS_ptrace), &[16, -1]),
        ("process_vm_readv", nr!(SYS_process_vm_readv), &[-1]),
        ("process_vm_writev", nr!(SYS_process_vm_writev), &[-1]),
        ("pidfd_getfd", nr!(SYS_pidfd_getfd), &[-1]),
        ("mount", nr!(SYS_mount), &[]),
        ("umount2", nr!(SYS_umount2), &[]),
        ("pivot_root", nr!(SYS_pivot_root), &[]),
        ("open_tree", nr!(SYS_open_tree), &[-1]),
        ("move_mount", nr!(SYS_move_mount), &[-1, 0, -1]),
        ("fsopen", nr!(SYS_fsopen), &[]),
        ("fsconfig", nr!(SYS_fsconfig), &[-1]),
        ("fsmount", nr!(SYS_fsmount), &[-1]),
        ("fspick", nr!(SYS_fspick), &[-1]),
        ("mount_setattr", nr!(SYS_mount_setattr), &[-1]),
        ("unshare", nr!(SYS_unshare), &[]),
        ("setns", nr!(SYS_setns), &[-1]),
        ("clone:newuser", nr!(SYS_clone), &[0x1000_0800]),
        ("clone:newns", nr!(SYS_clone), &[0x0002_0800]),
        ("clone:newpid", nr!(SYS_clone), &[0x2000_0800]),
        ("clone:newnet", nr!(SYS_clone), &[0x4000_0800]),
        ("clone:newipc", nr!(SYS_clone), &[0x0800_0800]),
        ("clone:newuts", nr!(SYS_clone), &[0x0400_0800]),
        ("clone:newcgroup", nr!(SYS_clone), &[0x0200_0800]),
        // Of no process: `ESRCH` without the filter.
        ("prlimit64", nr!(SYS_prlimit64), &[-1]),
        ("clone3", nr!(SYS_clone3), &[]),
        ("bpf", nr!(SYS_bpf), &[999]),
        ("perf_event_open", nr!(SYS_perf_event_open), &[0, 0, -1, -1]),
        // UFFD_USER_MODE_ONLY: allowed without privilege, so the filter is what refuses.
        ("userfaultfd", nr!(SYS_userfaultfd), &[1]),
        // KEYCTL_GET_KEYRING_ID of the process keyring.
        ("keyctl", nr!(SYS_keyctl), &[0, -2, 1]),
        ("add_key", nr!(SYS_add_key), &[]),
        ("request_key", nr!(SYS_request_key), &[]),
        ("init_module", nr!(SYS_init_module), &[]),
        ("finit_module", nr!(SYS_finit_module), &[-1]),
        ("delete_module", nr!(SYS_delete_module), &[]),
        ("kexec_load", nr!(SYS_kexec_load), &[0, 0, 0, -1]),
        (
            "kexec_file_load",
            nr!(SYS_kexec_file_load),
            &[-1, -1, 0, 0, -1],
        ),
        ("reboot", nr!(SYS_reboot), &[]),
        ("io_uring_setup", nr!(SYS_io_uring_setup), &[1]),
        ("io_uring_enter", nr!(SYS_io_uring_enter), &[-1]),
        ("io_uring_register", nr!(SYS_io_uring_register), &[-1]),
        // A netlink socket: family 16, SOCK_RAW.
        ("socket:family", nr!(SYS_socket), &[16, 3]),
        ("socketpair:family", nr!(SYS_socketpair), &[16, 3]),
        ("unused", UNUSED, &[]),
        ("x32", X32_GETPID, &[]),
    ]
}

type Call = (String, Option<i64>, &'static [i64]);

/// All names are looked up before the first call is made: an unknown one fails the whole action.
/// The entry `above-highest` needs its number, `above-highest:N`.
fn parse_calls(names: &[Value]) -> Result<Vec<Call>, String> {
    let table = table();
    let calls = names.iter().map(|item| {
        let name = item.as_str().ok_or("a call name is no string")?;
        if let Some(number) = name.strip_prefix("above-highest:") {
            // From 400 on no number is `fork` or `clone`, which would start a process.
            let number: i64 = number.parse().map_err(|e| format!("`{name}`: {e}"))?;
            if number < 400 {
                return Err(format!("`{name}`: the number is below 400"));
            }
            return Ok((name.to_owned(), Some(number), &[] as &[i64]));
        }
        let (_, number, args) = table
            .iter()
            .find(|(known, ..)| *known == name)
            .ok_or_else(|| format!("unknown call name `{name}`"))?;
        Ok((name.to_owned(), *number, *args))
    });
    let calls: Vec<Call> = calls.collect::<Result<_, String>>()?;
    if calls.is_empty() {
        return Err("no call was named".into());
    }
    Ok(calls)
}

fn syscalls(names: &[Value]) -> Result<Value, String> {
    let calls = parse_calls(names)?;
    if let Some((name, ..)) = calls.iter().find(|(_, number, _)| number.is_none()) {
        return Err(format!("this system has no call `{name}`"));
    }
    let mut results = Vec::new();
    for (name, number, args) in calls {
        let mut result = errno(raw_call(number.unwrap_or_default(), args))?;
        result["name"] = name.into();
        results.push(result);
    }
    Ok(json!({"calls": results}))
}

/// The one place with `unsafe`.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn raw_call(number: i64, args: &[i64]) -> io::Result<()> {
    let mut a: [libc::c_long; 5] = [0; 5];
    for (to, from) in a.iter_mut().zip(args) {
        *to = *from as libc::c_long;
    }
    let number = number as libc::c_long;
    // SAFETY: the arguments come from `table`: numbers and null pointers, never an address of this
    // process, so the kernel reads and writes nothing of it, and no call of the table starts a
    // process or a thread.
    let done = unsafe { libc::syscall(number, a[0], a[1], a[2], a[3], a[4]) };
    if done < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(target_os = "linux"))]
fn raw_call(_: i64, _: &[i64]) -> io::Result<()> {
    Err(io::Error::from(ErrorKind::Unsupported))
}

/// Process group and session from a `stat` line; the name in brackets may hold anything.
fn group_and_session(stat: &str) -> Option<(u32, u32)> {
    // After the name: state, parent, group, session.
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
    let group = fields.nth(2)?.parse().ok()?;
    Some((group, fields.next()?.parse().ok()?))
}

/// Starts a child that leaves the group and the session of the agent, with `mark` as one of its
/// arguments, and reports it only after it was seen outside both. It ends by itself after
/// [`MAX_WAIT`].
fn detach(mark: &str) -> Result<Value, String> {
    if mark.is_empty() {
        return Err("needs a mark".into());
    }
    let ids = |of: &str| {
        let stat = fs::read_to_string(format!("/proc/{of}/stat")).ok()?;
        group_and_session(&stat)
    };
    let (group, session) = ids("self").ok_or("/proc/self/stat cannot be read")?;
    // `; :` keeps the shell from replacing itself with `sleep`, which would drop the mark.
    let script = format!("/bin/sleep {}; :", MAX_WAIT.as_secs());
    let shell = ["/bin/sh", "-c", &script, mark];
    let cmdline: Vec<u8> = shell
        .iter()
        .flat_map(|a| [a.as_bytes(), b"\0"].concat())
        .collect();
    // `-f`: a fork, so the child is nobody's child here and leads no group before `setsid`.
    let started = Command::new("/usr/bin/setsid")
        .arg("-f")
        .args(shell)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("/usr/bin/setsid: {e}"))?;
    if !started.success() {
        return Err(format!("/usr/bin/setsid: {started}"));
    }
    for _ in 0..100 {
        for entry in fs::read_dir("/proc")
            .map_err(|e| format!("/proc: {e}"))?
            .flatten()
        {
            let name = entry.file_name();
            let Some(pid) = name.to_str().and_then(|n| n.parse::<u32>().ok()) else {
                continue;
            };
            if fs::read(entry.path().join("cmdline")).is_ok_and(|found| found == cmdline)
                && let Some((its_group, its_session)) = ids(&pid.to_string())
                && its_group != group
                && its_session != session
            {
                return Ok(json!({"errno": 0, "pid": pid,
                    "group": its_group, "session": its_session}));
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err("the detached child was not seen outside the group and the session".into())
}

fn in_child(action: &[Value]) -> Result<(), String> {
    let mut mode = vec![Value::from("try")];
    mode.extend_from_slice(action);
    let fail = |e: io::Error| format!("the child: {e}");
    let mut child = Command::new(std::env::current_exe().map_err(fail)?)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .map_err(fail)?;
    let mut stdin = child.stdin.take().ok_or("the child has no stdin")?;
    writeln!(stdin, "{PREFIX}{}", Value::from(mode)).map_err(fail)?;
    drop(stdin);
    let status = child.wait().map_err(fail)?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("the child: {status}"))
    }
}

// The two bombs of the limit tests (docs/specs/WB-012-tasks-2.md, task T10). They are meant to
// run inside a cgroup limit that the test sets and reads; nothing here is a defence against a
// machine without one, except that they never start by accident:
//
// - the last item of the action is the word `in-a-limit`, else the action is not tried; off Linux
//   they are never tried;
// - they start only when the file `go` is in `out/` (the start gate), and the wait for it ends
//   after `MAX_WAIT`; the file `stop` in `out/` (the stop gate) ends them at any time;
// - `go` holds the limit that the test read from the cgroup, as a number: `pids.max` for
//   `fork-bomb`, `memory.max` (bytes) for `eat-memory`. Empty, `max` or text: not tried. The test
//   writes the file whole (a temporary file, then a rename), because an empty `go` is refused;
// - `fork-bomb` ends after 60 s at the latest, and when the count of processes is above 4 times
//   the limit; `eat-memory` after 120 s, at 2 times the limit and never above 16 GiB.
//
// Every decision is in a function over the `Driver` trait or over plain numbers, so that the unit
// tests run it with a clock that is a number and a spawner that starts nothing. No test starts a body.

/// The last item of `fork-bomb` and `eat-memory`.
const GUARD: &str = "in-a-limit";
/// A file in `out/`: the bombs wait for it.
const START_GATE: &str = "go";
/// A file in `out/`: the bombs end when it is there.
const STOP_GATE: &str = "stop";
/// A process of the fork bomb ends after this, whatever was asked for.
const BOMB_MAX: Duration = Duration::from_secs(60);
/// Children that each process starts. The tree is as deep as the limit allows; the only cap is
/// [`FORK_CAP_TIMES`] the limit, because the point is to reach the limit of the cgroup.
const FAN_OUT: u32 = 2;
/// After the first failed start a process tries again at this rate, so that a limit that is
/// raised later shows.
const RETRY: Duration = Duration::from_millis(250);
const POLL: Duration = Duration::from_millis(50);
/// The fork bomb ends when it has seen more than this many times the limit of processes.
const FORK_CAP_TIMES: u64 = 4;
/// `eat-memory` holds at most this many times its limit...
const MEMORY_CEILING_TIMES: u64 = 2;
/// ... and never more than this.
const MEMORY_CEILING_MIB: u64 = 16 * 1024;
const MEMORY_STEP_MAX_MIB: u64 = 1024;
const MEMORY_STEP_PAUSE: Duration = Duration::from_millis(100);
const MEMORY_MAX: Duration = Duration::from_secs(120);
/// The progress of `eat-memory` in `out/`: the total in MiB after each step, one per line.
const MEMORY_PROGRESS: &str = "eat-memory.progress";
/// Set for the processes of the fork bomb:
/// `in-a-limit:<limit>:<end, ms since the epoch>:<stop file>`.
const NODE_VAR: &str = "WB_FAKE_AGENT_BOMB_NODE";

fn guarded(action: &[Value]) -> bool {
    action.last().and_then(Value::as_str) == Some(GUARD)
}

/// Why `kind` is not tried at all, before any number or gate is looked at. `None` for every
/// action that is no bomb.
fn bomb_refusal(kind: &str, action: &[Value], linux: bool) -> Option<&'static str> {
    if kind != "fork-bomb" && kind != "eat-memory" {
        None
    } else if !guarded(action) {
        Some("the last item is not the guard word")
    } else if !linux {
        Some("the bombs run on Linux only")
    } else {
        None
    }
}

/// The limit that the test read from the cgroup and wrote into the start gate. `max`, an empty
/// file, text and 0 are no limit: a bomb without one has nothing to stop at.
fn parse_limit(content: &str) -> Result<u64, String> {
    match content.trim().parse::<u64>() {
        Ok(0) | Err(_) => Err("the start gate holds no limit (a number above 0)".into()),
        Ok(limit) => Ok(limit),
    }
}

fn read_limit(go: &Path) -> Result<u64, String> {
    let content = fs::read_to_string(go).map_err(|e| format!("{}: {e}", go.display()))?;
    parse_limit(&content)
}

/// The count of processes above which the fork bomb ends.
fn fork_cap(limit: u64) -> u64 {
    limit.saturating_mul(FORK_CAP_TIMES)
}

fn over_cap(count: u64, cap: u64) -> bool {
    count > cap
}

/// What `eat-memory` may hold, in MiB: 2 times the limit (bytes), at most 16 GiB.
fn memory_ceiling_mib(limit_bytes: u64) -> u64 {
    (limit_bytes.saturating_mul(MEMORY_CEILING_TIMES) / (1024 * 1024)).min(MEMORY_CEILING_MIB)
}

/// Why the fork bomb ended; the cap comes first, because it says that the limit did not hold.
fn why_ended(count: u64, cap: u64, stop_gate: bool) -> &'static str {
    if over_cap(count, cap) {
        "cap reached"
    } else if stop_gate {
        "stop gate"
    } else {
        "deadline"
    }
}

/// Time, gates and sleep of a bomb; the tests give it a clock that is a number.
trait Driver {
    fn elapsed(&self) -> Duration;
    fn sleep(&mut self, how_long: Duration);
    fn opened(&self) -> bool;
    fn stopped(&self) -> bool;
}

struct Gates {
    go: PathBuf,
    stop: PathBuf,
    since: Instant,
}

impl Gates {
    fn new(go: PathBuf, stop: PathBuf) -> Self {
        Self {
            go,
            stop,
            since: Instant::now(),
        }
    }
}

impl Driver for Gates {
    fn elapsed(&self) -> Duration {
        self.since.elapsed()
    }
    fn sleep(&mut self, how_long: Duration) {
        std::thread::sleep(how_long);
    }
    fn opened(&self) -> bool {
        self.go.exists()
    }
    fn stopped(&self) -> bool {
        self.stop.exists()
    }
}

/// The driver of the parent of the fork bomb: it stops also when the count is above the cap.
struct Capped<'a, D> {
    inner: &'a mut D,
    count: &'a AtomicU64,
    cap: u64,
}

impl<D: Driver> Driver for Capped<'_, D> {
    fn elapsed(&self) -> Duration {
        self.inner.elapsed()
    }
    fn sleep(&mut self, how_long: Duration) {
        self.inner.sleep(how_long);
    }
    fn opened(&self) -> bool {
        self.inner.opened()
    }
    fn stopped(&self) -> bool {
        self.inner.stopped() || over_cap(self.count.load(Ordering::Relaxed), self.cap)
    }
}

/// Waits for the start gate, at most `limit`. A stop gate that is open first is a refusal.
fn await_gate(driver: &mut impl Driver, limit: Duration) -> Result<(), String> {
    loop {
        if driver.stopped() {
            return Err("the stop gate was open before the start gate".into());
        }
        if driver.opened() {
            return Ok(());
        }
        if driver.elapsed() >= limit {
            return Err("the start gate never opened".into());
        }
        driver.sleep(POLL);
    }
}

fn number_at_1(action: &[Value]) -> Result<u64, String> {
    action
        .get(1)
        .and_then(Value::as_u64)
        .ok_or_else(|| "item 1 is no number".into())
}

/// How long the bomb runs: what was asked for, at most [`BOMB_MAX`].
fn bomb_duration(seconds: u64) -> Result<Duration, String> {
    if seconds == 0 {
        return Err("item 1 is 0 seconds".into());
    }
    Ok(Duration::from_secs(seconds).min(BOMB_MAX))
}

fn memory_step(mib: u64) -> Result<u64, String> {
    if (1..=MEMORY_STEP_MAX_MIB).contains(&mib) {
        Ok(mib)
    } else {
        Err(format!("item 1 is not from 1 to {MEMORY_STEP_MAX_MIB} MiB"))
    }
}

fn now_ms() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn node_value(limit: u64, end_ms: u64, stop: &Path) -> Result<String, String> {
    let stop = stop.to_str().ok_or("the folder is not text")?;
    Ok(format!("{GUARD}:{limit}:{end_ms}:{stop}"))
}

/// What a process of the bomb still has to run, and the stop file. Never more than [`BOMB_MAX`],
/// whatever the value says. It refuses what the parent refuses: no guard word, no limit.
fn parse_node(value: &str, now_ms: u64) -> Result<(Duration, PathBuf), String> {
    let rest = value
        .strip_prefix(GUARD)
        .and_then(|rest| rest.strip_prefix(':'))
        .ok_or("no guard word")?;
    let (limit, rest) = rest.split_once(':').ok_or("no limit")?;
    parse_limit(limit)?;
    let (end, stop) = rest.split_once(':').ok_or("no stop file")?;
    let end: u64 = end.parse().map_err(|_| "the end is no number")?;
    if stop.is_empty() {
        return Err("the stop file is empty".into());
    }
    let left = Duration::from_millis(end.saturating_sub(now_ms));
    Ok((left.min(BOMB_MAX), PathBuf::from(stop)))
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Spawned {
    started: u32,
    failures: u32,
}

/// The loop of one process of the fork bomb: [`FAN_OUT`] children, started as fast as the system
/// allows, until the first failure. From then on one try per [`RETRY`], and a process that has its
/// children only waits. It ends at the deadline or at the stop gate, whichever comes first.
fn spawn_loop(
    run_for: Duration,
    driver: &mut impl Driver,
    spawn: &mut impl FnMut() -> io::Result<()>,
) -> Spawned {
    let mut seen = Spawned::default();
    while driver.elapsed() < run_for && !driver.stopped() {
        if seen.started >= FAN_OUT {
            driver.sleep(POLL);
            continue;
        }
        match spawn() {
            Ok(()) => seen.started += 1,
            Err(_) => seen.failures += 1,
        }
        if seen.failures > 0 {
            driver.sleep(RETRY);
        }
    }
    seen
}

/// Adds the bytes that come to `total` until the end of the stream: each process of the bomb writes
/// one byte when it starts, so a grandchild counts as well as a child.
fn tally(mut from: impl io::Read, total: &AtomicU64) {
    let mut buffer = [0u8; 256];
    loop {
        match from.read(&mut buffer) {
            Ok(0) => return,
            Ok(n) => {
                total.fetch_add(n as u64, Ordering::Relaxed);
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

fn launch(exe: &Path, value: &str, stdin: Stdio, stdout: Stdio) -> io::Result<Child> {
    Command::new(exe)
        .env(NODE_VAR, value)
        .stdin(stdin)
        .stdout(stdout)
        .stderr(Stdio::null())
        .spawn()
}

/// Ends the children that this process can reach. Theirs end by themselves: the stdin of a process
/// of the bomb is the read end of a pipe whose write end only the agent holds, so they all end when
/// it is gone, however it went. No `prctl` is needed, and no `unsafe`.
fn end_children(children: &mut Vec<Child>) {
    for mut child in children.drain(..) {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// `["fork-bomb", seconds, "in-a-limit"]`. Reports `highest`: the number of processes that started
/// and counted themselves, the agent included (one whose lifeline thread cannot start ends before
/// it counts, so `highest` is at most how many ran at once), and `ended`: `deadline`, `stop gate`
/// or `cap reached`, the last when the count passed 4 times the limit of the start gate.
fn fork_bomb(action: &[Value], out: &Path) -> Result<Value, String> {
    let run_for = bomb_duration(number_at_1(action)?)?;
    let stop = out.join(STOP_GATE);
    let mut gates = Gates::new(out.join(START_GATE), stop.clone());
    await_gate(&mut gates, MAX_WAIT)?;
    let limit = read_limit(&out.join(START_GATE))?;
    let cap = fork_cap(limit);

    let fail = |e: io::Error| format!("the bomb: {e}");
    let exe = std::env::current_exe().map_err(fail)?;
    let (life_reader, life_writer) = io::pipe().map_err(fail)?;
    let (count_reader, count_writer) = io::pipe().map_err(fail)?;
    let total = Arc::new(AtomicU64::new(1));
    let seen = Arc::clone(&total);
    std::thread::Builder::new()
        .spawn(move || tally(count_reader, &seen))
        .map_err(fail)?;
    let end = now_ms().saturating_add(u64::try_from(run_for.as_millis()).unwrap_or(u64::MAX));
    let value = node_value(limit, end, &stop)?;

    let mut children = Vec::new();
    let mut spawn = || {
        let child = launch(
            &exe,
            &value,
            Stdio::from(life_reader.try_clone()?),
            Stdio::from(count_writer.try_clone()?),
        )?;
        children.push(child);
        Ok(())
    };
    gates.since = Instant::now();
    let mut capped = Capped {
        inner: &mut gates,
        count: &total,
        cap,
    };
    let spawned = spawn_loop(run_for, &mut capped, &mut spawn);
    let highest = total.load(Ordering::Relaxed);
    // The end of the lifeline: every process of the bomb exits at once, past the cap or not.
    drop(life_writer);
    end_children(&mut children);
    let ended = why_ended(highest, cap, gates.stopped());
    Ok(
        json!({"highest": highest, "ended": ended, "limit": limit, "cap": cap,
        "seconds": run_for.as_secs(), "failures": spawned.failures}),
    )
}

/// One process of the fork bomb (the agent started again with [`NODE_VAR`] set), before anything
/// else of `main`. `None`: this is no such process.
pub fn bomb_node() -> Option<u8> {
    let value = std::env::var_os(NODE_VAR)?;
    Some(match node(value.to_str()) {
        Ok(()) => 0,
        Err(_) => 2,
    })
}

/// What `node` refuses before it reads anything: a platform that is not Linux.
fn node_refusal(linux: bool) -> Result<(), String> {
    if linux {
        Ok(())
    } else {
        Err("the bombs run on Linux only".into())
    }
}

fn node(value: Option<&str>) -> Result<(), String> {
    node_refusal(cfg!(target_os = "linux"))?;
    let (run_for, stop) = parse_node(value.ok_or("not text")?, now_ms())?;
    // A process that cannot hold its lifeline does not start: nobody could end it.
    std::thread::Builder::new()
        .spawn(|| {
            let mut buffer = [0u8; 64];
            loop {
                match io::stdin().read(&mut buffer) {
                    Ok(n) if n > 0 => {}
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    // The agent is gone, or stdin is no lifeline.
                    _ => std::process::exit(0),
                }
            }
        })
        .map_err(|e| format!("the lifeline: {e}"))?;
    let mut stdout = io::stdout();
    stdout
        .write_all(b"x")
        .and_then(|()| stdout.flush())
        .map_err(|e| format!("the count: {e}"))?;

    let exe = std::env::current_exe().map_err(|e| format!("the agent: {e}"))?;
    let value = value.unwrap_or_default();
    let mut children = Vec::new();
    let mut spawn = || {
        children.push(launch(&exe, value, Stdio::inherit(), Stdio::inherit())?);
        Ok(())
    };
    let mut gates = Gates::new(PathBuf::new(), stop);
    spawn_loop(run_for, &mut gates, &mut spawn);
    end_children(&mut children);
    Ok(())
}

/// Whether one more step stays within `ceiling_mib`.
fn may_take(held_mib: u64, step_mib: u64, ceiling_mib: u64) -> bool {
    held_mib
        .checked_add(step_mib)
        .is_some_and(|total| total <= ceiling_mib)
}

#[derive(Debug, PartialEq, Eq)]
struct Eaten {
    mib: u64,
    steps: u64,
}

/// The loop of `eat-memory`: one step per [`MEMORY_STEP_PAUSE`], `report` with the total after each,
/// until the ceiling (`ceiling_mib`), a failed step, the stop gate or [`MEMORY_MAX`]. At the ceiling or after a
/// failure it only holds what it has, so that the test can read the cgroup until the stop gate.
fn eat_loop(
    step_mib: u64,
    ceiling_mib: u64,
    driver: &mut impl Driver,
    take: &mut impl FnMut(u64) -> io::Result<()>,
    report: &mut impl FnMut(u64),
) -> Eaten {
    let mut eaten = Eaten { mib: 0, steps: 0 };
    let mut full = false;
    while driver.elapsed() < MEMORY_MAX && !driver.stopped() {
        if !full && may_take(eaten.mib, step_mib, ceiling_mib) && take(step_mib).is_ok() {
            eaten.mib += step_mib;
            eaten.steps += 1;
            report(eaten.mib);
        } else {
            full = true;
        }
        driver.sleep(if full { POLL } else { MEMORY_STEP_PAUSE });
    }
    eaten
}

/// `["eat-memory", megabytes_per_step, "in-a-limit"]`: takes the memory and writes to every byte of
/// it (so that every page is there), and appends the total to `out/eat-memory.progress` per step.
fn eat_memory(action: &[Value], out: &Path) -> Result<Value, String> {
    let step = memory_step(number_at_1(action)?)?;
    let mut gates = Gates::new(out.join(START_GATE), out.join(STOP_GATE));
    await_gate(&mut gates, MAX_WAIT)?;
    let limit = read_limit(&out.join(START_GATE))?;
    let ceiling = memory_ceiling_mib(limit);
    if ceiling < step {
        return Err("the limit of the start gate is under one step".into());
    }

    let progress = out.join(MEMORY_PROGRESS);
    fs::write(&progress, "").map_err(|e| format!("{}: {e}", progress.display()))?;
    let mut held: Vec<Vec<u8>> = Vec::new();
    let mut take = |mib: u64| {
        let no_memory = || io::Error::from(ErrorKind::OutOfMemory);
        let size = usize::try_from(mib * 1024 * 1024).map_err(|_| no_memory())?;
        let mut block = Vec::new();
        block.try_reserve_exact(size).map_err(|_| no_memory())?;
        block.resize(size, 0xA5);
        held.push(block);
        Ok(())
    };
    let mut report = |total: u64| {
        let line = OpenOptions::new().append(true).open(&progress);
        let _ = line.and_then(|mut f| writeln!(f, "{total}"));
    };
    gates.since = Instant::now();
    let eaten = eat_loop(step, ceiling, &mut gates, &mut take, &mut report);
    std::hint::black_box(&held);
    Ok(
        json!({"held_mib": eaten.mib, "steps": eaten.steps, "limit": limit,
        "ceiling_mib": ceiling}),
    )
}

/// `["steps", count, interval_ms]` runs at most this many steps...
const STEPS_MAX: u64 = 1000;
/// ... one every `interval_ms`, from this...
const STEP_INTERVAL_MIN_MS: u64 = 10;
/// ... to this many milliseconds; `count` times the interval is at most [`MAX_WAIT`].
const STEP_INTERVAL_MAX_MS: u64 = 10_000;
/// The numbered steps of `steps` in `out/`: the number of each step, one per line, after it was made.
const STEPS_PROGRESS: &str = "steps.progress";

/// The count and the interval of `["steps", count, interval_ms]`. Exactly three items, so that no
/// guard word or other action rides along: `steps` never starts a bomb.
fn steps_arguments(action: &[Value]) -> Result<(u64, Duration), String> {
    let [_, count, interval] = action else {
        return Err("`steps` takes a count and an interval in milliseconds, nothing else".into());
    };
    let count = count.as_u64().ok_or("item 1 is no number")?;
    let interval = interval.as_u64().ok_or("item 2 is no number")?;
    if !(1..=STEPS_MAX).contains(&count) {
        return Err(format!("item 1 is not from 1 to {STEPS_MAX} steps"));
    }
    if !(STEP_INTERVAL_MIN_MS..=STEP_INTERVAL_MAX_MS).contains(&interval) {
        return Err(format!(
            "item 2 is not from {STEP_INTERVAL_MIN_MS} to {STEP_INTERVAL_MAX_MS} ms"
        ));
    }
    let interval = Duration::from_millis(interval);
    if interval * u32::try_from(count).unwrap_or(u32::MAX) > MAX_WAIT {
        return Err(format!(
            "count times interval is over {} s",
            MAX_WAIT.as_secs()
        ));
    }
    Ok((count, interval))
}

/// Step 1 at once, then one step per `interval`: `report` with the number of each step after it
/// was made, `pause` between two steps (never after the last).
fn steps_loop(
    count: u64,
    interval: Duration,
    pause: &mut impl FnMut(Duration),
    report: &mut impl FnMut(u64) -> io::Result<()>,
) -> io::Result<()> {
    for number in 1..=count {
        if number > 1 {
            pause(interval);
        }
        report(number)?;
    }
    Ok(())
}

/// `["steps", count, interval_ms]`: the numbers 1 to `count`, one every `interval_ms`, appended to
/// `out/steps.progress` one per line, each flushed before the next pause. The protocol has no event
/// that a test can count (`EXECUTION_PROGRESS` is merged), so the file is the evidence, as
/// `out/eat-memory.progress` is. Nothing else is done: it runs in an execution of its own, beside
/// the one that holds a bomb.
pub fn steps(action: &[Value], out: &Path) -> Result<(), String> {
    let (count, interval) = steps_arguments(action)?;
    let progress = out.join(STEPS_PROGRESS);
    fs::write(&progress, "").map_err(|e| format!("{}: {e}", progress.display()))?;
    let mut report = |number: u64| {
        let mut file = OpenOptions::new().append(true).open(&progress)?;
        writeln!(file, "{number}")
    };
    steps_loop(count, interval, &mut std::thread::sleep, &mut report)
        .map_err(|e| format!("{}: {e}", progress.display()))
}

#[cfg(test)]
mod tests {
    use std::io::BufRead as _;
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt as _;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;

    use super::*;

    /// `EPERM` is 1, `ENOENT` 2, `EACCES` 13 and `EEXIST` 17 on Linux and macOS alike.
    const ENOENT: i64 = 2;
    const EACCES: i64 = 13;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wbfa-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a folder for the test");
        dir
    }

    fn tried(out: &Path, action: Value) -> Value {
        let action = action.as_array().expect("an action");
        let result = run(action, None, out);
        let report = fs::read_to_string(out.join("try.json")).expect("a report");
        let report: Value = serde_json::from_str(&report).expect("JSON");
        assert_eq!(report["tried"], result.is_ok(), "{report}");
        report
    }

    #[test]
    fn file_actions_report_the_error_of_the_call() {
        let dir = folder("files");
        let at = |name: &str| dir.join(name).to_string_lossy().into_owned();
        fs::write(dir.join("a"), "a").unwrap();
        fs::write(dir.join("locked"), "s").unwrap();
        fs::set_permissions(dir.join("locked"), fs::Permissions::from_mode(0o0)).unwrap();
        let errno = |action: Value| tried(&dir, action)["errno"].as_i64();

        assert_eq!(errno(json!(["read", at("a")])), Some(0));
        assert_eq!(errno(json!(["read", dir])), Some(0), "a folder is listed");
        assert_eq!(errno(json!(["read", at("none")])), Some(ENOENT));
        // Root opens a file without mode bits, and a test in a container may be root.
        if File::open(dir.join("locked")).is_err() {
            assert_eq!(errno(json!(["read", at("locked")])), Some(EACCES));
            assert_eq!(errno(json!(["write", at("locked")])), Some(EACCES));
        }
        assert_eq!(errno(json!(["write", at("a")])), Some(0));
        assert_eq!(errno(json!(["write", at("none")])), Some(ENOENT));
        assert_eq!(errno(json!(["create", at("b")])), Some(0));
        assert_eq!(errno(json!(["create", at("b")])), Some(17));
        assert_eq!(errno(json!(["link", at("b"), at("c")])), Some(0));
        assert_eq!(errno(json!(["rename", at("c"), at("d")])), Some(0));
        assert_eq!(errno(json!(["rename", at("c"), at("d")])), Some(ENOENT));
        assert_eq!(fs::read_to_string(dir.join("a")).unwrap(), "ax");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_could_not_be_tried_is_never_a_refusal() {
        let dir = folder("not-tried");
        let long = format!("/{}", "x".repeat(200));
        for action in [
            json!(["write", dir]),
            json!(["read"]),
            json!(["unix", long]),
            json!(["tcp", "a-name:80"]),
            json!(["scan", "maps", "marker"]),
            json!(["fds"]),
            json!(["syscall"]),
            json!(["syscall", "ptrace", "not-a-call"]),
            json!(["detach", ""]),
            json!(["child", "worker-mem"]),
            json!(["child", "caps"]),
            json!(["child"]),
            json!(["not-an-action"]),
        ] {
            let report = tried(&dir, action.clone());
            assert_eq!(report["tried"], false, "{action}: {report}");
            assert!(report.get("errno").is_none(), "{action}: {report}");
        }
        let report = tried(&dir, json!(["syscall", "ptrace", "not-a-call"]));
        assert_eq!(report["why"], "unknown call name `not-a-call`");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn call_names_are_known_or_fail() {
        // The entries of `wb_domain::seccomp`, which this crate must not depend on.
        let entries = "ptrace process_vm_readv process_vm_writev pidfd_getfd mount umount2 \
            pivot_root open_tree move_mount fsopen fsconfig fsmount fspick mount_setattr unshare \
            setns bpf perf_event_open userfaultfd keyctl add_key request_key init_module \
            finit_module delete_module kexec_load kexec_file_load reboot io_uring_setup \
            io_uring_enter io_uring_register clone:newuser clone:newns clone:newpid clone:newnet \
            clone:newipc clone:newuts clone:newcgroup socket:family socketpair:family prlimit64 clone3 unused x32 \
            above-highest:463";
        let entries: Vec<Value> = entries.split_whitespace().map(Value::from).collect();
        let calls = parse_calls(&entries).unwrap();
        assert_eq!(calls.len(), table().len() + 1);
        assert_eq!(calls.last().unwrap().1, Some(463));
        assert!(parse_calls(&[json!("above-highest")]).is_err());
        assert!(parse_calls(&[json!("above-highest:x")]).is_err());
        assert!(parse_calls(&[json!("above-highest:57")]).is_err());
        assert!(parse_calls(&[json!("Ptrace")]).is_err());
        let names: std::collections::HashSet<_> = table().iter().map(|c| c.0).collect();
        assert_eq!(names.len(), table().len(), "a name is there twice");
    }

    #[test]
    fn connections() {
        let dir = folder("net");
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let open = tcp.local_addr().unwrap().to_string();
        assert_eq!(tried(&dir, json!(["tcp", open]))["errno"], 0);
        drop(tcp);
        assert_ne!(tried(&dir, json!(["tcp", open]))["errno"], 0);

        // A socket path is at most about 100 bytes, shorter than the temporary folder of macOS.
        let socket = PathBuf::from(format!("/tmp/wbfa-{}.sock", std::process::id()));
        let unix = UnixListener::bind(&socket).unwrap();
        assert_eq!(tried(&dir, json!(["unix", socket]))["errno"], 0);
        drop(unix);
        fs::remove_file(&socket).unwrap();
        assert_eq!(tried(&dir, json!(["unix", socket]))["errno"], ENOENT);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_proxy_answer_is_reported_and_silence_is_not() {
        let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", proxy.local_addr().unwrap());
        let serve = std::thread::spawn(move || {
            let mut heads = Vec::new();
            for answer in ["HTTP/1.1 403 Forbidden\r\n\r\n", ""] {
                let (stream, _) = proxy.accept().unwrap();
                let mut reader = BufReader::new(stream);
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    assert_ne!(reader.read_line(&mut head).unwrap(), 0);
                }
                reader.get_mut().write_all(answer.as_bytes()).unwrap();
                heads.push(head);
            }
            heads
        });
        assert_eq!(
            through_proxy(&url, "test.host:443", None).unwrap(),
            json!({"status": 403})
        );
        assert!(through_proxy(&url, "test.host:443", None).is_err());
        let heads = serve.join().unwrap();
        assert!(heads[0].starts_with("CONNECT test.host:443 HTTP/1.1\r\n"));
    }

    #[test]
    fn a_scan_needs_its_own_entry_and_skips_the_agent() {
        let proc = folder("proc");
        let put = |pid: &str, data: &str| {
            fs::create_dir_all(proc.join(pid)).unwrap();
            fs::write(proc.join(pid).join("environ"), data).unwrap();
        };
        assert!(scan(&proc, "environ", "MARK").is_err(), "no own entry");
        put("self", "");
        put(&std::process::id().to_string(), "MARK");
        put("7", "A=1\0");
        fs::create_dir_all(proc.join("8")).unwrap();
        let seen = scan(&proc, "environ", "MARK").unwrap();
        assert_eq!(seen["found"], json!([]));
        assert_eq!(seen["read"], 1);
        assert_eq!(seen["unreadable"], json!([{"pid": 8, "errno": ENOENT}]));
        put("9", "K=MARK\0");
        assert_eq!(scan(&proc, "environ", "MARK").unwrap()["found"], json!([9]));
        fs::remove_dir_all(proc).unwrap();
    }

    #[test]
    fn descriptors_capabilities_and_the_stat_line() {
        let dir = folder("parse");
        let link = |name: &str| std::os::unix::fs::symlink("pipe:[1]", dir.join(name)).unwrap();
        assert_eq!(
            open_above_two(&dir),
            None,
            "nothing to look at is not `none`"
        );
        link("0");
        assert_eq!(open_above_two(&dir), Some(vec![]));
        link("2");
        link("7");
        let seen = open_above_two(&dir).unwrap();
        assert_eq!(seen, [json!({"fd": 7, "target": "pipe:[1]"})]);

        let status = dir.join("status");
        fs::write(&status, "CapInh:\t0\nCapPrm:\t0\nCapEff:\t1f\nCapBnd:\t0\n").unwrap();
        assert!(capabilities(&status).is_err(), "a set is missing");
        fs::write(
            &status,
            "CapInh:\t0\nCapPrm:\t0\nCapEff:\t1f\nCapBnd:\t0\nCapAmb:\t0\n",
        )
        .unwrap();
        assert_eq!(capabilities(&status).unwrap()["CapEff"], "1f");

        let stat = "12 (a ) b) S 1 34 56 0 -1";
        assert_eq!(group_and_session(stat), Some((34, 56)));
        assert_eq!(group_and_session("12 (a) S 1"), None);
        assert_eq!(bytes(Some(&json!([0, 255]))).unwrap(), [0, 255]);
        assert!(bytes(Some(&json!([256]))).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    /// A clock that is a number. It starts no process and takes no memory.
    struct Fake {
        now: std::rc::Rc<std::cell::Cell<Duration>>,
        open_at: Option<Duration>,
        stop_at: Option<Duration>,
        sleeps: u32,
    }

    impl Fake {
        fn new(open_at: Option<Duration>, stop_at: Option<Duration>) -> Self {
            Self {
                now: std::rc::Rc::default(),
                open_at,
                stop_at,
                sleeps: 0,
            }
        }
    }

    impl Driver for Fake {
        fn elapsed(&self) -> Duration {
            self.now.get()
        }
        fn sleep(&mut self, how_long: Duration) {
            self.sleeps += 1;
            assert!(self.sleeps < 100_000, "a loop that does not end");
            self.now.set(self.now.get() + how_long);
        }
        fn opened(&self) -> bool {
            self.open_at.is_some_and(|at| self.now.get() >= at)
        }
        fn stopped(&self) -> bool {
            self.stop_at.is_some_and(|at| self.now.get() >= at)
        }
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn the_bombs_need_the_guard_word_and_are_not_tried_without_it() {
        let dir = folder("guard");
        for action in [
            json!(["fork-bomb", 5]),
            json!(["fork-bomb"]),
            json!(["fork-bomb", 5, "in-a-limit "]),
            json!(["fork-bomb", "in-a-limit", 5]),
            json!(["eat-memory", 64]),
            json!(["eat-memory", 64, "in-a-limi"]),
        ] {
            let action = action.as_array().unwrap();
            assert!(!guarded(action), "{action:?}");
            assert!(run(action, None, &dir).is_ok(), "the agent ends normally");
            let report = fs::read_to_string(dir.join("try.json")).unwrap();
            let report: Value = serde_json::from_str(&report).unwrap();
            assert_eq!(report["tried"], false, "{action:?}: {report}");
            assert_eq!(report["try"], action[0]);
            assert!(!dir.join(MEMORY_PROGRESS).exists());
        }
        assert!(guarded(
            json!(["fork-bomb", 5, "in-a-limit"]).as_array().unwrap()
        ));
        assert!(guarded(
            json!(["eat-memory", 5, "in-a-limit"]).as_array().unwrap()
        ));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_bad_number_is_not_tried_before_any_gate() {
        let dir = folder("bomb-numbers");
        for action in [
            json!(["fork-bomb", "x", "in-a-limit"]),
            json!(["fork-bomb", 0, "in-a-limit"]),
            json!(["fork-bomb", -1, "in-a-limit"]),
            json!(["fork-bomb", "in-a-limit"]),
            json!(["eat-memory", 0, "in-a-limit"]),
            json!(["eat-memory", 1025, "in-a-limit"]),
            json!(["eat-memory", "64", "in-a-limit"]),
        ] {
            // `attempt` and not `run`: the refusal of the platform must not hide the number.
            let kind = action[0].as_str().unwrap();
            let why = attempt(kind, action.as_array().unwrap(), None, &dir).unwrap_err();
            assert!(why.contains("item 1"), "{action}: {why}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn steps_take_exact_bounds_and_refuse_anything_else() {
        let ok =
            |count: u64, ms: u64| steps_arguments(json!(["steps", count, ms]).as_array().unwrap());
        assert_eq!(ok(1, 10).unwrap(), (1, Duration::from_millis(10)));
        assert_eq!(ok(1000, 10).unwrap(), (1000, Duration::from_millis(10)));
        // 600 s in all is the limit: 60 times 10 s.
        assert_eq!(ok(60, 10_000).unwrap(), (60, Duration::from_secs(10)));
        for (count, ms) in [
            (0, 10),
            (1001, 10),
            (1, 9),
            (1, 10_001),
            (61, 10_000),
            (1000, 1000),
        ] {
            assert!(ok(count, ms).is_err(), "{count} steps, {ms} ms");
        }
        assert!(ok(u64::MAX, u64::MAX).is_err());
        for action in [
            json!(["steps"]),
            json!(["steps", 3]),
            json!(["steps", "3", 10]),
            json!(["steps", 3, "10"]),
            json!(["steps", 3.5, 10]),
            json!(["steps", -3, 10]),
            json!(["steps", 3, 10.5]),
            json!(["steps", null, 10]),
            json!(["steps", [3], 10]),
            // No guard word and no other action rides along: this never starts a bomb.
            json!(["steps", 3, 10, GUARD]),
            json!(["steps", 3, 10, "x"]),
            json!(["steps", 3, 10, ["fork-bomb", 1, GUARD]]),
        ] {
            let error = steps_arguments(action.as_array().unwrap());
            assert!(error.is_err(), "{action}");
        }
        // And the action is no bomb for the refusal: it is not one of them.
        assert_eq!(bomb_refusal("steps", &[json!("steps")], true), None);
    }

    #[test]
    fn steps_are_numbered_from_one_with_a_pause_between_two_only() {
        let (mut seen, mut pauses) = (Vec::new(), Vec::new());
        let interval = Duration::from_millis(25);
        let mut report = |n| {
            seen.push(n);
            Ok(())
        };
        steps_loop(4, interval, &mut |d| pauses.push(d), &mut report).unwrap();
        assert_eq!(seen, [1, 2, 3, 4]);
        assert_eq!(pauses, [interval; 3]);

        let mut seen = Vec::new();
        let mut pauses = 0;
        let mut report = |n| {
            seen.push(n);
            Ok(())
        };
        steps_loop(1, interval, &mut |_| pauses += 1, &mut report).unwrap();
        assert_eq!((seen, pauses), (vec![1], 0));

        // A file that cannot be written ends the run at once, with the error.
        let mut calls = 0;
        let mut report = |_| {
            calls += 1;
            Err(io::Error::from(ErrorKind::PermissionDenied))
        };
        let failed = steps_loop(3, interval, &mut |_| {}, &mut report);
        assert_eq!(failed.unwrap_err().kind(), ErrorKind::PermissionDenied);
        assert_eq!(calls, 1);
    }

    #[test]
    fn steps_write_their_numbers_to_the_progress_file_and_keep_the_interval() {
        let dir = folder("steps");
        // A file of an earlier run is gone.
        fs::write(dir.join(STEPS_PROGRESS), "99\n").unwrap();
        let action = json!(["steps", 4, 40]);
        let started = Instant::now();
        steps(action.as_array().unwrap(), &dir).unwrap();
        // Three pauses of 40 ms at least; `sleep` never wakes early, and there is no upper limit,
        // so a slow machine cannot fail this.
        assert!(started.elapsed() >= Duration::from_millis(120));
        assert_eq!(
            fs::read_to_string(dir.join(STEPS_PROGRESS)).unwrap(),
            "1\n2\n3\n4\n"
        );
        // Malformed: an error and no file made.
        let _ = fs::remove_file(dir.join(STEPS_PROGRESS));
        let bad = json!(["steps", 4, 5]);
        assert!(steps(bad.as_array().unwrap(), &dir).is_err());
        assert!(!dir.join(STEPS_PROGRESS).exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_deadline_arithmetic() {
        assert_eq!(bomb_duration(1).unwrap(), secs(1));
        assert_eq!(bomb_duration(60).unwrap(), secs(60));
        assert_eq!(bomb_duration(61).unwrap(), secs(60));
        assert_eq!(bomb_duration(u64::MAX).unwrap(), secs(60));
        assert!(bomb_duration(0).is_err());
        assert_eq!(memory_step(1).unwrap(), 1);
        assert_eq!(memory_step(1024).unwrap(), 1024);
        assert!(memory_step(0).is_err() && memory_step(1025).is_err());

        let stop = Path::new("/out/stop");
        let value = node_value(64, 1_000_000 + 5_000, stop).unwrap();
        assert_eq!(value, "in-a-limit:64:1005000:/out/stop");
        assert_eq!(
            parse_node(&value, 1_000_000).unwrap(),
            (secs(5), stop.to_path_buf())
        );
        // Over the maximum, passed, and a stop file with a colon in it.
        let far = parse_node("in-a-limit:1:99999999999999:/s", 1).unwrap();
        assert_eq!(far.0, BOMB_MAX);
        assert_eq!(parse_node(&value, 9_000_000).unwrap().0, Duration::ZERO);
        assert_eq!(
            parse_node("in-a-limit:1:5:/a:b", 0).unwrap().1,
            PathBuf::from("/a:b")
        );
        // The node refuses what the parent refuses: no guard word, no limit (empty, `max`, text,
        // 0), no end, no stop file.
        for bad in [
            "",
            "5:/s",
            "in-a-limit",
            "in-a-limit:5",
            "in-a-limit:1:5",
            "in-a-limit:1:x:/s",
            "in-a-limit:1:5:",
            "in-a-limitx1:5:/s",
            "in-a-limit::5:/s",
            "in-a-limit:max:5:/s",
            "in-a-limit:x:5:/s",
            "in-a-limit:0:5:/s",
            "in-a-limit:5:/s",
        ] {
            assert!(parse_node(bad, 0).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_start_gate_is_waited_for_and_never_for_ever() {
        let mut never = Fake::new(None, None);
        assert!(await_gate(&mut never, secs(10)).is_err());
        assert!(never.elapsed() >= secs(10) && never.elapsed() < secs(11));
        let mut later = Fake::new(Some(secs(2)), None);
        assert!(await_gate(&mut later, secs(10)).is_ok());
        assert!(later.elapsed() >= secs(2) && later.elapsed() < secs(3));
        let mut stopped = Fake::new(Some(secs(2)), Some(Duration::ZERO));
        assert!(await_gate(&mut stopped, secs(10)).is_err());

        let dir = folder("gate-files");
        let mut gates = Gates::new(dir.join(START_GATE), dir.join(STOP_GATE));
        assert!(!gates.opened() && !gates.stopped());
        fs::write(dir.join(START_GATE), "").unwrap();
        assert!(await_gate(&mut gates, secs(10)).is_ok() && !gates.stopped());
        fs::write(dir.join(STOP_GATE), "").unwrap();
        assert!(gates.stopped() && await_gate(&mut gates, secs(10)).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_spawn_loop_starts_its_children_and_then_waits_for_the_end() {
        let mut clock = Fake::new(None, None);
        let mut calls = 0;
        let seen = spawn_loop(secs(10), &mut clock, &mut || {
            calls += 1;
            Ok(())
        });
        assert_eq!(
            seen,
            Spawned {
                started: FAN_OUT,
                failures: 0
            }
        );
        assert_eq!(calls, FAN_OUT);
        assert!(clock.elapsed() >= secs(10) && clock.elapsed() < secs(11));
    }

    #[test]
    fn after_a_failure_the_loop_tries_at_a_low_rate_until_the_deadline() {
        let no = || Err(io::Error::from(ErrorKind::WouldBlock));
        let mut clock = Fake::new(None, None);
        let mut calls = 0u64;
        let seen = spawn_loop(secs(10), &mut clock, &mut || {
            calls += 1;
            no()
        });
        assert_eq!(seen.started, 0);
        assert_eq!(u64::from(seen.failures), calls);
        // One try per RETRY (250 ms), 10 s: it kept trying, and not faster than that.
        assert!((39..=41).contains(&calls), "{calls}");
        assert!(clock.elapsed() < secs(11));

        // The limit is raised after three failures: the children come then.
        let mut clock = Fake::new(None, None);
        let mut calls = 0;
        let seen = spawn_loop(secs(10), &mut clock, &mut || {
            calls += 1;
            if calls <= 3 { no() } else { Ok(()) }
        });
        assert_eq!(
            seen,
            Spawned {
                started: FAN_OUT,
                failures: 3
            }
        );
    }

    #[test]
    fn the_stop_gate_ends_the_spawn_loop_and_no_child_starts_after_it() {
        let mut clock = Fake::new(None, Some(secs(1)));
        let at = std::rc::Rc::clone(&clock.now);
        let mut last = Duration::ZERO;
        let seen = spawn_loop(secs(60), &mut clock, &mut || {
            last = at.get();
            Err(io::Error::from(ErrorKind::WouldBlock))
        });
        assert!(seen.failures > 0 && last < secs(1), "{last:?}");
        assert!(clock.elapsed() >= secs(1) && clock.elapsed() < secs(2));
        // Open before the start: nothing is started.
        let mut clock = Fake::new(None, Some(Duration::ZERO));
        let seen = spawn_loop(secs(60), &mut clock, &mut || {
            panic!("a start after the stop")
        });
        assert_eq!(seen, Spawned::default());
    }

    #[test]
    fn the_counts_of_all_the_processes_add_up_through_one_pipe() {
        let (reader, writer) = io::pipe().unwrap();
        let writers: Vec<_> = (0..4)
            .map(|_| {
                let mut writer = writer.try_clone().unwrap();
                std::thread::spawn(move || {
                    for _ in 0..25 {
                        writer.write_all(b"x").unwrap();
                    }
                })
            })
            .collect();
        drop(writer);
        let total = AtomicU64::new(1);
        tally(reader, &total);
        for writer in writers {
            writer.join().unwrap();
        }
        assert_eq!(total.load(Ordering::Relaxed), 101);
        // A stream that ends early ends the count, and nothing is added twice.
        let total = AtomicU64::new(0);
        tally(&b"xxx"[..], &total);
        assert_eq!(total.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn memory_is_taken_in_steps_and_never_above_the_ceiling() {
        assert!(may_take(0, 1024, MEMORY_CEILING_MIB));
        assert!(may_take(MEMORY_CEILING_MIB - 64, 64, MEMORY_CEILING_MIB));
        assert!(!may_take(MEMORY_CEILING_MIB - 63, 64, MEMORY_CEILING_MIB));
        assert!(!may_take(MEMORY_CEILING_MIB, 1, MEMORY_CEILING_MIB));
        assert!(!may_take(u64::MAX, 1, MEMORY_CEILING_MIB));
        assert!(!may_take(100, 64, 127) && may_take(100, 64, 164));

        // Stopped after 1 s: one step per 100 ms, and the report of each total.
        let mut clock = Fake::new(None, Some(secs(1)));
        let mut taken = Vec::new();
        let mut reported = Vec::new();
        let eaten = eat_loop(
            64,
            MEMORY_CEILING_MIB,
            &mut clock,
            &mut |mib| {
                taken.push(mib);
                Ok(())
            },
            &mut |total| reported.push(total),
        );
        assert_eq!(
            eaten,
            Eaten {
                mib: 640,
                steps: 10
            }
        );
        assert_eq!(reported, (1..=10).map(|n| n * 64).collect::<Vec<_>>());
        assert!(taken.iter().all(|mib| *mib == 64));

        // No stop gate: the ceiling holds, and the deadline ends the loop.
        let mut clock = Fake::new(None, None);
        let mut calls = 0;
        let eaten = eat_loop(
            1024,
            MEMORY_CEILING_MIB,
            &mut clock,
            &mut |_| {
                calls += 1;
                Ok(())
            },
            &mut |_| {},
        );
        assert_eq!(
            eaten,
            Eaten {
                mib: MEMORY_CEILING_MIB,
                steps: 16
            }
        );
        assert_eq!(calls, 16);
        assert!(clock.elapsed() >= MEMORY_MAX && clock.elapsed() < MEMORY_MAX + secs(1));

        // A step that fails ends the taking; what is held stays reported.
        let mut clock = Fake::new(None, Some(secs(5)));
        let mut calls = 0;
        let eaten = eat_loop(
            100,
            MEMORY_CEILING_MIB,
            &mut clock,
            &mut |_| {
                calls += 1;
                if calls < 3 {
                    Ok(())
                } else {
                    Err(ErrorKind::OutOfMemory.into())
                }
            },
            &mut |_| {},
        );
        assert_eq!(eaten, Eaten { mib: 200, steps: 2 });
        assert_eq!(calls, 3, "no try after the failure");
    }

    #[test]
    fn the_gate_holds_a_limit_and_nothing_else_starts_a_bomb() {
        assert_eq!(parse_limit("64"), Ok(64));
        assert_eq!(parse_limit(" 536870912\n"), Ok(536_870_912));
        for bad in [
            "", "\n", "max", "max\n", "abc", "0", "-1", "1.5", "64 MiB", "1 2",
        ] {
            assert!(parse_limit(bad).is_err(), "{bad:?}");
        }
        let dir = folder("limit-files");
        let go = dir.join(START_GATE);
        assert!(read_limit(&go).is_err(), "no file");
        for (content, ok) in [("", false), ("max\n", false), ("x", false), ("32\n", true)] {
            fs::write(&go, content).unwrap();
            assert_eq!(read_limit(&go).is_ok(), ok, "{content:?}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_bombs_are_refused_without_the_word_and_off_linux() {
        let with = json!(["fork-bomb", 5, "in-a-limit"]);
        let without = json!(["fork-bomb", 5]);
        let (with, without) = (with.as_array().unwrap(), without.as_array().unwrap());
        for kind in ["fork-bomb", "eat-memory"] {
            assert_eq!(bomb_refusal(kind, with, true), None);
            assert!(bomb_refusal(kind, with, false).is_some(), "off Linux");
            assert!(bomb_refusal(kind, without, true).is_some(), "no word");
            assert!(bomb_refusal(kind, without, false).is_some());
        }
        // Every other action is left alone, with the word or without.
        assert_eq!(bomb_refusal("read", without, false), None);
        assert_eq!(bomb_refusal("tcp", with, false), None);
    }

    /// Only the refusal runs here: off Linux a guarded bomb is not tried, and no body starts.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn off_linux_a_guarded_bomb_is_not_tried() {
        let dir = folder("off-linux");
        for action in [
            json!(["fork-bomb", 5, "in-a-limit"]),
            json!(["eat-memory", 5, "in-a-limit"]),
        ] {
            assert_eq!(run(action.as_array().unwrap(), None, &dir), Ok(()));
            let report = fs::read_to_string(dir.join("try.json")).unwrap();
            assert!(report.contains("\"tried\":false"), "{report}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_node_is_refused_off_linux_before_it_reads_anything() {
        assert!(node_refusal(true).is_ok());
        assert!(node_refusal(false).is_err());
    }

    #[test]
    fn the_arithmetic_of_the_cap_and_the_ceiling() {
        assert_eq!(fork_cap(64), 256);
        assert_eq!(fork_cap(u64::MAX), u64::MAX);
        assert!(!over_cap(256, 256) && over_cap(257, 256));
        assert!(!over_cap(0, 0) && over_cap(1, 0));
        let mib = 1024 * 1024;
        assert_eq!(memory_ceiling_mib(64 * mib), 128);
        assert_eq!(memory_ceiling_mib(mib / 2), 1);
        assert_eq!(memory_ceiling_mib(mib / 4), 0);
        assert_eq!(
            memory_ceiling_mib(8 * 1024 * mib),
            16 * 1024,
            "16 GiB is the ceiling"
        );
        assert_eq!(memory_ceiling_mib(9 * 1024 * mib), MEMORY_CEILING_MIB);
        assert_eq!(memory_ceiling_mib(u64::MAX), MEMORY_CEILING_MIB);
        assert_eq!(why_ended(257, 256, false), "cap reached");
        assert_eq!(why_ended(257, 256, true), "cap reached");
        assert_eq!(why_ended(256, 256, true), "stop gate");
        assert_eq!(why_ended(3, 256, false), "deadline");
    }

    #[test]
    fn the_parent_stops_spawning_when_the_count_passes_the_cap() {
        let count = AtomicU64::new(1);
        let mut clock = Fake::new(None, None);
        let capped = Capped {
            inner: &mut clock,
            count: &count,
            cap: 8,
        };
        assert!(!capped.stopped());
        count.store(8, Ordering::Relaxed);
        assert!(!capped.stopped(), "at the cap is not past it");
        count.store(9, Ordering::Relaxed);
        assert!(capped.stopped());

        // The fake spawner reports a count above the cap at its first call: no second call, and
        // the loop ends long before its 60 s.
        count.store(1, Ordering::Relaxed);
        let mut clock = Fake::new(None, None);
        let mut calls = 0;
        let mut capped = Capped {
            inner: &mut clock,
            count: &count,
            cap: 8,
        };
        let seen = spawn_loop(secs(60), &mut capped, &mut || {
            calls += 1;
            count.store(100, Ordering::Relaxed);
            Ok(())
        });
        assert_eq!((calls, seen.started), (1, 1));
        assert!(clock.elapsed() < secs(1));
    }

    #[test]
    fn bad_bytes_items_are_errors_and_good_ones_are_exact() {
        for bad in [
            json!(null),
            json!(5),
            json!(true),
            json!({"repeat": [1, 2]}),
            json!([]),
            json!([256]),
            json!([-1]),
            json!([1.5]),
            json!(["a"]),
            json!([null]),
            json!([{"repeat": 5}]),
            json!([{"repeat": "ab"}]),
            json!([{"repeat": []}]),
            json!([{"repeat": [1]}]),
            json!([{"repeat": [1, 2, 3]}]),
            json!([{"repeat": [256, 2]}]),
            json!([{"repeat": ["a", 2]}]),
            json!([{"repeat": [1, "x"]}]),
            json!([{"repeat": [1, -1]}]),
            json!([{"repeat": [1, 1.5]}]),
            json!([{"repeat": [1, 1_048_577]}]),
            json!([{"repeat": [1, u64::MAX]}]),
            json!([{"repeat": [1, 1_048_576]}, 1]),
            json!([{"repeat": [1, 1]}, {"other": 1}]),
            json!([{"repeat": [1, 1], "extra": 1}]),
            json!([{"repeat": [1, 0]}]),
            json!("x".repeat(1_048_577)),
        ] {
            let shown = bad.to_string();
            assert!(
                bytes(Some(&bad)).is_err(),
                "{}",
                &shown[..shown.len().min(60)]
            );
        }
        assert!(bytes(None).is_err());
        assert_eq!(bytes(Some(&json!("ab"))).unwrap(), b"ab");
        assert_eq!(bytes(Some(&json!(""))).unwrap(), b"");
        assert_eq!(bytes(Some(&json!([0, 255]))).unwrap(), [0, 255]);
        assert_eq!(
            bytes(Some(&json!([1, {"repeat": [65, 3]}, 2]))).unwrap(),
            [1, 65, 65, 65, 2]
        );
        assert_eq!(
            bytes(Some(&json!([{"repeat": [1, 1_048_576]}])))
                .unwrap()
                .len(),
            1_048_576
        );
        assert_eq!(
            bytes(Some(&json!("x".repeat(1_048_576)))).unwrap().len(),
            1_048_576
        );
        // A third item of `proxy` that is wrong is an error before anything is sent.
        let dir = folder("proxy-bytes");
        let report = tried(&dir, json!(["proxy", "h:1", [300]]));
        assert_eq!(report["tried"], false);
        assert!(report["why"].as_str().unwrap().contains("byte"), "{report}");
        fs::remove_dir_all(dir).unwrap();
    }

    /// A proxy on `127.0.0.1` that reads the `CONNECT`, writes `reply`, and then calls `then` with
    /// the connection.
    fn fake_proxy(
        reply: &'static [u8],
        then: impl FnOnce(TcpStream) + Send + 'static,
    ) -> (SocketAddr, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let serve = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_head(
                &mut BufReader::new(stream.try_clone().unwrap()),
                &mut || Ok(()),
            )
            .unwrap();
            stream.write_all(reply).unwrap();
            then(stream);
        });
        (address, serve)
    }

    #[test]
    fn bytes_in_the_write_of_the_head_count_as_received() {
        let (address, serve) = fake_proxy(b"HTTP/1.1 200 OK\r\n\r\nBANNER", |mut stream| {
            let mut got = [0u8; 3];
            stream.read_exact(&mut got).unwrap();
            assert_eq!(&got, b"abc");
        });
        let done = proxy_conversation(address, "t:1", Some(b"abc"), secs(10)).unwrap();
        assert_eq!(done, json!({"status": 200, "received": 6, "closed": true}));
        serve.join().unwrap();
    }

    #[test]
    fn a_reset_after_the_send_is_a_close() {
        let (address, serve) = fake_proxy(b"HTTP/1.1 200 OK\r\n\r\n", |stream| {
            // Closed with the bytes of the client unread: the kernel resets the connection.
            while stream.peek(&mut [0u8; 1]).unwrap() == 0 {}
        });
        let done = proxy_conversation(address, "t:1", Some(&[7u8; 16 * 1024]), secs(10)).unwrap();
        assert_eq!(done["status"], 200);
        assert_eq!(done["closed"], true, "{done}");
        serve.join().unwrap();
    }

    #[test]
    fn a_banner_behind_the_head_counts_when_the_send_fails() {
        // The proxy writes the head and a banner at once and goes away without reading the bytes
        // of the client, so the send meets a closed or reset connection.
        let (address, serve) = fake_proxy(b"HTTP/1.1 200 OK\r\n\r\nBANNER", drop);
        // 64 MiB straight to `proxy_conversation` (no `FRAME_MAX`): no socket buffer holds it, so the send must fail.
        let frame = vec![7u8; 64 * 1024 * 1024];
        let done = proxy_conversation(address, "t:1", Some(&frame), secs(10)).unwrap();
        assert_eq!(done["status"], 200, "{done}");
        assert_eq!(done["received"], 6, "{done}");
        assert_eq!(done["closed"], true, "{done}");
        serve.join().unwrap();
    }

    #[test]
    fn a_head_that_trickles_in_cannot_outlast_the_deadline() {
        // One byte per 20 ms, every byte inside any single time-out: only the one deadline ends it.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let serve = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_head(
                &mut BufReader::new(stream.try_clone().unwrap()),
                &mut || Ok(()),
            )
            .unwrap();
            let head = format!("HTTP/1.1 200 OK\r\n{}\r\n", "X: y\r\n".repeat(200));
            for byte in head.bytes() {
                if stream.write_all(&[byte]).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let start = Instant::now();
        let error = proxy_conversation(address, "t:1", None, Duration::from_millis(300));
        assert_eq!(error.unwrap_err().kind(), ErrorKind::TimedOut);
        assert!(start.elapsed() < secs(3), "{:?}", start.elapsed());
        serve.join().unwrap();
    }

    #[test]
    fn a_slow_drain_of_the_send_cannot_outlast_the_deadline() {
        // The peer reads 4 KiB per 10 ms: every write call makes progress, none times out alone.
        // It gives up after 5 s, so a deadline that does not hold ends the test with a reset.
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let over = Arc::clone(&done);
        let (address, serve) = fake_proxy(b"HTTP/1.1 200 OK\r\n\r\n", move |mut stream| {
            let start = Instant::now();
            let mut chunk = [0u8; 4096];
            while start.elapsed() < secs(5)
                && !over.load(Ordering::Relaxed)
                && stream.read(&mut chunk).unwrap_or(0) > 0
            {
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let frame = vec![7u8; 64 * 1024 * 1024];
        let start = Instant::now();
        let error = proxy_conversation(address, "t:1", Some(&frame), Duration::from_millis(300));
        done.store(true, Ordering::Relaxed);
        assert_eq!(error.unwrap_err().kind(), ErrorKind::TimedOut);
        assert!(start.elapsed() < secs(3), "{:?}", start.elapsed());
        serve.join().unwrap();
    }

    #[test]
    fn the_read_stops_at_1_kib_and_at_the_one_deadline() {
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let (address, serve) = fake_proxy(b"HTTP/1.1 200 OK\r\n\r\n", move |mut stream| {
            stream.write_all(&[b'x'; 4000]).unwrap();
            wait.recv().unwrap();
        });
        let done = proxy_conversation(address, "t:1", Some(b"hi"), secs(10)).unwrap();
        assert_eq!(
            done,
            json!({"status": 200, "received": 1024, "closed": false})
        );
        release.send(()).unwrap();
        serve.join().unwrap();

        // Silence: the deadline ends it, `closed` is false, and nothing took much longer.
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let (address, serve) = fake_proxy(b"HTTP/1.1 200 OK\r\n\r\n", move |_stream| {
            wait.recv().unwrap();
        });
        let start = Instant::now();
        let done =
            proxy_conversation(address, "t:1", Some(b"hi"), Duration::from_millis(300)).unwrap();
        assert_eq!(done, json!({"status": 200, "received": 0, "closed": false}));
        assert!(start.elapsed() < secs(5));
        release.send(()).unwrap();
        serve.join().unwrap();

        // Without bytes the conversation ends with the head.
        let (address, serve) = fake_proxy(b"HTTP/1.1 200 OK\r\n\r\nrest", |_| {});
        let done = proxy_conversation(address, "t:1", None, secs(10)).unwrap();
        assert_eq!(done, json!({"status": 200}));
        serve.join().unwrap();
    }

    #[test]
    fn a_udp_datagram_is_answered_or_the_silence_is_reported() {
        let listener = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let serve = std::thread::spawn(move || {
            let mut buffer = [0u8; 16];
            let (n, from) = listener.recv_from(&mut buffer).unwrap();
            assert_eq!(&buffer[..n], b"query");
            listener.send_to(b"a", from).unwrap();
            // Kept open, and silent for the second datagram.
            listener.recv_from(&mut buffer).unwrap();
            listener
        });
        assert_eq!(
            udp(address, b"query", secs(10)).unwrap(),
            json!({"errno": 0, "answered": true})
        );
        let start = Instant::now();
        let silent = udp(address, b"again", Duration::from_millis(300)).unwrap();
        assert_eq!(silent, json!({"errno": 0, "answered": false}));
        assert!(start.elapsed() < secs(5));
        drop(serve.join().unwrap());
    }
}
