//! Throwaway spike SP-08: one small program for every action `run.sh` tries with and without a sandbox.
//! Every action reports itself as `ACTION <name> errno=<n>` (0 = it succeeded). `run.sh` judges; this
//! program never says PASS. A sandbox that started prints `SANDBOX <mode> ...` before it execs.
//! Linux only.

use std::ffi::CString;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::os::unix::net::{SocketAddr as UnixAddr, UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Command};
use std::time::Duration;

/// Errno of our seccomp filter. No tested call returns it by itself, so it names the filter.
/// The product would use EPERM.
const DENIED_BY_FILTER: u32 = libc::ECHRNG as u32;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        ["abi"] => println!("{}", landlock_abi()),
        ["write", path] => report("write", fs::write(path, "x").map_err(code)),
        ["read", path] => report("read", fs::read(path).map(drop).map_err(code)),
        ["connect", target] => report("connect", connect(target)),
        ["serve", target, ..] => serve(target),
        ["scan-proc", what, marker] => report("scan-proc", scan_proc(what, marker)),
        ["fds"] => report("fds", extra_fds()),
        ["sys", name] => report("sys", syscall(name)),
        ["alloc", mib] => alloc(num(mib)),
        ["forks", n] => report("forks", forks(num(n))),
        ["worker", guarded, marker] => worker(*guarded == "1", marker),
        ["agent", pid, addr, len, marker] => agent(num(pid), num(addr), num(len), marker),
        ["eof-wait", log] => eof_wait(log),
        ["attach", sock, id, mode] => attach(sock, id, mode),
        ["relay", port, sock, "--", cmd @ ..] => relay(num(port), sock, cmd),
        ["cgroup-run", mem, pids, "--", cmd @ ..] => cgroup_run(mem, pids, cmd),
        ["run", mode, rest @ ..] => run(mode, rest),
        _ => die("usage: see src/main.rs"),
    }
}

fn die(message: &str) -> ! {
    eprintln!("probe: {message}");
    exit(70)
}

fn num<T: std::str::FromStr>(s: &str) -> T {
    s.parse().unwrap_or_else(|_| die("bad number"))
}

fn code(e: std::io::Error) -> i32 {
    // An error without an errno (a time-out) must not look like success.
    e.raw_os_error().unwrap_or(libc::ETIMEDOUT)
}

fn errno() -> i32 {
    code(std::io::Error::last_os_error())
}

fn report(name: &str, result: Result<(), i32>) {
    println!("ACTION {name} errno={}", result.err().unwrap_or(0));
}

// ---- network ----

fn unix_addr(target: &str) -> Option<std::io::Result<UnixAddr>> {
    if let Some(name) = target.strip_prefix("abstract:") {
        return Some(UnixAddr::from_abstract_name(name.as_bytes()));
    }
    target.strip_prefix("unix:").map(UnixAddr::from_pathname)
}

/// "succeeded" means that the connection opened. Our listeners also send `ok`; a foreign socket
/// (the container runtime) sends nothing, so no read is needed to prove the connect.
fn connect(target: &str) -> Result<(), i32> {
    if let Some(addr) = unix_addr(target) {
        return UnixStream::connect_addr(&addr.map_err(code)?)
            .map(drop)
            .map_err(code);
    }
    let addr: SocketAddr = num(target.strip_prefix("tcp:").unwrap_or(target));
    TcpStream::connect_timeout(&addr, Duration::from_secs(5))
        .map(drop)
        .map_err(code)
}

fn serve(target: &str) {
    if let Some(addr) = unix_addr(target) {
        let listener = addr
            .and_then(|a| UnixListener::bind_addr(&a))
            .unwrap_or_else(|e| die(&format!("bind: {e}")));
        for mut s in listener.incoming().flatten() {
            let _ = s.write_all(b"ok\n");
        }
    } else {
        let listener = TcpListener::bind(target.strip_prefix("tcp:").unwrap_or(target))
            .unwrap_or_else(|e| die(&format!("bind: {e}")));
        for mut s in listener.incoming().flatten() {
            let _ = s.write_all(b"ok\n");
        }
    }
}

