//! Killing the processes of one attempt (docs/specs/WB-010-tasks.md 10.6). SIGKILL goes to single
//! pids of the daemon's own user, never to a group, and the start time of each is compared again
//! right before its signal.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::io;
#[cfg(any(not(target_os = "linux"), test))]
use std::io::Read as _;
use std::path::Path;
#[cfg(any(not(target_os = "linux"), test))]
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, getpgrp, getpid};
use uuid::Uuid;

use super::journal::Record;
#[cfg(any(target_os = "linux", test))]
use crate::failpoint;
#[cfg(any(target_os = "linux", test))]
use crate::sandbox::{LAUNCHER_ARG0, MODE, WORKER_ARG0};

/// How long the tree may take to be gone.
const DEAD_WITHIN: Duration = Duration::from_secs(5);
const LOOK_AGAIN: Duration = Duration::from_millis(50);
/// The environment variable that only the processes of one attempt carry.
const MARKER: &str = "WB_OUTPUT_DIR=";

/// One process. The environment is compared while the table is read and is not kept.
#[derive(Clone)]
pub struct Row {
    pub pid: u32,
    pub ppid: u32,
    pub pgid: u32,
    pub uid: u32,
    /// Opaque: only compared.
    pub start: String,
    pub zombie: bool,
    /// Its environment holds the marker of the attempt.
    pub marked: bool,
    /// It changed while the table was read, so that the marker could not be told: look again.
    pub unsure: bool,
}

/// The worker of an attempt.
pub struct Worker {
    pub pid: u32,
    /// `None` while the daemon holds the child and has not collected it: its pid and its group
    /// cannot be reused then. After a restart the recorded start time must match.
    pub start: Option<String>,
}

/// The daemon itself, which is never selected.
#[derive(Clone, Copy)]
pub struct Me {
    pub pid: u32,
    pub pgid: u32,
    pub uid: u32,
}

pub fn me() -> Me {
    Me {
        pid: getpid().as_raw_nonzero().get().cast_unsigned(),
        pgid: getpgrp().as_raw_nonzero().get().cast_unsigned(),
        uid: rustix::process::geteuid().as_raw(),
    }
}

/// The worker of a record, or `None` when no pid of it may be matched: no process was recorded, or
/// the machine has booted since.
pub fn recorded(record: &Record, machine_boot: &str) -> Option<Worker> {
    let (pid, start) = record.process.clone()?;
    (!machine_boot.is_empty() && record.machine_boot == machine_boot).then_some(Worker {
        pid,
        start: Some(start),
    })
}

/// The boot of the machine; empty when it cannot be read, and then no recorded pid matches.
pub fn machine_boot() -> String {
    #[cfg(target_os = "linux")]
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok();
    #[cfg(not(target_os = "linux"))]
    let boot = std::process::Command::new("/usr/sbin/sysctl")
        .args(["-n", "kern.bootsessionuuid"])
        .env_clear()
        .stdin(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok());
    boot.unwrap_or_default().trim().to_owned()
}

/// Processes that an earlier look found to be of the attempt, as pid and start time.
pub type Roots = BTreeSet<(u32, String)>;

/// How long the look before the kill of a worker may hold that kill back.
const LOOK_LIMIT: Duration = Duration::from_secs(1);

/// Reads the process table, for the marker of one `out/` folder.
pub type Reader = Arc<dyn Fn(&OsStr) -> io::Result<Vec<Row>> + Send + Sync>;

/// The process table of one attempt, read on a thread of its own: a `ps` or a read of `/proc` that
/// does not return holds nothing up. One read at a time, so at most one such thread stays behind.
pub struct Table {
    reader: Reader,
    pending: Option<Receiver<io::Result<Vec<Row>>>>,
}

impl Table {
    pub fn new(reader: Reader) -> Table {
        Table {
            reader,
            pending: None,
        }
    }

    /// The process table of this machine, for the attempt of the worker `worker`.
    pub fn real(worker: Uuid) -> Table {
        Table::new(Arc::new(move |out_dir| read(out_dir, worker)))
    }

    fn read(&mut self, out_dir: &OsStr, limit: Duration) -> io::Result<Vec<Row>> {
        // A read that is still under way is waited for. An answer that came after its limit is old.
        let under_way = self
            .pending
            .take()
            .filter(|rows| matches!(rows.try_recv(), Err(TryRecvError::Empty)));
        let rows = match under_way {
            Some(rows) => rows,
            None => {
                let (answer, rows) = mpsc::sync_channel(1);
                let (reader, out_dir) = (Arc::clone(&self.reader), out_dir.to_owned());
                thread::Builder::new().spawn(move || {
                    let _ = answer.send(reader(&out_dir));
                })?;
                rows
            }
        };
        match rows.recv_timeout(limit) {
            Ok(read) => read,
            Err(RecvTimeoutError::Timeout) => {
                self.pending = Some(rows);
                Err(io::Error::other("not read in time"))
            }
            Err(RecvTimeoutError::Disconnected) => Err(io::Error::other("not read")),
        }
    }
}

