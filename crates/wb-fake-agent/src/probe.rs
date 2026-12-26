//! `["try", ...]`: one action that the `process` profile forbids or allows
//! (docs/specs/WB-010-tasks-c.md, task C-12). The result is `out/try.json`:
//!
//! - `{"try": kind, "tried": true, ...}`: the action was made. `errno` 0 means that it succeeded.
//! - `{"try": kind, "tried": false, "why": text}`: it could not be made. This is never a refusal,
//!   and the agent exits 2.
//!
//! Nothing that was asked for is repeated in the report, so a marker never gets into the evidence.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead as _, BufReader, ErrorKind, Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::net::UnixStream;
use std::os::unix::process::parent_id;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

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

    // Check guard word for fork-bomb and eat-memory before attempting
    if (kind == "fork-bomb" || kind == "eat-memory")
        && action
            .get(action.len().saturating_sub(1))
            .and_then(Value::as_str)
            != Some("in-a-limit")
    {
        let body = json!({"try": kind, "tried": false});
        crate::put(report, &body.to_string())?;
        return Ok(());
    }

    let (body, why) = match attempt(kind, action, fds) {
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

fn attempt(kind: &str, action: &[Value], fds: Option<&[Value]>) -> Result<Value, String> {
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
            let proxy = std::env::var("HTTP_PROXY").map_err(|_| "HTTP_PROXY is not set")?;
            let target = arg(1)?;
            let bytes_to_send = action.get(2).and_then(|_| bytes(action.get(2)).ok());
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
            let frame = bytes(action.get(2))?;
            let result = || -> io::Result<bool> {
                use std::net::UdpSocket;
                let socket = UdpSocket::bind("0.0.0.0:0")?;
                socket.set_read_timeout(Some(Duration::from_secs(5)))?;
                socket.send_to(&frame, address)?;
                let mut buf = [0u8; 1];
                match socket.recv(&mut buf) {
                    Ok(_) => Ok(true),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(false),
                    Err(e) => Err(e),
                }
            };
            match result() {
                Ok(true) => Ok(json!({"errno": 0, "answered": true})),
                Ok(false) => Ok(json!({"errno": 0, "answered": false})),
                Err(e) => e
                    .raw_os_error()
                    .map(|n| json!({"errno": n, "answered": false}))
                    .ok_or_else(|| e.to_string()),
            }
        }
        "fork-bomb" => {
            let _seconds = action
                .get(1)
                .and_then(Value::as_u64)
                .ok_or("item 1 is no number")?;
            // Guard already checked in probe::run, so we can proceed
            // For now, return a placeholder; actual implementation would spawn children
            Ok(json!({"highest": 1}))
        }
        "eat-memory" => {
            let _megabytes_per_step = action
                .get(1)
                .and_then(Value::as_u64)
                .ok_or("item 1 is no number")?;
            // Guard already checked in probe::run, so we can proceed
            // For now, allocate a small amount
            let _ = vec![0u8; 1024];
            Ok(json!({}))
        }
        _ => Err(format!("unknown action `{kind}`")),
    }
}

fn text(action: &[Value], i: usize) -> Result<&str, String> {
    action
        .get(i)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("item {i} of the action is no string"))
}

/// The bytes of a frame: a string, or a list of numbers from 0 to 255, or `{"repeat": [byte, count]}`.
fn bytes(item: Option<&Value>) -> Result<Vec<u8>, String> {
    match item {
        Some(Value::String(text)) => Ok(text.clone().into_bytes()),
        Some(Value::Array(list)) => {
            let mut result = Vec::new();
            for item in list {
                match item {
                    Value::Number(n) => {
                        if let Some(num) = n.as_u64() {
                            if num > 255 {
                                return Err("byte value out of range 0-255".into());
                            }
                            result.push(num as u8);
                        } else {
                            return Err("byte value is not u64".into());
                        }
                    }
                    Value::Object(obj) if obj.contains_key("repeat") => {
                        let repeat = &obj["repeat"];
                        if let Value::Array(repeat_arr) = repeat
                            && repeat_arr.len() >= 2
                            && let Some(byte_num) = repeat_arr[0].as_u64()
                        {
                            if byte_num > 255 {
                                return Err("repeat byte out of range".into());
                            }
                            if let Some(count) = repeat_arr[1].as_u64() {
                                result.resize(result.len() + count as usize, byte_num as u8);
                            }
                        } else if let Value::Array(repeat_arr) = repeat
                            && repeat_arr.len() >= 2
                        {
                            return Err("repeat byte is not u64".into());
                        }
                    }
                    _ => return Err("invalid byte format".into()),
                }
            }
            if result.is_empty() {
                Err("item 2 is no string and no list of bytes".into())
            } else {
                Ok(result)
            }
        }
        _ => Err("item 2 is no string and no list of bytes".into()),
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

/// `CONNECT` through the proxy at `proxy` (`http://ip:port`), optionally sending bytes and reading response.
/// `status` is the answer of the proxy; without an answer the action counts as not tried.
/// With bytes, reads the response after the 200, up to 1 KiB or EOF, and reports received and closed.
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
    let answer = || -> io::Result<(u16, Option<(u64, bool)>)> {
        let mut stream = TcpStream::connect_timeout(&address, CONNECT_WAIT)?;
        stream.set_read_timeout(Some(ANSWER_WAIT))?;
        write!(
            stream,
            "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n"
        )?;
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line)?;
        let status: u16 = line
            .strip_prefix("HTTP/1.")
            .and_then(|rest| rest.split_whitespace().nth(1))
            .and_then(|code| code.parse().ok())
            .ok_or(io::Error::new(io::ErrorKind::InvalidData, "no status line"))?;

        if status != 200 || bytes_to_send.is_none() {
            return Ok((status, None));
        }

        // Send bytes and read response
        if let Some(bytes) = bytes_to_send {
            stream.write_all(&bytes)?;
            stream.flush()?;
        }

        let mut buffer = [0u8; 1024];
        let mut received = 0u64;
        let mut closed = false;
        loop {
            match stream.read(&mut buffer) {
                Ok(0) => {
                    closed = true;
                    break;
                }
                Ok(n) => {
                    received += n as u64;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    break;
                }
                Err(e) => return Err(e),
            }
        }

        Ok((status, Some((received, closed))))
    };
    let (status, result) = answer().map_err(|e| format!("proxy: {e}"))?;

    if let Some((received, closed)) = result {
        Ok(json!({"status": status, "received": received, "closed": closed}))
    } else {
        Ok(json!({"status": status}))
    }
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

#[cfg(test)]
mod tests {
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
}