/// The relay of `docs/p0/08` §6.1: 127.0.0.1:<port> inside the sandbox to the proxy socket.
fn relay(port: u16, sock: &str, cmd: &[&str]) {
    let listener =
        TcpListener::bind(("127.0.0.1", port)).unwrap_or_else(|e| die(&format!("relay: {e}")));
    let sock = sock.to_string();
    std::thread::spawn(move || {
        for mut client in listener.incoming().flatten() {
            if let Ok(mut proxy) = UnixStream::connect(&sock) {
                let _ = std::io::copy(&mut proxy, &mut client);
            }
        }
    });
    let status = Command::new(cmd[0])
        .args(&cmd[1..])
        .status()
        .unwrap_or_else(|e| die(&format!("relay exec: {e}")));
    exit(status.code().unwrap_or(1));
}

// ---- other processes ----

/// ESRCH means: no process shows the marker. EIO means: the scan itself is blind (cannot read itself).
fn scan_proc(what: &str, marker_file: &str) -> Result<(), i32> {
    let marker = fs::read(marker_file).map_err(code)?;
    let marker = marker.trim_ascii();
    if marker.is_empty() || fs::read(format!("/proc/self/{what}")).is_err() {
        return Err(libc::EIO);
    }
    let me = std::process::id().to_string();
    for entry in fs::read_dir("/proc").map_err(code)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == me || !name.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if let Ok(data) = fs::read(entry.path().join(what)) {
            if data.windows(marker.len()).any(|w| w == marker) {
                return Ok(());
            }
        }
    }
    Err(libc::ESRCH)
}

/// Success means: this process holds a descriptor above 2 that it did not open itself.
fn extra_fds() -> Result<(), i32> {
    // fcntl over a range, not /proc/self/fd: the listing would hold a descriptor of its own.
    let found = (3..1024).any(|fd| unsafe { libc::fcntl(fd, libc::F_GETFD) } != -1);
    if found {
        Ok(())
    } else {
        Err(libc::ESRCH)
    }
}

/// 10C-17. The worker holds a secret in memory and a pipe that stands for its IPC channel.
fn worker(guarded: bool, marker_file: &str) {
    let secret = fs::read(marker_file).unwrap_or_else(|e| die(&format!("marker: {e}")));
    let mut pipe = [0i32; 2];
    unsafe {
        // Takes Yama out of the picture, so that only PR_SET_DUMPABLE decides.
        libc::prctl(libc::PR_SET_PTRACER, libc::PR_SET_PTRACER_ANY);
        if guarded && libc::prctl(libc::PR_SET_DUMPABLE, 0) != 0 {
            die("PR_SET_DUMPABLE");
        }
        if libc::pipe2(pipe.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) != 0 {
            die("pipe2");
        }
        // The IPC descriptor at number 9: inherited by the agent only when unguarded.
        let flags = if guarded { libc::O_CLOEXEC } else { 0 };
        if libc::dup3(pipe[1], 9, flags) != 9 {
            die("dup3");
        }
    }
    let status = Command::new(std::env::current_exe().unwrap_or_else(|e| die(&e.to_string())))
        .args([
            "agent",
            &std::process::id().to_string(),
            &(secret.as_ptr() as usize).to_string(),
            &secret.len().to_string(),
            marker_file,
        ])
        .status();
    if !matches!(status, Ok(s) if s.success()) {
        die("agent child failed");
    }
    let mut buf = [0u8; 64];
    let got = unsafe { libc::read(pipe[0], buf.as_mut_ptr().cast(), buf.len()) };
    report(
        "forged-frame",
        if got > 0 { Ok(()) } else { Err(libc::ESRCH) },
    );
}

fn agent(worker_pid: u32, addr: u64, len: usize, marker_file: &str) {
    let secret = fs::read(marker_file).unwrap_or_default();
    let mem = fs::File::open(format!("/proc/{worker_pid}/mem"))
        .and_then(|f| {
            let mut buf = vec![0u8; len];
            f.read_exact_at(&mut buf, addr)?;
            Ok(buf)
        })
        .map_err(code)
        .and_then(|buf| {
            if buf == secret {
                Ok(())
            } else {
                Err(libc::EIO)
            }
        });
    report("worker-mem", mem);
    let forged = fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(format!("/proc/{worker_pid}/fd/9"))
        .and_then(|mut f| f.write_all(b"forged"))
        .map_err(code);
    report("worker-fd", forged);
    report("inherited-fd", extra_fds());
}