/// The processes to kill, as pid and start time. `groups` are the ids of the groups that were
/// selected at the last look of the same kill: a group stays selected while it has a member, also
/// after its leader is gone.
pub fn select(
    rows: &[Row],
    worker: Option<&Worker>,
    roots: &Roots,
    me: Me,
    groups: &mut BTreeSet<u32>,
) -> Vec<(u32, String)> {
    let allowed = |r: &Row| r.uid == me.uid && r.pid > 1 && r.pid != me.pid;
    // By the number of a group, never the daemon's own: its members are selected one by one.
    let in_one_of = |r: &Row, ids: &BTreeSet<u32>| r.pgid != me.pgid && ids.contains(&r.pgid);
    let held: BTreeSet<u32> = worker
        .filter(|w| w.start.is_none())
        .map(|w| w.pid)
        .into_iter()
        .collect();
    let mut chosen = BTreeSet::new();
    for r in rows.iter().filter(|r| allowed(r)) {
        let is_worker = worker.is_some_and(|w| {
            w.pid == r.pid && w.start.as_ref().is_none_or(|start| *start == r.start)
        });
        // The pid with its start time: a reused pid is no root.
        let root = roots
            .iter()
            .any(|(pid, start)| *pid == r.pid && *start == r.start);
        if r.marked || is_worker || root || in_one_of(r, &held) || in_one_of(r, groups) {
            chosen.insert(r.pid);
        }
    }
    // Descendants, and the members of a group whose id is the pid of a selected process.
    loop {
        let before = chosen.len();
        for r in rows.iter().filter(|r| allowed(r)) {
            if chosen.contains(&r.ppid) || in_one_of(r, &chosen) {
                chosen.insert(r.pid);
            }
        }
        if chosen.len() == before {
            break;
        }
    }
    *groups = rows
        .iter()
        .filter(|r| chosen.contains(&r.pid) && (in_one_of(r, &chosen) || in_one_of(r, groups)))
        .map(|r| r.pgid)
        .collect();
    rows.iter()
        .filter(|r| !r.zombie && chosen.contains(&r.pid))
        .map(|r| (r.pid, r.start.clone()))
        .collect()
}

/// Notes what is of the attempt now, as `roots` for every later look: once the worker is dead,
/// nothing else names a child that left its group and its environment. Returns after
/// `LOOK_LIMIT` at the latest.
pub fn look(table: &mut Table, out_dir: &Path, worker: Option<&Worker>, roots: &mut Roots) {
    match table.read(out_dir.as_os_str(), LOOK_LIMIT) {
        Ok(rows) => {
            let found = select(&rows, worker, roots, me(), &mut BTreeSet::new());
            roots.extend(found);
        }
        Err(e) => log!("cannot read the process table: {e}"),
    }
}

/// Kills until two looks in a row find nothing of the attempt, for at most 5 s. False when
/// something is left, or when the process table cannot be read.
pub fn kill(table: &mut Table, out_dir: &Path, worker: Option<&Worker>, roots: &mut Roots) -> bool {
    let mut read = || table.read(out_dir.as_os_str(), DEAD_WITHIN);
    kill_with(&mut read, &mut signal, worker, roots, me(), DEAD_WITHIN)
}

fn kill_with(
    table: &mut dyn FnMut() -> io::Result<Vec<Row>>,
    signal: &mut dyn FnMut(u32, &str),
    worker: Option<&Worker>,
    roots: &mut Roots,
    me: Me,
    within: Duration,
) -> bool {
    let until = Instant::now() + within;
    let (mut groups, mut clear) = (BTreeSet::new(), 0);
    loop {
        let rows = match table() {
            Ok(rows) => rows,
            Err(e) => {
                log!("cannot read the process table: {e}");
                return false;
            }
        };
        let targets = select(&rows, worker, roots, me, &mut groups);
        roots.extend(targets.iter().cloned());
        let empty = targets.is_empty() && !rows.iter().any(|r| r.unsure);
        clear = if empty { clear + 1 } else { 0 };
        if clear == 2 {
            return true;
        }
        if !empty && Instant::now() >= until {
            return false;
        }
        for (pid, start) in targets {
            signal(pid, &start);
        }
        thread::sleep(LOOK_AGAIN);
    }
}

fn pid_of(pid: u32) -> Option<Pid> {
    i32::try_from(pid).ok().and_then(Pid::from_raw)
}

/// Through a pidfd, so that the pid cannot change between the comparison and the signal.
#[cfg(target_os = "linux")]
fn signal(pid: u32, start: &str) {
    use rustix::process::{PidfdFlags, Signal, pidfd_open, pidfd_send_signal};

    let Some(target) = pid_of(pid) else {
        return;
    };
    let handle = match pidfd_open(target, PidfdFlags::empty()) {
        Ok(handle) => handle,
        Err(rustix::io::Errno::SRCH) => return,
        // Not gone: the next look finds it again.
        Err(e) => {
            log!("cannot hold a process to kill it: {e}");
            return;
        }
    };
    if start_of(pid).as_deref() == Some(start) {
        // An error means the process is gone already; the next look tells.
        let _ = pidfd_send_signal(handle, Signal::KILL);
    }
}

/// ponytail: `ps` gives the start time to the second, so a pid that is reused within the second
/// between the look and the signal would pass. The kernel does not hand out pids that fast.
#[cfg(not(target_os = "linux"))]
fn signal(pid: u32, start: &str) {
    let Some(target) = pid_of(pid) else {
        return;
    };
    if start_of(pid).as_deref() == Some(start) {
        let _ = rustix::process::kill_process(target, rustix::process::Signal::KILL);
    }
}

/// The start time of a running process, in the form of the table.
#[cfg(target_os = "linux")]
pub fn start_of(pid: u32) -> Option<String> {
    let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    Some(parse_stat(&stat)?.3)
}

/// State, parent, group and start time of `/proc/<pid>/stat`. The name in it can hold anything.
pub(super) fn parse_stat(stat: &[u8]) -> Option<(bool, u32, u32, String)> {
    let text = String::from_utf8_lossy(stat);
    let mut fields = text.get(text.rfind(')')? + 1..)?.split_ascii_whitespace();
    let state = fields.next()?;
    let ppid = fields.next()?.parse().ok()?;
    let pgid = fields.next()?.parse().ok()?;
    // Field 22 of the file; the group was field 5.
    let start = fields.nth(16)?.to_owned();
    Some((matches!(state, "Z" | "X"), ppid, pgid, start))
}