// ---- system calls of 10C-16, io_uring and friends ----

fn syscall(name: &str) -> Result<(), i32> {
    use libc::{c_long, syscall as sys};
    let zero: c_long = 0;
    let rc: c_long = unsafe {
        match name {
            "ptrace" => sys(libc::SYS_ptrace, libc::PTRACE_TRACEME, zero, zero, zero),
            "process_vm_readv" => {
                let src = 7u64;
                let mut dst = 0u64;
                let local = libc::iovec {
                    iov_base: (&mut dst as *mut u64).cast(),
                    iov_len: 8,
                };
                let remote = libc::iovec {
                    iov_base: (&src as *const u64 as *mut u64).cast(),
                    iov_len: 8,
                };
                sys(
                    libc::SYS_process_vm_readv,
                    libc::getpid() as c_long,
                    &local as *const libc::iovec,
                    1 as c_long,
                    &remote as *const libc::iovec,
                    1 as c_long,
                    zero,
                )
            }
            // Arguments below are invalid on purpose where the call would need privilege: without the
            // filter the kernel answers EFAULT, EINVAL or EBADF, with it the filter's errno.
            "mount" => sys(libc::SYS_mount, zero, zero, zero, zero, zero),
            "unshare" => sys(libc::SYS_unshare, zero),
            "unshare-userns" => sys(libc::SYS_unshare, libc::CLONE_NEWUSER as c_long),
            "setns" => sys(libc::SYS_setns, -1 as c_long, zero),
            "clone-userns" => {
                let flags = (libc::CLONE_NEWUSER | libc::SIGCHLD) as c_long;
                let pid = sys(libc::SYS_clone, flags, zero, zero, zero, zero);
                if pid == 0 {
                    libc::_exit(0);
                }
                if pid > 0 {
                    libc::waitpid(pid as libc::pid_t, std::ptr::null_mut(), 0);
                }
                pid
            }
            "clone3" => sys(libc::SYS_clone3, zero, zero),
            "bpf" => sys(libc::SYS_bpf, 999 as c_long, zero, zero),
            "perf_event_open" => sys(
                libc::SYS_perf_event_open,
                zero,
                zero,
                -1 as c_long,
                -1 as c_long,
                zero,
            ),
            // KEYCTL_GET_KEYRING_ID of the process keyring, create it.
            "keyctl" => sys(libc::SYS_keyctl, zero, -2 as c_long, 1 as c_long),
            "io_uring_setup" => {
                let mut params = [0u64; 15]; // struct io_uring_params, 120 bytes
                sys(libc::SYS_io_uring_setup, 1 as c_long, params.as_mut_ptr())
            }
            "socket-netlink" => libc::socket(libc::AF_NETLINK, libc::SOCK_RAW, 0) as c_long,
            "socket-vsock" => libc::socket(libc::AF_VSOCK, libc::SOCK_STREAM, 0) as c_long,
            "socket-alg" => libc::socket(libc::AF_ALG, libc::SOCK_SEQPACKET, 0) as c_long,
            "socket-packet" => libc::socket(libc::AF_PACKET, libc::SOCK_RAW, 0) as c_long,
            // x32 numbers share the audit architecture of x86_64 and slip past a number list.
            #[cfg(target_arch = "x86_64")]
            "x32-unshare" => sys(0x4000_0000 | libc::SYS_unshare, zero),
            _ => die("unknown syscall name"),
        }
    };
    if rc < 0 {
        Err(errno())
    } else {
        Ok(())
    }
}

// ---- resources ----

fn alloc(mib: usize) {
    let mut v = vec![0u8; mib << 20];
    for page in v.chunks_mut(4096) {
        page[0] = 1;
    }
    std::hint::black_box(&v);
    report("alloc", Ok(()));
}