/// The effective user of `/proc/<pid>/status`. The owner of the folder will not do: it is root for
/// a process that is not dumpable.
#[cfg(any(target_os = "linux", test))]
fn parse_uid(status: &[u8]) -> Option<u32> {
    let text = String::from_utf8_lossy(status);
    let ids = text.lines().find_map(|line| line.strip_prefix("Uid:"))?;
    ids.split_ascii_whitespace().nth(1)?.parse().ok()
}

/// Whether these are the arguments of the launcher or of the worker of this id (1.4 and section
/// 7), argument by argument. `any_pid`: a test build, where a run without isolation has a worker
/// that is not process 1 of a namespace of its own.
#[cfg(any(target_os = "linux", test))]
fn of_attempt(args: &[&[u8]], id: &[u8], process_1: bool, any_pid: bool) -> bool {
    let [zero, mode, flag, found, rest @ ..] = args else {
        return false;
    };
    // The launcher mode of a container names its worker `--worker`.
    let contained = *mode == crate::container::MODE.as_bytes();
    let named: &[u8] = if contained { b"--worker" } else { b"--id" };
    if *flag != named || *found != id {
        return false;
    }
    // Of the launcher the start does not know what follows.
    let launcher = *zero == LAUNCHER_ARG0.as_bytes() && (*mode == MODE.as_bytes() || contained);
    let worker = *zero == WORKER_ARG0.as_bytes()
        && *mode == b"run"
        && (process_1 || any_pid)
        && failpoint::only_worker_switches(rest);
    launcher || worker
}

/// Whether it is process 1 of a pid namespace below the daemon's: `NSpid` of its `status`.
#[cfg(any(target_os = "linux", test))]
fn inner_process_1(status: &[u8]) -> bool {
    let text = String::from_utf8_lossy(status);
    let Some(ids) = text.lines().find_map(|line| line.strip_prefix("NSpid:")) else {
        return false;
    };
    let mut ids = ids.split_ascii_whitespace();
    // A lone number is the namespace of the daemon, whose process 1 is the init of the machine.
    ids.next().is_some() && ids.next_back() == Some("1")
}

#[cfg(target_os = "linux")]
pub(super) fn read(out_dir: &OsStr, worker: Uuid) -> io::Result<Vec<Row>> {
    read_proc(Path::new("/proc"), out_dir, worker, me().uid)
}