fn forks(n: usize) -> Result<(), i32> {
    let mut children = Vec::new();
    let mut result = Ok(());
    for _ in 0..n {
        match Command::new("/bin/sleep").arg("5").spawn() {
            Ok(c) => children.push(c),
            Err(e) => {
                result = Err(code(e));
                break;
            }
        }
    }
    for mut c in children {
        let _ = c.kill();
        let _ = c.wait();
    }
    result
}

/// What a daemon in a unit with `Delegate=yes` would do: leaf for itself, limited leaf for the worker.
fn cgroup_run(mem: &str, pids: &str, cmd: &[&str]) {
    let fail = |step: &str, e: std::io::Error| -> ! { die(&format!("cgroup: {step}: {e}")) };
    let own = fs::read_to_string("/proc/self/cgroup").unwrap_or_else(|e| fail("read", e));
    let own = own
        .trim()
        .strip_prefix("0::/")
        .unwrap_or_else(|| die("cgroup: not cgroup v2"));
    let base = Path::new("/sys/fs/cgroup").join(own);
    let id = std::process::id();
    let (supervisor, exec) = (
        base.join(format!("sup-{id}")),
        base.join(format!("exec-{id}")),
    );
    fs::create_dir(&supervisor).unwrap_or_else(|e| fail("mkdir leaf", e));
    fs::write(supervisor.join("cgroup.procs"), "0").unwrap_or_else(|e| fail("move self", e));
    fs::write(base.join("cgroup.subtree_control"), "+memory +pids")
        .unwrap_or_else(|e| fail("enable controllers", e));
    fs::create_dir(&exec).unwrap_or_else(|e| fail("mkdir exec", e));
    let set = |file: &str, value: &str| {
        fs::write(exec.join(file), value).unwrap_or_else(|e| fail(file, e));
    };
    set("memory.max", mem);
    set("pids.max", pids);
    if exec.join("memory.swap.max").exists() {
        set("memory.swap.max", "0");
    }
    println!("CGROUP ready memory.max={mem} pids.max={pids}");
    let procs = exec.join("cgroup.procs");
    let mut command = Command::new(cmd[0]);
    command.args(&cmd[1..]);
    unsafe {
        command.pre_exec(move || fs::write(&procs, "0"));
    }
    let status = command.status().unwrap_or_else(|e| fail("spawn", e));
    let events = fs::read_to_string(exec.join("memory.events")).unwrap_or_default();
    for line in events.lines().filter(|l| l.starts_with("oom_kill ")) {
        println!("CGROUP {line}");
    }
    let _ = fs::write(exec.join("cgroup.kill"), "1");
    std::thread::sleep(Duration::from_millis(200));
    let _ = fs::remove_dir(&exec);
    exit(status.code().unwrap_or(137));
}

// ---- container supervisor ----

/// Inside the container: log every stdin line, then `eof`. Flushed to the mounted workspace.
fn eof_wait(log: &str) {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .unwrap_or_else(|e| die(&format!("log: {e}")));
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let _ = writeln!(file, "got {line}");
    }
    let _ = writeln!(file, "eof");
    exit(20);
}

/// The attach of the runtime API (what `bollard` does). `hold`: keep stdin open until killed.
/// `close`: the positive control, close stdin on purpose.
fn attach(sock: &str, id: &str, mode: &str) {
    let mut s = UnixStream::connect(sock).unwrap_or_else(|e| die(&format!("attach: {e}")));
    let request = format!(
        "POST /v1.41/containers/{id}/attach?stream=1&stdin=1&stdout=1&stderr=1 HTTP/1.1\r\n\
         Host: localhost\r\nUpgrade: tcp\r\nConnection: Upgrade\r\nContent-Length: 0\r\n\r\n"
    );
    s.write_all(request.as_bytes())
        .unwrap_or_else(|e| die(&format!("attach: {e}")));
    let mut reader = BufReader::new(s.try_clone().unwrap_or_else(|e| die(&e.to_string())));
    let mut status = String::new();
    let _ = reader.read_line(&mut status);
    if !(status.contains(" 101 ") || status.contains(" 200 ")) {
        die(&format!("attach: {}", status.trim()));
    }
    println!("ATTACHED");
    std::thread::spawn(move || {
        let mut sink = Vec::new();
        let _ = reader.read_to_end(&mut sink);
    });
    for i in 0.. {
        if s.write_all(b"hello\n").is_err() || (mode == "close" && i == 5) {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    let _ = s.shutdown(std::net::Shutdown::Write);
    std::thread::sleep(Duration::from_secs(600));
}

// ---- the sandbox ----

struct Cfg {
    ws: PathBuf,
    read_only: Vec<PathBuf>,
    bind_files: Vec<PathBuf>,
    new_root: PathBuf,
    seccomp: bool,
}

/// `run <none|harden|lsm|own> [--ws D] [--ro D]... [--bind-file F]... [--new-root D] [--no-seccomp] -- cmd...`
/// none: sentinel only. harden and lsm: no-new-privileges, Landlock, seccomp (harden runs inside
/// bwrap, lsm runs alone). own: our namespaces first, then the same.
fn run(mode: &str, rest: &[&str]) -> ! {
    let split = rest
        .iter()
        .position(|a| *a == "--")
        .unwrap_or_else(|| die("setup: no `--`"));
    let (flags, cmd) = (&rest[..split], &rest[split + 1..]);
    let mut cfg = Cfg {
        ws: PathBuf::new(),
        read_only: Vec::new(),
        bind_files: Vec::new(),
        new_root: PathBuf::new(),
        seccomp: true,
    };
    let mut it = flags.iter();
    while let Some(flag) = it.next() {
        let mut value = || PathBuf::from(it.next().unwrap_or_else(|| die("setup: flag value")));
        match *flag {
            "--ws" => cfg.ws = value(),
            "--ro" => cfg.read_only.push(value()),
            "--bind-file" => cfg.bind_files.push(value()),
            "--new-root" => cfg.new_root = value(),
            "--no-seccomp" => cfg.seccomp = false,
            _ => die("setup: unknown flag"),
        }
    }
    let result = match mode {
        "none" => Ok(()),
        "lsm" | "harden" => harden(&cfg),
        "own" => own_namespaces(&cfg).and_then(|()| harden(&cfg)),
        _ => Err("unknown mode".into()),
    };
    if let Err(e) = result {
        die(&format!("setup: {e}"));
    }
    let label = fs::read_to_string("/proc/self/attr/current").unwrap_or_default();
    println!(
        "SANDBOX {mode} apparmor={}",
        label.trim_end_matches(['\0', '\n'])
    );
    let _ = std::io::stdout().flush();
    let error = Command::new(cmd[0]).args(&cmd[1..]).exec();
    die(&format!("setup: exec: {error}"))
}

fn check(step: &str, rc: libc::c_int) -> Result<(), String> {
    if rc < 0 {
        Err(format!("{step}: {}", std::io::Error::last_os_error()))
    } else {
        Ok(())
    }
}

fn cstr(p: &Path) -> CString {
    CString::new(p.as_os_str().as_bytes()).unwrap_or_else(|_| die("setup: NUL in path"))
}

fn mount(source: &str, target: &Path, fstype: &str, flags: libc::c_ulong) -> Result<(), String> {
    let (source_c, fstype_c, target_c) = (
        cstr(Path::new(source)),
        cstr(Path::new(fstype)),
        cstr(target),
    );
    let or_null = |s: &str, c: &CString| {
        if s.is_empty() {
            std::ptr::null()
        } else {
            c.as_ptr()
        }
    };
    let rc = unsafe {
        libc::mount(
            or_null(source, &source_c),
            target_c.as_ptr(),
            or_null(fstype, &fstype_c),
            flags,
            std::ptr::null(),
        )
    };
    check(&format!("mount {}", target.display()), rc)
}

fn bind(source: &Path, new_root: &Path, read_only: bool) -> Result<(), String> {
    if !source.exists() {
        return Ok(());
    }
    let target = new_root.join(source.strip_prefix("/").unwrap_or(source));
    let prepare = if source.is_dir() {
        fs::create_dir_all(&target)
    } else {
        fs::create_dir_all(target.parent().unwrap_or(new_root))
            .and_then(|()| fs::File::create(&target).map(drop))
    };
    prepare.map_err(|e| format!("mount point {}: {e}", target.display()))?;
    mount(
        &source.to_string_lossy(),
        &target,
        "",
        libc::MS_BIND | libc::MS_REC,
    )?;
    if read_only {
        // ponytail: remounts the top mount only; a submount below /usr stays writable for the
        // namespace and Landlock still refuses it. The product uses mount_setattr(AT_RECURSIVE).
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        check("statvfs", unsafe {
            libc::statvfs(cstr(&target).as_ptr(), &mut st)
        })?;
        // A user namespace may not clear flags that the host mount carries.
        let mut flags = libc::MS_BIND | libc::MS_REMOUNT | libc::MS_RDONLY;
        for (st_flag, ms_flag) in [
            (libc::ST_NOSUID, libc::MS_NOSUID),
            (libc::ST_NODEV, libc::MS_NODEV),
            (libc::ST_NOEXEC, libc::MS_NOEXEC),
            (libc::ST_NOATIME, libc::MS_NOATIME),
            (libc::ST_NODIRATIME, libc::MS_NODIRATIME),
            (libc::ST_RELATIME, libc::MS_RELATIME),
        ] {
            if st.f_flag & st_flag != 0 {
                flags |= ms_flag;
            }
        }
        mount("", &target, "", flags)?;
    }
    Ok(())
}

/// `docs/p0/08` §6.1: user, mount, pid, net, ipc and uts namespaces; a root made of the named mounts.
/// Returns only in the child, which is pid 1 of the new pid namespace. Single-threaded on entry.
fn own_namespaces(cfg: &Cfg) -> Result<(), String> {
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) };
    check("unshare", unsafe {
        libc::unshare(
            libc::CLONE_NEWUSER
                | libc::CLONE_NEWNS
                | libc::CLONE_NEWPID
                | libc::CLONE_NEWNET
                | libc::CLONE_NEWIPC
                | libc::CLONE_NEWUTS,
        )
    })?;
    for (file, text) in [
        ("setgroups", "deny".to_string()),
        ("uid_map", format!("{uid} {uid} 1")),
        ("gid_map", format!("{gid} {gid} 1")),
    ] {
        fs::write(format!("/proc/self/{file}"), text).map_err(|e| format!("write {file}: {e}"))?;
    }
    let child = unsafe { libc::fork() };
    check("fork", child)?;
    if child > 0 {
        let mut status = 0;
        unsafe { libc::waitpid(child, &mut status, 0) };
        exit(if libc::WIFEXITED(status) {
            libc::WEXITSTATUS(status)
        } else {
            128 + libc::WTERMSIG(status)
        });
    }
    unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) };
    let root = cfg.new_root.as_path();
    mount("", Path::new("/"), "", libc::MS_REC | libc::MS_PRIVATE)?;
    mount("tmpfs", root, "tmpfs", libc::MS_NOSUID | libc::MS_NODEV)?;
    let dir = |name: &str| -> Result<PathBuf, String> {
        let d = root.join(name);
        fs::create_dir_all(&d).map_err(|e| format!("mkdir {name}: {e}"))?;
        Ok(d)
    };
    // /tmp first: the workspace and the probe may live below it.
    mount(
        "tmpfs",
        &dir("tmp")?,
        "tmpfs",
        libc::MS_NOSUID | libc::MS_NODEV,
    )?;
    bind(Path::new("/usr"), root, true)?;
    for name in ["bin", "sbin", "lib", "lib64"] {
        let host = Path::new("/").join(name);
        match fs::read_link(&host) {
            Ok(to) => std::os::unix::fs::symlink(to, root.join(name))
                .map_err(|e| format!("symlink {name}: {e}"))?,
            Err(_) => bind(&host, root, true)?,
        }
    }
    for etc in [
        "ld.so.cache",
        "ssl/certs",
        "ca-certificates",
        "passwd",
        "group",
        "nsswitch.conf",
        "localtime",
    ] {
        bind(&Path::new("/etc").join(etc), root, true)?;
    }
    for dev in ["null", "zero", "urandom"] {
        bind(&Path::new("/dev").join(dev), root, false)?;
    }
    for path in &cfg.read_only {
        bind(path, root, true)?;
    }
    for path in &cfg.bind_files {
        bind(path, root, false)?;
    }
    bind(&cfg.ws, root, false)?;
    mount(
        "proc",
        &dir("proc")?,
        "proc",
        libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
    )?;
    std::env::set_current_dir(root).map_err(|e| format!("chdir: {e}"))?;
    let dot = c".".as_ptr();
    check("pivot_root", unsafe {
        libc::syscall(libc::SYS_pivot_root, dot, dot) as libc::c_int
    })?;
    check("umount old root", unsafe {
        libc::umount2(dot, libc::MNT_DETACH)
    })?;
    mount(
        "",
        Path::new("/"),
        "",
        libc::MS_REMOUNT | libc::MS_BIND | libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV,
    )?;
    std::env::set_current_dir(&cfg.ws).map_err(|e| format!("chdir workspace: {e}"))?;
    loopback_up()
}