/// `None`: the process has ended while it was read. Every other error fails the look: a process
/// that is left out counts as dead. The rule of `limits.rs`.
#[cfg(any(target_os = "linux", test))]
fn unless_ended(read: io::Result<Vec<u8>>) -> io::Result<Option<Vec<u8>>> {
    match read {
        Ok(read) => Ok(Some(read)),
        Err(e)
            if e.kind() == io::ErrorKind::NotFound
                || e.raw_os_error() == Some(rustix::io::Errno::SRCH.raw_os_error()) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// The table below `proc`. A process is of the attempt by the marker in its environment or by its
/// arguments: the environment of the worker cannot be read, since it is not dumpable.
#[cfg(any(target_os = "linux", test))]
fn read_proc(
    proc: &Path,
    out_dir: &OsStr,
    worker: Uuid,
    uid_of_daemon: u32,
) -> io::Result<Vec<Row>> {
    use std::os::unix::ffi::OsStrExt as _;

    let marker = [MARKER.as_bytes(), out_dir.as_bytes()].concat();
    let id = worker.to_string();
    // A look must see a process of another user: else `/proc` may hide them (`hidepid`), and
    // finding nothing would say nothing.
    std::fs::read(proc.join("1/stat"))?;
    let mut rows = Vec::new();
    for entry in std::fs::read_dir(proc)? {
        let entry = entry?;
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else {
            continue;
        };
        let (Some(status), Some(stat)) = (
            unless_ended(std::fs::read(entry.path().join("status")))?,
            unless_ended(std::fs::read(entry.path().join("stat")))?,
        ) else {
            continue;
        };
        let (Some(uid), Some((zombie, ppid, pgid, start))) =
            (parse_uid(&status), parse_stat(&stat))
        else {
            continue;
        };
        let marked = std::fs::read(entry.path().join("environ"))
            .is_ok_and(|env| env.split(|b| *b == 0).any(|e| e == marker));
        let cmdline = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
        let args: Vec<&[u8]> = cmdline
            .strip_suffix(&[0])
            .unwrap_or(&cmdline)
            .split(|b| *b == 0)
            .collect();
        let process_1 = inner_process_1(&status);
        let any_pid = cfg!(feature = "failpoints");
        let marked = marked || of_attempt(&args, id.as_bytes(), process_1, any_pid);
        // A process that is ending has no arguments any more, and its namespace may still be
        // emptied. An agent can empty its own arguments, but is never process 1.
        let unsure = uid == uid_of_daemon && process_1 && !zombie && cmdline.is_empty();
        rows.push(Row {
            pid,
            ppid,
            pgid,
            uid,
            start,
            zombie,
            marked,
            unsure,
        });
    }
    Ok(rows)
}

#[cfg(not(target_os = "linux"))]
pub fn start_of(pid: u32) -> Option<String> {
    let out = ps(&["-p", &pid.to_string(), "-o", "lstart="]).ok()?;
    let start = words(&out);
    (!start.is_empty()).then_some(start)
}

#[cfg(not(target_os = "linux"))]
fn ps(args: &[&str]) -> io::Result<String> {
    let mut command = std::process::Command::new("/bin/ps");
    command
        .args(args)
        .env_clear()
        // The start time must read the same at every look, also after a restart.
        .env("LC_ALL", "C")
        .env("TZ", "UTC0");
    let out = output_within(&mut command, DEAD_WITHIN)?;
    // `ps -p` of a process that is gone exits 1 with nothing.
    if !out.status.success() && !out.stdout.is_empty() {
        return Err(io::Error::other("ps failed"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(not(target_os = "linux"))]
pub(super) fn read(out_dir: &OsStr, _: Uuid) -> io::Result<Vec<Row>> {
    let path = out_dir.to_string_lossy();
    let tail = plain_tail(&path);
    let columns = "pid=,ppid=,pgid=,uid=,stat=,lstart=,command=";
    // `-E` appends the environment to the command. Without the first look, an argument of a
    // process of the user could pass for its environment.
    let plain = ps(&["-axww", "-o", columns])?;
    let with_env = ps(&["-axwwE", "-o", columns])?;
    if plain.is_empty() {
        return Err(io::Error::other("ps printed nothing"));
    }
    Ok(parse_ps(&plain, &with_env, tail))
}

#[cfg(not(target_os = "linux"))]
fn words(text: &str) -> String {
    text.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

/// What a command prints, when it ends within `limit`; else it is killed.
#[cfg(any(not(target_os = "linux"), test))]
fn output_within(command: &mut Command, limit: Duration) -> io::Result<Output> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut pipe = child.stdout.take();
    let (send, output) = mpsc::sync_channel(1);
    thread::Builder::new().spawn(move || {
        let mut out = Vec::new();
        let read = pipe
            .as_mut()
            .map_or(Ok(0), |pipe| pipe.read_to_end(&mut out));
        let _ = send.send(read.map(|_| out));
    })?;
    let until = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= until {
            child.kill()?;
            child.wait()?;
            return Err(io::Error::other("a command did not end in time"));
        }
        thread::sleep(Duration::from_millis(5));
    };
    // Another process can hold the write end of the pipe: the same limit.
    let stdout = output
        .recv_timeout(until.saturating_duration_since(Instant::now()))
        .map_err(|_| io::Error::other("the output of a command did not end in time"))??;
    Ok(Output {
        status,
        stdout,
        stderr: Vec::new(),
    })
}

/// `ps` writes bytes outside printable ASCII in its own way. So the end of the path after the last
/// of them is matched: the whole path when there is none, and always the folder of the attempt.
#[cfg(any(not(target_os = "linux"), test))]
fn plain_tail(path: &str) -> &str {
    path.rsplit(|c| !matches!(c, ' '..='~'))
        .next()
        .unwrap_or(path)
}

/// The first `count` words of `line`, and what follows them.
#[cfg(any(not(target_os = "linux"), test))]
fn split_words(mut line: &str, count: usize) -> Option<(Vec<&str>, &str)> {
    let mut words = Vec::with_capacity(count);
    for _ in 0..count {
        line = line.trim_start();
        let end = line.find(' ').unwrap_or(line.len());
        if end == 0 {
            return None;
        }
        words.push(&line[..end]);
        line = &line[end..];
    }
    Some((words, line.trim_start()))
}

#[cfg(any(not(target_os = "linux"), test))]
fn parse_ps(plain: &str, with_env: &str, tail: &str) -> Vec<Row> {
    // pid, ppid, pgid, uid, stat and the five words of the start time.
    let parse = |line: &str| {
        let (head, command) = split_words(line, 10)?;
        let number = |i: usize| head[i].parse::<u32>().ok();
        let row = Row {
            pid: number(0)?,
            ppid: number(1)?,
            pgid: number(2)?,
            uid: number(3)?,
            zombie: head[4].starts_with('Z'),
            start: head[5..].join(" "),
            marked: false,
            unsure: false,
        };
        Some((row, command.to_owned()))
    };
    let commands: std::collections::BTreeMap<u32, (String, String)> = plain
        .lines()
        .filter_map(parse)
        .map(|(row, command)| (row.pid, (row.start, command)))
        .collect();
    with_env
        .lines()
        .filter_map(parse)
        .map(|(mut row, full)| {
            let env = commands
                .get(&row.pid)
                .filter(|(start, _)| *start == row.start)
                .and_then(|(_, command)| full.strip_prefix(command.trim_end()));
            match env {
                Some(env) => row.marked = has_entry(env, tail),
                None => row.unsure = full.contains(tail),
            }
            row
        })
        .collect()
}

/// The marker as an entry of an environment that is printed with spaces between the entries, with
/// a value that ends in `tail`.
#[cfg(any(not(target_os = "linux"), test))]
fn has_entry(env: &str, tail: &str) -> bool {
    env.match_indices(MARKER).any(|(at, _)| {
        let value = &env[at + MARKER.len()..];
        env[..at].ends_with(' ')
            && value.match_indices(tail).any(|(end, _)| {
                let after = &value[end + tail.len()..];
                // Still this entry: a path can hold spaces, the next entry holds a `=`.
                (after.is_empty() || after.starts_with([' ', '\n']))
                    && !value[..end].split(' ').skip(1).any(|w| w.contains('='))
            })
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::CommandExt as _;
    use std::process::{Command, Stdio};

    use uuid::Uuid;

    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use super::*;
    use crate::identity::testing::TempDir;

    const ME: Me = Me {
        pid: 100,
        pgid: 100,
        uid: 501,
    };

    fn row(pid: u32, ppid: u32, pgid: u32) -> Row {
        Row {
            pid,
            ppid,
            pgid,
            uid: ME.uid,
            start: format!("s{pid}"),
            zombie: false,
            marked: false,
            unsure: false,
        }
    }

    fn marked(mut r: Row) -> Row {
        r.marked = true;
        r
    }

    fn pids(rows: &[Row], worker: Option<&Worker>) -> Vec<u32> {
        let chosen = select(rows, worker, &Roots::new(), ME, &mut BTreeSet::new());
        chosen.into_iter().map(|t| t.0).collect()
    }

    fn held(pid: u32) -> Worker {
        Worker { pid, start: None }
    }

    /// One process of a made-up `/proc`. `args`: `None` for a `cmdline` that cannot be read.
    fn process(proc: &Path, pid: u32, uid: u32, ns: &str, state: char, args: Option<&[&str]>) {
        let dir = proc.join(pid.to_string());
        std::fs::create_dir(&dir).unwrap();
        let status = format!("Name:\tx\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\nNSpid:\t{ns}\n");
        std::fs::write(dir.join("status"), status).unwrap();
        let zeros = "0 ".repeat(16);
        let stat = format!("{pid} (x) {state} 1 {pid} {zeros}{pid}00");
        std::fs::write(dir.join("stat"), stat).unwrap();
        match args {
            Some(args) => {
                let line: String = args.iter().map(|a| format!("{a}\0")).collect();
                std::fs::write(dir.join("cmdline"), line).unwrap();
            }
            None => std::fs::create_dir(dir.join("cmdline")).unwrap(),
        }
    }

    /// WB-010 part C, section 7: what a later start of the daemon finds by the arguments.
    #[test]
    fn launcher_and_worker_are_found_by_their_arguments() {
        let tmp = TempDir::new();
        let proc = tmp.path();
        let id = Uuid::from_u128(5);
        let (w, longer) = (id.to_string(), format!("{id}x"));
        let launcher = [
            LAUNCHER_ARG0,
            "sandbox-launcher",
            "--id",
            w.as_str(),
            "17",
            "/a",
        ];
        let worker = [WORKER_ARG0, "run", "--id", w.as_str()];
        let other_id = [WORKER_ARG0, "run", "--id", longer.as_str()];
        let more = [WORKER_ARG0, "run", "--id", w.as_str(), "extra"];
        let path = ["/usr/local/bin/wb-worker", "run", "--id", w.as_str()];
        let within = format!("wb-worker run --id {w}");
        let shell = ["sh", "-c", within.as_str()];
        std::fs::create_dir(proc.join("1")).unwrap();
        std::fs::write(proc.join("1/stat"), "1 (init) S 0 1 0").unwrap();
        // Of the attempt: the outer process of the launcher, and the worker as process 1.
        process(proc, 100, 501, "100", 'S', Some(&launcher));
        process(proc, 101, 501, "101\t1", 'S', Some(&worker));
        // Unsure: process 1 of a namespace of this user without arguments.
        process(proc, 103, 501, "103\t1", 'S', Some(&[]));
        process(proc, 104, 501, "104\t4\t1", 'R', None);
        // None of these: another user, the daemon's own namespace, no process 1, a zombie.
        process(proc, 105, 502, "105\t1", 'S', Some(&[]));
        process(proc, 106, 501, "106", 'S', Some(&[]));
        process(proc, 107, 501, "107\t3", 'S', Some(&[]));
        process(proc, 108, 501, "108\t1", 'Z', Some(&[]));
        process(proc, 109, 502, "109", 'S', None);
        // The daemon's own namespace with its lone number, also when that number is 1.
        process(proc, 115, 501, "1", 'S', Some(&[]));
        // None of these has the arguments.
        process(proc, 110, 501, "110\t1", 'S', Some(&other_id));
        process(proc, 111, 501, "111\t1", 'S', Some(&more));
        process(proc, 112, 501, "112\t1", 'S', Some(&path));
        process(proc, 113, 501, "113\t1", 'S', Some(&shell));
        // The marker in the environment still counts.
        process(proc, 114, 501, "114", 'S', Some(&shell));
        std::fs::write(proc.join("114/environ"), "A=1\0WB_OUTPUT_DIR=/o\0").unwrap();

        let rows = read_proc(proc, OsStr::new("/o"), id, 501).unwrap();
        let of = |pick: fn(&Row) -> bool| {
            let mut pids: Vec<u32> = rows.iter().filter(|r| pick(r)).map(|r| r.pid).collect();
            pids.sort_unstable();
            pids
        };
        assert_eq!(of(|r| r.marked), [100, 101, 114]);
        assert_eq!(of(|r| r.unsure), [103, 104]);

        // The record holds the outer process, which is dead: the arguments still find the two.
        let dead = Worker {
            pid: 99,
            start: Some("9900".to_owned()),
        };
        let mine = Me {
            pid: 7,
            pgid: 7,
            uid: 501,
        };
        let chosen = select(
            &rows,
            Some(&dead),
            &Roots::new(),
            mine,
            &mut BTreeSet::new(),
        );
        // In the order of `read_dir`, which has none. The order of the kills does not matter: each
        // process gets SIGKILL, and the end of process 1 takes its namespace with it.
        let mut pids: Vec<u32> = chosen.into_iter().map(|t| t.0).collect();
        pids.sort_unstable();
        assert_eq!(pids, [100, 101, 114]);

        // A process that is gone is left out. One that cannot be read for another reason fails the
        // look: left out, it would count as dead.
        std::fs::create_dir(proc.join("120")).unwrap();
        assert!(read_proc(proc, OsStr::new("/o"), id, 501).is_ok());
        for file in ["status", "stat"] {
            let _ = std::fs::remove_file(proc.join("120/status"));
            let path = proc.join("120").join(file);
            std::fs::create_dir(&path).unwrap();
            if file == "stat" {
                std::fs::write(proc.join("120/status"), "Uid:\t501\t501\n").unwrap();
            }
            assert!(
                read_proc(proc, OsStr::new("/o"), id, 501).is_err(),
                "{file}"
            );
            std::fs::remove_dir(&path).unwrap();
        }
        let ended = io::Error::from_raw_os_error(rustix::io::Errno::SRCH.raw_os_error());
        assert_eq!(unless_ended(Err(ended)).unwrap(), None);

        // `hidepid`: a look that sees no process of another user has failed.
        std::fs::remove_file(proc.join("1/stat")).unwrap();
        assert!(read_proc(proc, OsStr::new("/o"), id, 501).is_err());
    }

    #[test]
    fn the_worker_is_process_1_except_in_a_test_build() {
        let of = |args: &[&str], process_1, any_pid| {
            let args: Vec<&[u8]> = args.iter().map(|a| a.as_bytes()).collect();
            of_attempt(&args, b"w", process_1, any_pid)
        };
        let worker = [WORKER_ARG0, "run", "--id", "w"];
        assert!(of(&worker, true, false));
        assert!(!of(&worker, false, false));
        assert!(of(&worker, false, true));
        let launcher = [LAUNCHER_ARG0, "sandbox-launcher", "--id", "w"];
        assert!(of(&launcher, false, false));
        for args in [
            &[WORKER_ARG0, "sandbox-launcher", "--id", "w"][..],
            &[LAUNCHER_ARG0, "run", "--id", "w"],
            &[WORKER_ARG0, "run", "--i", "w"],
            &[WORKER_ARG0, "run", "--id", "v"],
            &[WORKER_ARG0, "run", "--id"],
        ] {
            assert!(!of(args, true, true), "{args:?}");
        }
        // The switches of a test build, and only those.
        let switched = [
            WORKER_ARG0,
            "run",
            "--id",
            "w",
            "--failpoint-skip-self-check",
        ];
        assert_eq!(of(&switched, true, false), cfg!(feature = "failpoints"));
    }

    fn after_restart(pid: u32, start: &str) -> Worker {
        Worker {
            pid,
            start: Some(start.to_owned()),
        }
    }

    /// The daemon, its shell, a worker (200) with a child and a grandchild in another group, the
    /// agent of the worker (210, its own group) and processes of the user.
    fn table() -> Vec<Row> {
        vec![
            row(1, 0, 1),
            row(100, 1, 100),
            row(101, 100, 100),
            row(200, 100, 200),
            row(201, 200, 200),
            row(202, 201, 202),
            row(210, 200, 210),
            row(211, 210, 210),
            row(300, 1, 300),
            row(301, 300, 300),
        ]
    }

    #[test]
    fn the_worker_its_group_and_its_descendants() {
        assert_eq!(pids(&table(), Some(&held(200))), [200, 201, 202, 210, 211]);
        assert_eq!(pids(&table(), None), [0u32; 0]);
        // A member of the worker's group whose parent is gone.
        let mut rows = table();
        rows.push(row(250, 1, 200));
        assert!(pids(&rows, Some(&held(200))).contains(&250));
    }

    #[test]
    fn a_marked_process_and_the_group_that_it_leads() {
        let rows = [
            marked(row(400, 1, 400)),
            row(401, 1, 400),
            // A member of a group does not take its whole group with it.
            marked(row(500, 1, 499)),
            row(501, 1, 499),
        ];
        assert_eq!(pids(&rows, None), [400, 401, 500]);
    }

    #[test]
    fn a_reused_pid_selects_nothing_and_no_group_number_alone_after_a_restart() {
        // The recorded worker 200 started at another time: it and its children are not selected.
        let reused = after_restart(200, "earlier");
        assert_eq!(pids(&table(), Some(&reused)), [0u32; 0]);
        // The same process as recorded.
        let same = after_restart(200, "s200");
        assert_eq!(pids(&table(), Some(&same)), [200, 201, 202, 210, 211]);
        // The worker is gone; a group with its number is not selected by the number.
        let rows = [row(201, 1, 200), row(202, 201, 200)];
        assert_eq!(pids(&rows, Some(&same)), [0u32; 0]);
        assert_eq!(pids(&rows, Some(&held(200))), [201, 202]);
    }

    #[test]
    fn never_the_daemon_init_another_user_or_by_the_daemons_group() {
        let mut other_user = marked(row(600, 1, 200));
        other_user.uid = 0;
        let rows = [
            marked(row(1, 0, 1)),
            marked(row(ME.pid, 1, 1)),
            // In the daemon's group, and nothing says that it is of the attempt.
            row(101, ME.pid, ME.pgid),
            row(200, 1, 200),
            other_user,
            // Children of an excluded process stay where they are.
            row(102, ME.pid, 102),
        ];
        assert_eq!(pids(&rows, Some(&held(200))), [200]);
        // A worker record that names the daemon.
        assert_eq!(pids(&table(), Some(&held(ME.pid))), [0u32; 0]);
    }

    /// A child can join the daemon's group; that does not hide it.
    #[test]
    fn a_marked_process_or_a_descendant_in_the_daemons_group_is_selected() {
        let rows = [
            row(200, 1, 200),
            row(201, 200, ME.pgid),
            marked(row(300, 1, ME.pgid)),
            row(101, ME.pid, ME.pgid),
        ];
        assert_eq!(pids(&rows, Some(&held(200))), [200, 201, 300]);
    }

    #[test]
    fn a_selected_group_stays_selected_while_it_has_a_member() {
        let mut groups = BTreeSet::new();
        let mut look = |rows: &[Row]| -> Vec<u32> {
            let chosen = select(rows, None, &Roots::new(), ME, &mut groups);
            chosen.into_iter().map(|t| t.0).collect()
        };
        assert_eq!(
            look(&[marked(row(400, 1, 400)), row(401, 1, 400)]),
            [400, 401]
        );
        // The leader is gone, and no marker or parent names the member.
        assert_eq!(look(&[row(401, 1, 400)]), [401]);
        assert_eq!(look(&[]), [0u32; 0]);
        // The number of an empty group says nothing: it may be another one by now.
        assert_eq!(look(&[row(500, 1, 400)]), [0u32; 0]);
    }

    fn looks(tables: &[Vec<Row>], within: Duration) -> (bool, usize, Vec<u32>) {
        let (mut read, mut signalled) = (0, Vec::new());
        let mut table = || {
            read += 1;
            Ok(tables[(read - 1).min(tables.len() - 1)].clone())
        };
        let mut signal = |pid, _: &str| signalled.push(pid);
        let gone = kill_with(&mut table, &mut signal, None, &mut Roots::new(), ME, within);
        (gone, read, signalled)
    }

    #[test]
    fn two_looks_in_a_row_must_find_nothing() {
        let found = vec![marked(row(400, 1, 400))];
        let long = Duration::from_secs(5);
        let run = [vec![], found, vec![], vec![]];
        assert_eq!(looks(&run, long), (true, 4, vec![400]));
        // A process that changed while it was read is no proof of anything.
        let mut changed = row(401, 1, 401);
        changed.unsure = true;
        assert_eq!(
            looks(&[vec![], vec![changed.clone()], vec![], vec![]], long),
            (true, 4, vec![])
        );
        let (gone, _, signalled) = looks(&[vec![changed]], Duration::from_millis(100));
        assert_eq!((gone, signalled), (false, vec![]));
    }

    #[test]
    fn a_noted_process_is_selected_with_its_descendants_unless_its_pid_was_reused() {
        // Its parent is gone, its group is its own, and nothing marks it.
        let rows = [row(300, 1, 300), row(301, 300, 300)];
        let chosen = |start: &str| {
            let roots = Roots::from([(300, start.to_owned())]);
            let found = select(&rows, None, &roots, ME, &mut BTreeSet::new());
            found.into_iter().map(|t| t.0).collect::<Vec<u32>>()
        };
        assert_eq!(chosen(&rows[0].start), [300, 301]);
        assert_eq!(chosen("another start"), [0u32; 0]);
        // Also what a kill finds stays noted for the next one.
        let mut roots = Roots::new();
        let found = vec![marked(row(400, 1, 400))];
        let mut read = 0;
        let mut table = || {
            read += 1;
            Ok(if read == 1 { found.clone() } else { vec![] })
        };
        assert!(kill_with(
            &mut table,
            &mut |_, _| {},
            None,
            &mut roots,
            ME,
            Duration::from_secs(5)
        ));
        assert_eq!(roots, Roots::from([(400, found[0].start.clone())]));
    }

    #[test]
    fn a_table_that_is_not_read_in_time_is_waited_for_again_and_not_twice() {
        let release = Arc::new(AtomicBool::new(false));
        let reads = Arc::new(AtomicU32::new(0));
        let (hang, count) = (Arc::clone(&release), Arc::clone(&reads));
        let mut table = Table::new(Arc::new(move |_: &OsStr| {
            count.fetch_add(1, Ordering::SeqCst);
            while !hang.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(5));
            }
            Ok(Vec::new())
        }));
        let out = OsStr::new("/x/out");
        for _ in 0..3 {
            assert!(table.read(out, Duration::from_millis(20)).is_err());
        }
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        release.store(true, Ordering::SeqCst);
        assert!(table.read(out, Duration::from_secs(30)).is_ok());
    }

    #[test]
    fn a_command_that_does_not_end_is_killed_after_its_limit() {
        let mut sleeps = Command::new("/bin/sleep");
        sleeps.arg("60");
        let began = Instant::now();
        assert!(output_within(&mut sleeps, Duration::from_millis(100)).is_err());
        assert!(began.elapsed() < Duration::from_secs(30));
        // It ends and leaves a process that holds its pipe.
        let mut leaves = Command::new("/bin/sh");
        leaves.args(["-c", "sleep 30 & echo said"]);
        assert!(output_within(&mut leaves, Duration::from_secs(1)).is_err());
        let mut says = Command::new("/bin/sh");
        says.args(["-c", "echo said"]);
        let out = output_within(&mut says, Duration::from_secs(30)).unwrap();
        assert_eq!(out.stdout, b"said\n");
    }

    #[test]
    fn the_match_is_the_whole_path_or_its_end_after_the_last_byte_that_ps_rewrites() {
        let whole = "/tmp/a b/work/x-1/out";
        assert_eq!(plain_tail(whole), whole);
        assert_eq!(plain_tail("/Users/abọc/d/work/x-1/out"), "c/d/work/x-1/out");
        assert_eq!(plain_tail("/a\tb/work/x-1/out"), "b/work/x-1/out");
    }

    #[test]
    fn the_uid_is_the_effective_one_of_the_status() {
        let status = b"Name:\ta\xff b\nState:\tS\nUid:\t501\t502\t503\t504\nGid:\t20\t20\n";
        assert_eq!(parse_uid(status), Some(502));
        assert_eq!(parse_uid(b"Name:\tx\n"), None);
    }

    #[test]
    fn a_zombie_is_not_signalled_but_its_group_is_found() {
        let mut worker = row(200, 100, 200);
        worker.zombie = true;
        let rows = [worker, row(201, 1, 200)];
        assert_eq!(pids(&rows, Some(&held(200))), [201]);
    }

    #[test]
    fn no_pid_of_another_machine_boot() {
        let record = Record {
            runtime: None,
            boot_id: Uuid::nil(),
            machine_boot: "one".into(),
            command: Uuid::nil(),
            attempt_dir: "/x".into(),
            process: Some((200, "s200".into())),
        };
        assert!(recorded(&record, "two").is_none());
        assert!(recorded(&record, "").is_none());
        let worker = recorded(&record, "one").unwrap();
        assert_eq!((worker.pid, worker.start.as_deref()), (200, Some("s200")));
        let none = Record {
            process: None,
            ..record
        };
        assert!(recorded(&none, "one").is_none());
    }

    #[test]
    fn only_an_environment_entry_marks_a_process() {
        let marker = "WB_OUTPUT_DIR=/a b/work/x-1/out";
        // As `ps` writes a home folder that is not ASCII.
        let other = "WB_OUTPUT_DIR=/Users/abM-aM-;M^Mc/a b/work/x-1/out";
        let line = |pid: u32, rest: &str| {
            format!("{pid:>5} 1 {pid} 501 S    Thu Dec  3 10:00:00 2026     {rest}")
        };
        let plain = [
            line(2, "agent"),
            line(3, "agent"),
            line(4, &format!("grep {marker} log")),
            line(5, "agent"),
            line(6, "agent"),
            line(7, "agent"),
            line(8, "agent"),
        ]
        .join("\n");
        let with_env = [
            line(2, &format!("agent PATH=/bin {marker} HOME=/h")),
            line(3, &format!("agent {marker}2 HOME=/h")),
            line(4, &format!("grep {marker} log HOME=/h")),
            line(5, &format!("agent OLD{marker}")),
            line(6, &format!("agent {other} HOME=/h")),
            // The end of the path is in the next entry, not in this one.
            line(7, "agent WB_OUTPUT_DIR=/tmp PWD=/d/work/x-1/out"),
            // It was another command a moment ago.
            line(8, &format!("sleep 30 {marker}")),
        ]
        .join("\n");
        let rows = parse_ps(&plain, &with_env, "/x-1/out");
        let marked: Vec<u32> = rows.iter().filter(|r| r.marked).map(|r| r.pid).collect();
        assert_eq!(marked, [2, 6]);
        let unsure: Vec<u32> = rows.iter().filter(|r| r.unsure).map(|r| r.pid).collect();
        assert_eq!(unsure, [8]);
        assert_eq!(rows[0].start, "Thu Dec 3 10:00:00 2026");
    }

    #[test]
    fn a_name_with_spaces_and_brackets_does_not_shift_the_fields() {
        let stat = b"12 (a) b (c)) S 1 7 7 0 -1 4194304 1 0 0 0 0 0 0 0 20 0 1 0 8912 1 2";
        assert_eq!(parse_stat(stat), Some((false, 1, 7, "8912".to_owned())));
        assert_eq!(parse_stat(b"12 (x"), None);
    }

    /// The process of the next test that only its environment names.
    #[test]
    fn sleeps_when_asked() {
        if std::env::var_os("SLEEP_HERE").is_some() {
            thread::sleep(Duration::from_secs(60));
        }
    }

    /// Real processes: a leader, a child in its group, and a process in a group of its own that
    /// only the environment names. A process without the marker survives.
    #[test]
    fn the_real_table_kills_the_marked_and_the_worker_and_nothing_else() {
        let tmp = TempDir::new();
        // `ps` writes a home folder that is not ASCII in its own way.
        let out = tmp.path().join("abọc/work/an attempt/out");
        let perl = |script: &str| {
            Command::new("/usr/bin/perl")
                .args(["-e", script])
                .env_clear()
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .process_group(0)
                .spawn()
                .unwrap()
        };
        let mut leader = perl("fork; sleep 60");
        // Not a system binary: macOS shows no environment of those, which is the limit of 10.6.
        let mut marked = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "supervisor::tree::tests::sleeps_when_asked"])
            .env_clear()
            .env("SLEEP_HERE", "1")
            .env("WB_OUTPUT_DIR", &out)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let mut bystander = perl("sleep 60");
        // The same names below another data directory: not of this attempt.
        let mut stranger = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "supervisor::tree::tests::sleeps_when_asked"])
            .env_clear()
            .env("SLEEP_HERE", "1")
            .env(
                "WB_OUTPUT_DIR",
                tmp.path().join("other/work/an attempt/out"),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let worker = held(leader.id());
        thread::sleep(Duration::from_millis(500));
        let mut table = Table::real(Uuid::nil());
        assert!(kill(&mut table, &out, Some(&worker), &mut Roots::new()));
        assert_eq!(stranger.try_wait().unwrap(), None);
        stranger.kill().unwrap();
        stranger.wait().unwrap();
        assert!(leader.try_wait().unwrap().is_some() || leader.wait().is_ok());
        assert!(!marked.wait().unwrap().success());
        assert_eq!(bystander.try_wait().unwrap(), None);
        let group = read(out.as_os_str(), Uuid::nil()).unwrap();
        assert!(!group.iter().any(|r| r.pgid == worker.pid && !r.zombie));
        bystander.kill().unwrap();
        bystander.wait().unwrap();
    }

    /// WB-010 part D: the launcher mode of a container is found as that of `process`, by the
    /// command line that it really gets.
    #[test]
    fn the_launcher_mode_of_a_container_is_of_the_attempt() {
        use std::os::unix::ffi::OsStrExt as _;

        use super::super::testing;

        let worker = Uuid::from_u128(5);
        let launch = crate::container::Launch {
            worker,
            execution: Uuid::from_u128(6),
            node: testing::NODE,
            boot: Uuid::from_u128(7),
            parent: 1,
            runtime: testing::socket("/run/r.sock"),
            image: testing::image(),
            attempt_dir: "/d/work/x".into(),
            adapter: wb_domain::values::AgentFrameworkId::parse("claude-code").unwrap(),
            limits: serde_json::from_value(serde_json::json!({
                "wallClockSeconds": 1, "toolCallTimeoutSeconds": 1, "memoryMb": 1,
                "maxProcesses": 1, "cpuCores": 1, "maxFileBytes": 1, "maxEventBytes": 1,
                "maxEvents": 1, "maxArtifactBytes": 1, "maxPolicyDenials": 1,
            }))
            .unwrap(),
            home_files: Vec::new(),
        };
        let command = launch.command(std::path::Path::new("/d/wb-daemon"));
        let mut args: Vec<&[u8]> = vec![LAUNCHER_ARG0.as_bytes()];
        args.extend(command.get_args().map(|a| a.as_bytes()));
        let id = worker.to_string();
        let found = |args: &[&[u8]], id: &str| of_attempt(args, id.as_bytes(), false, false);
        assert!(found(&args, &id));
        assert!(!found(&args, &Uuid::from_u128(6).to_string()));
        // Each mode by its own flag only.
        let named = |mode: &str, flag: &str| {
            let args = [LAUNCHER_ARG0, mode, flag, id.as_str()].map(str::as_bytes);
            found(&args, &id)
        };
        assert!(named(MODE, "--id"));
        assert!(!named(MODE, "--worker"));
        assert!(!named(crate::container::MODE, "--id"));
        assert!(!named("other", "--id"));
    }
}