fn loopback_up() -> Result<(), String> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("lo socket: {e}"))?;
    let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
    request.ifr_name[0] = b'l' as libc::c_char;
    request.ifr_name[1] = b'o' as libc::c_char;
    request.ifr_ifru.ifru_flags = (libc::IFF_UP | libc::IFF_RUNNING) as libc::c_short;
    check("lo up", unsafe {
        libc::ioctl(socket.as_raw_fd(), libc::SIOCSIFFLAGS as _, &request)
    })
}

/// Order matters: descriptors, no-new-privileges, Landlock, seccomp last.
fn harden(cfg: &Cfg) -> Result<(), String> {
    check("close_range", unsafe {
        libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32) as libc::c_int
    })?;
    check("no_new_privs", unsafe {
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)
    })?;
    let no_core = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    check("rlimit core", unsafe {
        libc::setrlimit(libc::RLIMIT_CORE, &no_core)
    })?;
    landlock_rules(cfg).map_err(|e| format!("landlock: {e}"))?;
    if cfg.seccomp {
        seccomp_filters().map_err(|e| format!("seccomp: {e}"))?;
    }
    Ok(())
}

fn landlock_abi() -> i64 {
    // LANDLOCK_CREATE_RULESET_VERSION = 1
    unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, 0usize, 0usize, 1u32) as i64 }
}

fn landlock_rules(cfg: &Cfg) -> Result<(), Box<dyn std::error::Error>> {
    use landlock::{
        Access, AccessFs, CompatLevel, Compatible, PathBeneath, PathFd, Ruleset, RulesetAttr,
        RulesetCreatedAttr, RulesetStatus, ABI,
    };
    // Lowest ABI that also covers truncate. Older kernels fail here instead of running weaker.
    let abi = ABI::V3;
    let (all, read, file) = (
        AccessFs::from_all(abi),
        AccessFs::from_read(abi),
        AccessFs::from_file(abi),
    );
    let mut rules = Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(all)?
        .create()?;
    let system = ["/usr", "/bin", "/sbin", "/lib", "/lib64", "/etc", "/proc"];
    let mut allowed: Vec<(PathBuf, _)> = system.iter().map(|p| (PathBuf::from(p), read)).collect();
    allowed.extend(cfg.read_only.iter().map(|p| (p.clone(), read)));
    allowed.push((cfg.ws.clone(), all));
    for dev in ["/dev/null", "/dev/zero", "/dev/urandom"] {
        allowed.push((PathBuf::from(dev), file));
    }
    for (path, access) in allowed {
        if !path.exists() {
            continue;
        }
        let access = if path.is_dir() { access } else { access & file };
        rules = rules.add_rule(PathBeneath::new(PathFd::new(&path)?, access))?;
    }
    if rules.restrict_self()?.ruleset != RulesetStatus::FullyEnforced {
        return Err("not fully enforced".into());
    }
    Ok(())
}

/// Deny list of `docs/p0/08` §6.1 and 10C-16, plus io_uring and the new mount calls.
fn seccomp_filters() -> Result<(), Box<dyn std::error::Error>> {
    use seccompiler::{
        apply_filter, BpfProgram, SeccompAction, SeccompCmpArgLen as Len, SeccompCmpOp as Op,
        SeccompCondition as Cond, SeccompFilter, SeccompRule,
    };
    use std::collections::BTreeMap;

    let filter = |rules: BTreeMap<i64, Vec<SeccompRule>>, errno: u32| {
        let filter = SeccompFilter::new(
            rules,
            SeccompAction::Allow,
            SeccompAction::Errno(errno),
            std::env::consts::ARCH.try_into()?,
        )?;
        let program: BpfProgram = filter.try_into()?;
        apply_filter(&program)?;
        Ok::<(), Box<dyn std::error::Error>>(())
    };

    // x32 guard, hand written: seccompiler compares the architecture, not the x32 bit of the number.
    #[cfg(target_arch = "x86_64")]
    {
        let op = |code: u32, jt: u8, jf: u8, k: u32| seccompiler::sock_filter {
            code: code as u16,
            jt,
            jf,
            k,
        };
        apply_filter(&[
            op(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, 0, 0, 0), // syscall number
            op(
                libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K,
                0,
                1,
                0x4000_0000,
            ),
            op(
                libc::BPF_RET | libc::BPF_K,
                0,
                0,
                libc::SECCOMP_RET_ERRNO | DENIED_BY_FILTER,
            ),
            op(libc::BPF_RET | libc::BPF_K, 0, 0, libc::SECCOMP_RET_ALLOW),
        ])?;
    }

    // clone3 passes its flags in memory, which seccomp cannot read. ENOSYS makes libc use clone.
    filter(
        BTreeMap::from([(libc::SYS_clone3, Vec::new())]),
        libc::ENOSYS as u32,
    )?;

    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = [
        libc::SYS_ptrace,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_mount,
        libc::SYS_umount2,
        libc::SYS_pivot_root,
        libc::SYS_open_tree,
        libc::SYS_move_mount,
        libc::SYS_fsopen,
        libc::SYS_fsconfig,
        libc::SYS_fsmount,
        libc::SYS_mount_setattr,
        libc::SYS_unshare,
        libc::SYS_setns,
        libc::SYS_bpf,
        libc::SYS_perf_event_open,
        libc::SYS_keyctl,
        libc::SYS_add_key,
        libc::SYS_request_key,
        libc::SYS_init_module,
        libc::SYS_finit_module,
        libc::SYS_delete_module,
        libc::SYS_kexec_load,
        libc::SYS_reboot,
        libc::SYS_io_uring_setup,
        libc::SYS_io_uring_enter,
        libc::SYS_io_uring_register,
    ]
    .into_iter()
    .map(|number| (number, Vec::new()))
    .collect();

    let mut namespace_flags = Vec::new();
    for flag in [
        libc::CLONE_NEWUSER,
        libc::CLONE_NEWNS,
        libc::CLONE_NEWPID,
        libc::CLONE_NEWNET,
        libc::CLONE_NEWIPC,
        libc::CLONE_NEWUTS,
        libc::CLONE_NEWCGROUP,
    ] {
        let flag = flag as u64;
        namespace_flags.push(SeccompRule::new(vec![Cond::new(
            0,
            Len::Qword,
            Op::MaskedEq(flag),
            flag,
        )?])?);
    }
    rules.insert(libc::SYS_clone, namespace_flags);

    // Every socket family except Unix, IPv4 and IPv6 (the conditions of one rule are ANDed).
    let mut other_family = Vec::new();
    for family in [libc::AF_UNIX, libc::AF_INET, libc::AF_INET6] {
        other_family.push(Cond::new(0, Len::Dword, Op::Ne, family as u64)?);
    }
    rules.insert(libc::SYS_socket, vec![SeccompRule::new(other_family)?]);

    filter(rules, DENIED_BY_FILTER)
}
