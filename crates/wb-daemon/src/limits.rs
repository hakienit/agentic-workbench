//! Memory, process and CPU limits of a worker (docs/specs/WB-010-tasks-c.md section 6).
//!
//! What the integration (C-10) calls. All of it is file work below roots that are given, so it is
//! the same code on every system.
//!
//! **Once, at the start of `run`**, after the data directory is locked (else the leaves of a live
//! daemon are removed) and before any child is started (a child stays in the cgroup of the unit,
//! and then no controller can be switched on): `Cgroups::start(Path::new(CGROUP_ROOT),
//! Path::new("/proc"))`. An error means that there is no delegated subtree: log it and use
//! [`Watch`] for every worker. In the capability, processes are enforced by a cgroup when this
//! succeeded, memory when [`Cgroups::memory`] says so too, and CPU when [`Cgroups::cpu`] does.
//!
//! **Per worker with a cgroup**: [`Cgroups::leaf`] is step 6 of 1.1; an error is
//! `sandbox.setup_failed`. [`Leaf::dir`] is the launcher's cgroup argument. When the worker is
//! collected: [`Leaf::passed`], [`Leaf::usage`], [`Leaf::remove`], in this order. `remove` also
//! after every later failure; it can wait up to 5 s.
//!
//! **Per worker without one, on Linux only** (elsewhere every look fails): [`Watch::new`] with
//! `/proc` and the pid of the daemon's child, then [`Watch::look`] at every tick while the worker
//! lives; it reads only when 2 s have passed. A [`Stop`]: its code and reason go into
//! `stopped_for`, and the caller kills the tree. It is a passed limit, or `worker.crashed` with
//! `watchdog` after three failed looks in a row. An error: log it; the next look is in 2 s.
//! [`Watch::usage`] at the end.
//!
//! `maxProcesses` of the policy is the number for the agent, and our own part comes on top:
//! `pids.max`, which counts threads, is 160 more (outer process, worker with its helper threads,
//! threads of the relay), so with a cgroup the agent can use what we leave free of them. The
//! watchdog counts processes and not the outer one, so it allows one more, for the worker. It
//! also allows 4096 threads in all, or `maxProcesses` + 160 if that is more.
//!
//! This module kills nobody except through the cgroup.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use uuid::Uuid;
use wb_domain::error::ErrorCode;
use wb_domain::policy::Limits;

pub const CGROUP_ROOT: &str = "/sys/fs/cgroup";
const EVERY: Duration = Duration::from_secs(2);
/// How long a cgroup may take to be empty after its kill.
const GONE_WITHIN: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 5000 });
const LOOK_AGAIN: Duration = Duration::from_millis(20);
const OWN_LEAF: &str = "daemon";
const LEAF_PREFIX: &str = "worker-";
const CPU_PERIOD_US: u64 = 100_000;
/// Our own threads in `pids.max`: the outer process, the worker with its helpers and up to 128
/// threads of the relay.
const OWN_PIDS: u64 = 160;
/// The kernel's own bound; it refuses a larger `pids.max`.
const PIDS_MAX: u64 = 4_194_304;
/// The threads that the watchdog allows at least: one process with very many would pass else.
const MAX_THREADS: u64 = 4096;
const FAILED_LOOKS: u32 = 3;
/// More CPUs than Linux takes; a huge quota is refused.
const CORES_MAX: u64 = 8192;
/// ponytail: `USER_HZ`, the unit of the times in `/proc`, is 100 on x86_64 and arm64. Asking for
/// it needs the `param` feature of rustix.
const TICKS_PER_SECOND: u64 = 100;

/// What a worker used, for `WORKER_EXITED`. `None`: not measured.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub cpu_ms: Option<u64>,
    pub max_memory_bytes: Option<u64>,
}

/// Code and reason of 04 section 11 with which the daemon stops the worker.
pub type Stop = (ErrorCode, &'static str);

fn memory_bytes(limits: &Limits) -> u64 {
    limits.memory_mb.saturating_mul(1 << 20)
}

/// The delegated subtree of the daemon.
pub struct Cgroups {
    base: PathBuf,
    cpu: bool,
    memory: bool,
}

impl Cgroups {
    /// Moves the daemon into a leaf, switches the controllers on and removes the leaves of an
    /// earlier start. `root` is where the cgroup tree is mounted, `proc` is `/proc`.
    pub fn start(root: &Path, proc: &Path) -> io::Result<Cgroups> {
        let own = fs::read_to_string(proc.join("self/cgroup"))?;
        let path = own.lines().find_map(|line| line.strip_prefix("0::/"));
        let path = Path::new(path.unwrap_or_default());
        let plain = |c| matches!(c, Component::Normal(_));
        if path.as_os_str().is_empty() || !path.components().all(plain) {
            return Err(io::Error::other("no cgroup of its own"));
        }
        let base = root.join(path);
        let controllers = fs::read_to_string(base.join("cgroup.controllers"))?;
        let has = |name| controllers.split_ascii_whitespace().any(|c| c == name);
        if !has("memory") || !has("pids") {
            return Err(io::Error::other("memory or pids is not delegated"));
        }
        let leaf = base.join(OWN_LEAF);
        if let Err(e) = fs::create_dir(&leaf)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(e);
        }
        let enable = |what: &str| fs::write(base.join("cgroup.subtree_control"), what);
        // "0" is the writing process.
        let moved = fs::write(leaf.join("cgroup.procs"), "0");
        if let Err(e) = moved.and_then(|()| enable("+memory +pids")) {
            // Back as it was.
            let _ = fs::write(base.join("cgroup.procs"), "0");
            let _ = fs::remove_dir(&leaf);
            return Err(e);
        }
        // On its own: without it the other two still hold.
        let cpu = has("cpu") && enable("+cpu").is_ok();
        // Where the kernel does not account swap, memory can move there past the limit.
        let accounted = leaf.join("memory.swap.max").try_exists().unwrap_or(false);
        let memory = accounted || !has_swap(proc);
        let mut old = Vec::new();
        for entry in fs::read_dir(&base)? {
            let entry = entry?;
            let name = entry.file_name();
            let id = name.to_str().and_then(|n| n.strip_prefix(LEAF_PREFIX));
            if id.is_some_and(|id| Uuid::parse_str(id).is_ok()) {
                old.push(entry.path());
            }
        }
        // One that stays costs nothing: no later worker has its name.
        let _ = remove(old);
        Ok(Cgroups { base, cpu, memory })
    }

    /// Whether `cpuCores` is enforced.
    pub fn cpu(&self) -> bool {
        self.cpu
    }

    /// Whether `memoryMb` is enforced; the limit is set also when it is not.
    pub fn memory(&self) -> bool {
        self.memory
    }

    /// The leaf of one worker with its limits set, or none.
    pub fn leaf(&self, worker: Uuid, limits: &Limits) -> io::Result<Leaf> {
        let leaf = Leaf(self.base.join(format!("{LEAF_PREFIX}{worker}")));
        fs::create_dir(&leaf.0)?;
        self.limited(leaf, limits)
    }

    /// The leaf with every limit set, or removed again: a half-limited one is never handed out.
    fn limited(&self, leaf: Leaf, limits: &Limits) -> io::Result<Leaf> {
        if let Err(e) = self.limit(&leaf.0, limits) {
            let _ = leaf.remove();
            return Err(e);
        }
        Ok(leaf)
    }

    fn limit(&self, leaf: &Path, limits: &Limits) -> io::Result<()> {
        let set = |file: &str, value: String| fs::write(leaf.join(file), value);
        set("memory.max", memory_bytes(limits).to_string())?;
        set("memory.oom.group", "1".to_owned())?;
        // The file is missing where the kernel accounts no swap.
        if let Err(e) = set("memory.swap.max", "0".to_owned())
            && leaf.join("memory.swap.max").try_exists()?
        {
            return Err(e);
        }
        let pids = limits.max_processes.saturating_add(OWN_PIDS).min(PIDS_MAX);
        set("pids.max", pids.to_string())?;
        if self.cpu {
            let quota = limits.cpu_cores.min(CORES_MAX) * CPU_PERIOD_US;
            set("cpu.max", format!("{quota} {CPU_PERIOD_US}"))?;
        }
        Ok(())
    }
}

/// The cgroup of one worker.
pub struct Leaf(PathBuf);

impl Leaf {
    pub fn dir(&self) -> &Path {
        &self.0
    }

    /// `limit.memory` when the kernel killed the leaf at its limit. Never `limit.processes`:
    /// `pids.max` refuses a `fork`, and that does not end the run.
    pub fn passed(&self) -> Option<ErrorCode> {
        let events = self.read("memory.events");
        // `oom` too: without it the kill was for the memory of the machine or of a cgroup above.
        (field(&events, "oom") > Some(0) && field(&events, "oom_kill") > Some(0))
            .then_some(ErrorCode::LimitMemory)
    }

    pub fn usage(&self) -> Usage {
        Usage {
            cpu_ms: field(&self.read("cpu.stat"), "usage_usec").map(|us| us / 1000),
            // Since Linux 5.19.
            max_memory_bytes: self.read("memory.peak").trim().parse().ok(),
        }
    }

    /// Removes the leaf; what is still in it is killed.
    pub fn remove(&self) -> io::Result<()> {
        remove(vec![self.0.clone()])
    }

    /// Empty when it cannot be read.
    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.0.join(file)).unwrap_or_default()
    }
}

/// The number of the line `<name> <number>`.
fn field(text: &str, name: &str) -> Option<u64> {
    text.lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(' ')?.parse().ok())
}

/// Removes the leaves. Every busy one is killed before the one wait for all.
fn remove(mut leaves: Vec<PathBuf>) -> io::Result<()> {
    let until = Instant::now() + GONE_WITHIN;
    loop {
        let mut busy = None;
        leaves.retain(|leaf| match fs::remove_dir(leaf) {
            Ok(()) => false,
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => {
                // The kernel kills what is in it.
                let _ = fs::write(leaf.join("cgroup.kill"), "1");
                busy = Some(e);
                true
            }
        });
        match busy {
            None => return Ok(()),
            Some(e) if Instant::now() >= until => return Err(e),
            Some(_) => thread::sleep(LOOK_AGAIN),
        }
    }
}

/// Whether `/proc/swaps` names one: a line below its head. A kernel without swap has no such file;
/// any other error counts as swap.
fn has_swap(proc: &Path) -> bool {
    match fs::read_to_string(proc.join("swaps")) {
        Ok(swaps) => swaps.lines().skip(1).any(|line| !line.trim().is_empty()),
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    }
}

/// The watchdog of one worker without a cgroup. CPU is not limited.
///
/// It takes the processes below `root`, the daemon's child, without `root` itself: below the outer
/// process of the launcher that is the whole pid namespace of the worker, because its process 1
/// takes over every orphan.
///
/// It adds the own, shared and swapped memory of each process, not the pages of program files.
///
/// ponytail: shared memory, and pages shared since a `fork`, count once for each process that has
/// them; files in a tmpfs that no process maps do not count. A cgroup counts both rightly.
pub struct Watch {
    proc: PathBuf,
    root: u32,
    max_memory: u64,
    max_processes: u64,
    max_threads: u64,
    failed: u32,
    next: Option<Instant>,
    cpu_ticks: Option<u64>,
    peak_memory: Option<u64>,
}

impl Watch {
    pub fn new(proc: &Path, root: u32, limits: &Limits) -> Watch {
        Watch {
            proc: proc.to_owned(),
            root,
            max_memory: memory_bytes(limits),
            // And the worker.
            max_processes: limits.max_processes.saturating_add(1),
            max_threads: limits
                .max_processes
                .saturating_add(OWN_PIDS)
                .max(MAX_THREADS),
            failed: 0,
            next: None,
            cpu_ticks: None,
            peak_memory: None,
        }
    }

    /// Why the worker is to be stopped now, if the last look is 2 s old.
    pub fn look(&mut self, now: Instant) -> io::Result<Option<Stop>> {
        if self.next.is_some_and(|at| now < at) {
            return Ok(None);
        }
        self.next = now.checked_add(EVERY);
        match self.measure() {
            Ok(passed) => {
                self.failed = 0;
                Ok(passed.map(|code| (code, "")))
            }
            Err(e) => {
                self.failed = self.failed.saturating_add(1);
                if self.failed < FAILED_LOOKS {
                    return Err(e);
                }
                Ok(Some((ErrorCode::WorkerCrashed, "watchdog")))
            }
        }
    }

    /// One look: the limit that is passed.
    fn measure(&mut self) -> io::Result<Option<ErrorCode>> {
        let below = below(&self.proc, self.root)?;
        if below.is_empty() {
            return Ok(None);
        }
        let (mut memory, mut threads, mut ticks) = (0u64, 0u64, 0u64);
        for &(pid, of_it) in &below {
            let (its_memory, its_threads) = holds(&self.proc.join(pid.to_string()))?;
            memory = memory.saturating_add(its_memory);
            threads = threads.saturating_add(its_threads);
            ticks = ticks.saturating_add(of_it);
        }
        self.peak_memory = self.peak_memory.max(Some(memory));
        self.cpu_ticks = self.cpu_ticks.max(Some(ticks));
        let too_many = below.len() as u64 > self.max_processes || threads > self.max_threads;
        Ok(if too_many {
            Some(ErrorCode::LimitProcesses)
        } else if memory > self.max_memory {
            Some(ErrorCode::LimitMemory)
        } else {
            None
        })
    }

    /// From the looks so far: what came after the last one is not in it.
    pub fn usage(&self) -> Usage {
        Usage {
            cpu_ms: self
                .cpu_ticks
                .map(|t| t.saturating_mul(1000 / TICKS_PER_SECOND)),
            max_memory_bytes: self.peak_memory,
        }
    }
}

/// The processes below `root`, each with its CPU ticks. An error when `root` is not listed: then
/// this is not a look at its processes.
fn below(proc: &Path, root: u32) -> io::Result<Vec<(u32, u64)>> {
    let mut children: HashMap<u32, Vec<(u32, u64)>> = HashMap::new();
    let mut listed = false;
    for entry in fs::read_dir(proc)? {
        let name = entry?.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        // A process that ends while it is read is not counted.
        let stat = unless_ended(fs::read(proc.join(&name).join("stat")))?;
        let Some((ppid, ticks)) = stat.and_then(|s| parse_stat(&s)) else {
            continue;
        };
        listed |= pid == root;
        children.entry(ppid).or_default().push((pid, ticks));
    }
    if !listed {
        return Err(io::Error::other("the worker is not in the process table"));
    }
    let (mut found, mut open) = (Vec::new(), vec![root]);
    while let Some(parent) = open.pop() {
        // Taken out, so that a circle of parents ends.
        for (pid, ticks) in children.remove(&parent).unwrap_or_default() {
            if pid != root {
                found.push((pid, ticks));
                open.push(pid);
            }
        }
    }
    Ok(found)
}

/// Parent and CPU ticks of `/proc/<pid>/stat`: its own and those of the children it collected.
/// The name in it can hold anything.
fn parse_stat(stat: &[u8]) -> Option<(u32, u64)> {
    let text = String::from_utf8_lossy(stat);
    let mut fields = text.get(text.rfind(')')? + 1..)?.split_ascii_whitespace();
    // State, then parent.
    let ppid = fields.nth(1)?.parse().ok()?;
    // Fields 14 to 17 of the file.
    let ticks = fields
        .skip(9)
        .take(4)
        .filter_map(|f| f.parse().ok())
        .fold(0, u64::saturating_add);
    Some((ppid, ticks))
}

/// `None` when the process has ended. Every other error fails the look.
fn unless_ended<T>(read: io::Result<T>) -> io::Result<Option<T>> {
    let ended = |e: &io::Error| {
        e.kind() == io::ErrorKind::NotFound
            || e.raw_os_error() == Some(rustix::io::Errno::SRCH.raw_os_error())
    };
    match read {
        Ok(read) => Ok(Some(read)),
        Err(e) if ended(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Memory in bytes and threads of the process in `dir`; nothing when it has ended.
fn holds(dir: &Path) -> io::Result<(u64, u64)> {
    let Some(status) = unless_ended(fs::read(dir.join("status")))? else {
        return Ok((0, 0));
    };
    let status = String::from_utf8_lossy(&status);
    let memory = match resident(&status) {
        Some(memory) => memory,
        None => of_a_thread(dir)?,
    };
    Ok((memory, number(&status, "Threads").unwrap_or(1)))
}

/// The status of a main thread that has ended has no memory lines, while other threads go on: one
/// of those tells the memory that they all share. A zombie has none.
fn of_a_thread(dir: &Path) -> io::Result<u64> {
    let Some(tasks) = unless_ended(fs::read_dir(dir.join("task")))? else {
        return Ok(0);
    };
    for task in tasks {
        let Some(task) = unless_ended(task)? else {
            continue;
        };
        let status = unless_ended(fs::read(task.path().join("status")))?;
        if let Some(memory) = status.and_then(|s| resident(&String::from_utf8_lossy(&s))) {
            return Ok(memory);
        }
    }
    Ok(0)
}

/// Own, shared and swapped memory of a `status` file, in bytes. `None`: it has no memory lines.
fn resident(status: &str) -> Option<u64> {
    let kb = number(status, "RssAnon")?
        .saturating_add(number(status, "RssShmem").unwrap_or(0))
        .saturating_add(number(status, "VmSwap").unwrap_or(0));
    Some(kb.saturating_mul(1024))
}

/// The number of the line `<name>: <number>` of a `status` file.
fn number(status: &str, name: &str) -> Option<u64> {
    status.lines().find_map(|line| {
        let value = line.strip_prefix(name)?.strip_prefix(':')?;
        value.split_ascii_whitespace().next()?.parse().ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::testing::TempDir;

    const UNIT: &str = "system.slice/wb.service";
    const OWN: &str = "0::/system.slice/wb.service\n";
    const MB: u64 = 1 << 20;

    fn limits(memory_mb: u64, max_processes: u64, cpu_cores: u64) -> Limits {
        Limits {
            wall_clock_seconds: 1,
            tool_call_timeout_seconds: 1,
            memory_mb,
            max_processes,
            cpu_cores,
            max_file_bytes: 1,
            max_event_bytes: 1,
            max_events: 1,
            max_artifact_bytes: 1,
            max_policy_denials: 1,
        }
    }

    fn put(dir: &Path, file: &str, content: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(file), content).unwrap();
    }

    fn get(path: PathBuf) -> String {
        fs::read_to_string(path).unwrap()
    }

    const NO_SWAP: &str = "Filename Type Size Used Priority\n";
    const SWAP: &str = "Filename Type Size Used Priority\n/swapfile file 1 0 -2\n";

    /// `Cgroups::start` with a made-up `/proc`.
    fn start_with(root: &Path, own: &str, swaps: &str) -> io::Result<Cgroups> {
        let proc = TempDir::new();
        put(&proc.path().join("self"), "cgroup", own);
        put(proc.path(), "swaps", swaps);
        Cgroups::start(root, proc.path())
    }

    fn start(root: &TempDir) -> io::Result<Cgroups> {
        start_with(root.path(), OWN, NO_SWAP)
    }

    fn leaf_name() -> String {
        format!("worker-{}", Uuid::now_v7())
    }

    /// A folder that stands for the cgroup tree, with the daemon's unit in it.
    fn tree(controllers: &str) -> (TempDir, PathBuf) {
        let root = TempDir::new();
        let unit = root.path().join(UNIT);
        put(&unit, "cgroup.controllers", controllers);
        (root, unit)
    }

    #[test]
    fn start_moves_the_daemon_and_switches_the_controllers_on() {
        let (root, unit) = tree("cpuset cpu io memory pids\n");
        let cgroups = start(&root).unwrap();
        assert!(cgroups.cpu());
        assert_eq!(get(unit.join("daemon/cgroup.procs")), "0");
        // The stand-in keeps the last write only.
        assert_eq!(get(unit.join("cgroup.subtree_control")), "+cpu");

        let (root, unit) = tree("memory pids\n");
        // The leaf of an earlier start is still there.
        fs::create_dir(unit.join("daemon")).unwrap();
        assert!(!start(&root).unwrap().cpu());
        assert_eq!(get(unit.join("cgroup.subtree_control")), "+memory +pids");
    }

    #[test]
    fn without_a_delegated_subtree_start_is_an_error() {
        for controllers in ["", "memory", "pids cpu", "memory_x pids"] {
            let (root, unit) = tree(controllers);
            assert!(start(&root).is_err(), "{controllers:?}");
            assert!(!unit.join("daemon").exists());
        }
        let (root, unit) = tree("memory pids");
        // The root cgroup, a way out of the tree, version 1 only, nothing.
        put(root.path(), "cgroup.controllers", "memory pids");
        let escape = format!("0::/{UNIT}/../wb.service");
        for own in ["0::/", &escape, "4:memory:/x\n", "", "0::"] {
            assert!(start_with(root.path(), own, NO_SWAP).is_err(), "{own:?}");
        }
        assert!(!unit.join("daemon").exists());
        assert!(!root.path().join("daemon").exists());
        // The controllers cannot be switched on: the daemon goes back.
        fs::create_dir(unit.join("cgroup.subtree_control")).unwrap();
        assert!(start(&root).is_err());
        assert_eq!(get(unit.join("cgroup.procs")), "0");
    }

    #[test]
    fn start_removes_the_leaves_of_an_earlier_start() {
        let (root, unit) = tree("memory pids");
        let empty = unit.join(leaf_name());
        fs::create_dir(&empty).unwrap();
        // Not a leaf of ours.
        for other in ["other", "worker-notes"] {
            fs::create_dir(unit.join(other)).unwrap();
        }
        // Stand for leaves with processes in them: they cannot be removed. So many that one wait for
        // each takes at least `GONE_WITHIN` times their number, far above what one wait for all
        // takes on a loaded machine.
        let busy: Vec<PathBuf> = (0..100).map(|_| unit.join(leaf_name())).collect();
        for leaf in &busy {
            put(leaf, "held", "");
        }
        let began = Instant::now();
        start(&root).unwrap();
        // One wait for all of them, not one for each.
        let one_for_each = GONE_WITHIN * u32::try_from(busy.len()).unwrap();
        assert!(began.elapsed() < one_for_each / 2, "{:?}", began.elapsed());
        assert!(!empty.exists());
        for leaf in &busy {
            assert_eq!(get(leaf.join("cgroup.kill")), "1");
        }
        assert!(unit.join("other").exists());
        assert!(unit.join("worker-notes").exists());
    }

    #[test]
    fn memory_is_not_enforced_where_swap_is_not_accounted() {
        for (swaps, accounted, enforced) in [
            (NO_SWAP, false, true),
            ("", false, true),
            (SWAP, true, true),
            (SWAP, false, false),
        ] {
            let (root, unit) = tree("memory pids");
            if accounted {
                put(&unit.join("daemon"), "memory.swap.max", "max");
            }
            let cgroups = start_with(root.path(), OWN, swaps).unwrap();
            assert_eq!(cgroups.memory(), enforced, "{swaps:?} {accounted}");
        }
        // No such file: the kernel has no swap. One that cannot be read counts as swap.
        let proc = TempDir::new();
        assert!(!has_swap(proc.path()));
        fs::create_dir(proc.path().join("swaps")).unwrap();
        assert!(has_swap(proc.path()));
    }

    #[test]
    fn a_leaf_has_the_limits_of_the_policy() {
        let (root, unit) = tree("cpu memory pids");
        let cgroups = start(&root).unwrap();
        let worker = Uuid::now_v7();
        let leaf = cgroups.leaf(worker, &limits(512, 64, 2)).unwrap();
        assert_eq!(leaf.dir(), unit.join(format!("worker-{worker}")));
        let set = |file: &str| get(leaf.dir().join(file));
        assert_eq!(set("memory.max"), "536870912");
        assert_eq!(set("memory.oom.group"), "1");
        assert_eq!(set("memory.swap.max"), "0");
        // 64 for the agent and 160 of our own.
        assert_eq!(set("pids.max"), "224");
        assert_eq!(set("cpu.max"), "200000 100000");
        // One leaf for each worker.
        assert!(cgroups.leaf(worker, &limits(1, 1, 1)).is_err());

        let huge = limits(u64::MAX, u64::MAX, u64::MAX);
        let leaf = cgroups.leaf(Uuid::now_v7(), &huge).unwrap();
        assert_eq!(get(leaf.dir().join("pids.max")), "4194304");
        assert_eq!(get(leaf.dir().join("cpu.max")), "819200000 100000");

        let (root, _) = tree("memory pids");
        let cgroups = start(&root).unwrap();
        let leaf = cgroups.leaf(Uuid::now_v7(), &limits(1, 1, 1)).unwrap();
        assert!(!leaf.dir().join("cpu.max").exists());
    }

    #[test]
    fn a_limit_that_cannot_be_set_is_an_error() {
        let (root, _) = tree("cpu memory pids");
        let cgroups = start(&root).unwrap();
        for file in [
            "memory.max",
            "memory.oom.group",
            "memory.swap.max",
            "pids.max",
            "cpu.max",
        ] {
            let leaf = TempDir::new();
            // A folder in its place: the write fails.
            fs::create_dir(leaf.path().join(file)).unwrap();
            let set = cgroups.limit(leaf.path(), &limits(1, 1, 1));
            assert!(set.is_err(), "{file}");
        }
        // Such a leaf is not handed out, and its removal is tried.
        let dir = TempDir::new();
        fs::create_dir(dir.path().join("pids.max")).unwrap();
        let leaf = Leaf(dir.path().to_owned());
        assert!(cgroups.limited(leaf, &limits(1, 1, 1)).is_err());
        assert_eq!(get(dir.path().join("cgroup.kill")), "1");
    }

    #[test]
    fn a_leaf_says_that_its_memory_limit_was_passed() {
        let dir = TempDir::new();
        let leaf = Leaf(dir.path().to_owned());
        assert_eq!(leaf.passed(), None);
        for (events, passed) in [
            ("low 0\nhigh 0\nmax 7\noom 1\noom_kill 3\n", true),
            ("max 7\noom 0\noom_kill 0\n", false),
            // Killed for the memory of the machine, not at this limit.
            ("oom 0\noom_kill 1\n", false),
            // At the limit, and nothing was killed.
            ("oom 1\noom_kill 0\noom_group_kill 0\n", false),
            ("oom x\noom_kill -1\n", false),
            ("", false),
        ] {
            put(dir.path(), "memory.events", events);
            let code = passed.then_some(ErrorCode::LimitMemory);
            assert_eq!(leaf.passed(), code, "{events:?}");
        }
        // A refused fork does not end the run.
        put(dir.path(), "pids.events", "max 9\n");
        assert_eq!(leaf.passed(), None);
    }

    #[test]
    fn a_leaf_has_the_usage_of_the_worker() {
        let dir = TempDir::new();
        let leaf = Leaf(dir.path().to_owned());
        assert_eq!(leaf.usage(), Usage::default());
        put(dir.path(), "cpu.stat", "usage_usec 2500999\nuser_usec 1\n");
        put(dir.path(), "memory.peak", "1048576\n");
        let used = Usage {
            cpu_ms: Some(2500),
            max_memory_bytes: Some(1_048_576),
        };
        assert_eq!(leaf.usage(), used);
    }

    #[test]
    fn a_leaf_is_removed_and_a_busy_one_is_killed_first() {
        let root = TempDir::new();
        let leaf = Leaf(root.path().join("worker-a"));
        fs::create_dir(leaf.dir()).unwrap();
        leaf.remove().unwrap();
        assert!(!leaf.dir().exists());
        // Gone already.
        leaf.remove().unwrap();
        put(leaf.dir(), "held", "");
        assert!(leaf.remove().is_err());
        assert_eq!(get(leaf.dir().join("cgroup.kill")), "1");
    }

    /// One process of a made-up `/proc`: 3 ticks of its own and 2 of collected children.
    fn process(proc: &Path, pid: u32, ppid: u32, rss_mb: u64) {
        let dir = proc.join(pid.to_string());
        // The name holds what a parser may trip over.
        let stat = format!("{pid} (a) R 1 (b) S {ppid} 1 1 0 -1 0 0 0 0 0 2 1 1 1 20 0 1\n");
        put(&dir, "stat", &stat);
        put(&dir, "status", &status(rss_mb * 1024, 1));
    }

    /// A `status` with `kb` of own memory, and lines that do not count.
    fn status(kb: u64, threads: u64) -> String {
        format!(
            "Name:\ta\nVmRSS:\t  999999999 kB\nRssAnon:\t  {kb} kB\nRssFile:\t 999999999 kB\n\
             RssShmem:\t0 kB\nVmSwap:\t0 kB\nThreads:\t{threads}\n"
        )
    }

    /// 10 is the daemon's child; 11 and 12 are below it, 1 and 99 are not.
    fn processes() -> TempDir {
        let proc = TempDir::new();
        process(proc.path(), 1, 0, 1000);
        process(proc.path(), 10, 1, 1000);
        process(proc.path(), 11, 10, 30);
        process(proc.path(), 12, 11, 20);
        process(proc.path(), 99, 1, 1000);
        fs::create_dir(proc.path().join("sys")).unwrap();
        proc
    }

    fn look(proc: &TempDir, limits: &Limits) -> Option<ErrorCode> {
        let mut watch = Watch::new(proc.path(), 10, limits);
        watch.look(Instant::now()).unwrap().map(|(code, _)| code)
    }

    #[test]
    fn the_watchdog_adds_the_memory_of_the_processes_below_the_child() {
        let proc = processes();
        assert_eq!(look(&proc, &limits(50, 9, 1)), None);
        assert_eq!(look(&proc, &limits(49, 9, 1)), Some(ErrorCode::LimitMemory));
    }

    #[test]
    fn the_watchdog_counts_the_processes_below_the_child() {
        let proc = processes();
        // Two below the child: the worker and one of the agent.
        assert_eq!(look(&proc, &limits(100, 1, 1)), None);
        assert_eq!(
            look(&proc, &limits(100, 0, 1)),
            Some(ErrorCode::LimitProcesses)
        );
        // A zombie has no memory and is a process.
        put(&proc.path().join("13"), "stat", "13 (z) Z 12 1");
        assert_eq!(look(&proc, &limits(100, 2, 1)), None);
        assert_eq!(
            look(&proc, &limits(100, 1, 1)),
            Some(ErrorCode::LimitProcesses)
        );
    }

    #[test]
    fn the_watchdog_looks_every_2_s_and_keeps_the_highest() {
        let proc = processes();
        let mut watch = Watch::new(proc.path(), 10, &limits(40, 9, 1));
        assert_eq!(watch.usage(), Usage::default());
        let start = Instant::now();
        let passed = Some((ErrorCode::LimitMemory, ""));
        assert_eq!(watch.look(start).unwrap(), passed);
        let used = Usage {
            // Twice 5 ticks of 10 ms.
            cpu_ms: Some(100),
            max_memory_bytes: Some(50 * MB),
        };
        assert_eq!(watch.usage(), used);
        fs::remove_dir_all(proc.path().join("12")).unwrap();
        process(proc.path(), 11, 10, 45);
        let soon = start + EVERY - Duration::from_millis(1);
        assert_eq!(watch.look(soon).unwrap(), None);
        assert_eq!(watch.usage(), used);
        assert_eq!(watch.look(start + EVERY).unwrap(), passed);
        // Less CPU and memory than before: the highest stays.
        assert_eq!(watch.usage(), used);
    }

    #[test]
    fn three_failed_looks_in_a_row_stop_the_attempt() {
        let proc = processes();
        let mut watch = Watch::new(proc.path(), 500, &limits(100, 9, 1));
        let at = |n: u32| Instant::now() + EVERY * n;
        let stop = Some((ErrorCode::WorkerCrashed, "watchdog"));
        assert!(watch.look(at(1)).is_err());
        // Too early is no look.
        assert_eq!(watch.look(at(1)).unwrap(), None);
        assert!(watch.look(at(3)).is_err());
        // One good look sets the count back.
        process(proc.path(), 500, 1, 1);
        assert_eq!(watch.look(at(5)).unwrap(), None);
        fs::remove_dir_all(proc.path().join("500")).unwrap();
        assert!(watch.look(at(7)).is_err());
        assert!(watch.look(at(9)).is_err());
        assert_eq!(watch.look(at(11)).unwrap(), stop);
        assert_eq!(watch.look(at(13)).unwrap(), stop);
        let mut watch = Watch::new(&proc.path().join("gone"), 10, &limits(1, 1, 1));
        assert!(watch.look(Instant::now()).is_err());
    }

    #[test]
    fn only_a_process_that_has_ended_may_be_missed() {
        let gone = |e: io::Error| unless_ended::<()>(Err(e)).map(|r| r.is_none());
        assert!(gone(io::ErrorKind::NotFound.into()).unwrap());
        let esrch = rustix::io::Errno::SRCH.raw_os_error();
        assert!(gone(io::Error::from_raw_os_error(esrch)).unwrap());
        assert!(gone(io::ErrorKind::PermissionDenied.into()).is_err());

        // A folder in the place of a file: a read error that is neither.
        for file in ["12/stat", "12/status", "99/stat"] {
            let proc = processes();
            fs::remove_file(proc.path().join(file)).unwrap();
            fs::create_dir(proc.path().join(file)).unwrap();
            let mut watch = Watch::new(proc.path(), 10, &limits(100, 9, 1));
            assert!(watch.look(Instant::now()).is_err(), "{file}");
        }
        // The same below `task`, which is read when the main thread has ended.
        for file in ["task", "task/13/status"] {
            let proc = processes();
            let eleven = proc.path().join("11");
            put(&eleven, "status", "Threads: 1\n");
            if file == "task" {
                put(&eleven, file, "");
            } else {
                fs::create_dir_all(eleven.join(file)).unwrap();
            }
            let mut watch = Watch::new(proc.path(), 10, &limits(100, 9, 1));
            assert!(watch.look(Instant::now()).is_err(), "{file}");
        }
        // Ended between the two files: no error.
        let proc = processes();
        fs::remove_file(proc.path().join("12/status")).unwrap();
        assert_eq!(look(&proc, &limits(100, 9, 1)), None);
    }

    #[test]
    fn swapped_and_shared_memory_count() {
        let proc = processes();
        let lines = "RssAnon: 1024 kB\nRssShmem: 2048 kB\nVmSwap: 4096 kB\nThreads: 1\n";
        put(&proc.path().join("11"), "status", lines);
        let mut watch = Watch::new(proc.path(), 10, &limits(100, 9, 1));
        watch.look(Instant::now()).unwrap();
        // 7 MiB of 11 and 20 MiB of 12.
        assert_eq!(watch.usage().max_memory_bytes, Some(27 * MB));
    }

    #[test]
    fn a_process_whose_main_thread_ended_still_counts() {
        let proc = processes();
        let eleven = proc.path().join("11");
        put(&eleven, "status", "Name:\ta\nState:\tZ\nThreads:\t3\n");
        // Its own thread first or last, the one that lives tells the memory, once.
        put(&eleven.join("task/11"), "status", "Name:\ta\nThreads:\t3\n");
        for thread in ["task/13", "task/14"] {
            put(&eleven.join(thread), "status", &status(40 * 1024, 3));
        }
        let mut watch = Watch::new(proc.path(), 10, &limits(100, 9, 1));
        watch.look(Instant::now()).unwrap();
        assert_eq!(watch.usage().max_memory_bytes, Some(60 * MB));
    }

    #[test]
    fn the_watchdog_limits_the_threads_of_all_processes() {
        let proc = processes();
        let threads = |eleven: u64, twelve: u64| {
            put(&proc.path().join("11"), "status", &status(1, eleven));
            put(&proc.path().join("12"), "status", &status(1, twelve));
        };
        let passed = Some(ErrorCode::LimitProcesses);
        threads(4000, 96);
        assert_eq!(look(&proc, &limits(100, 9, 1)), None);
        threads(4000, 97);
        assert_eq!(look(&proc, &limits(100, 9, 1)), passed);
        // `maxProcesses` + 160 where that is more.
        threads(5000, 160);
        assert_eq!(look(&proc, &limits(100, 5000, 1)), None);
        threads(5000, 161);
        assert_eq!(look(&proc, &limits(100, 5000, 1)), passed);
    }

    #[test]
    fn the_process_limit_is_told_before_the_memory_limit() {
        let proc = processes();
        assert_eq!(
            look(&proc, &limits(1, 0, 1)),
            Some(ErrorCode::LimitProcesses)
        );
    }

    #[test]
    fn nothing_in_a_process_table_panics() {
        let proc = TempDir::new();
        let huge = u64::MAX;
        let stat = |pid: u32, content: &[u8]| {
            let dir = proc.path().join(pid.to_string());
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("stat"), content).unwrap();
            dir
        };
        // Its own grandparent, and huge numbers.
        let line = format!("2 (a) S 3 1 1 0 -1 0 0 0 0 0 {huge} {huge} {huge} {huge}");
        let two = stat(2, line.as_bytes());
        let three = stat(3, b"3 (\xff\n) S 2 x");
        for dir in [&two, &three] {
            let lines = format!("RssAnon: {huge} kB\nVmSwap: {huge} kB\nThreads: {huge}\n");
            fs::write(dir.join("status"), lines).unwrap();
        }
        // Its own parent, cut short, not a number, empty, no `stat`.
        stat(4, b"4 (a) S 4 1");
        stat(5, b"5 (a");
        stat(6, b"6 (a) S x");
        stat(7, b")");
        stat(8, b"");
        stat(10, b"10 (a) S 2 1");
        fs::create_dir(proc.path().join("9")).unwrap();
        let mut watch = Watch::new(proc.path(), 2, &limits(huge, 0, 0));
        let code = watch.look(Instant::now()).unwrap();
        assert_eq!(code, Some((ErrorCode::LimitProcesses, "")));
        assert_eq!(watch.usage().max_memory_bytes, Some(huge));
        assert_eq!(watch.usage().cpu_ms, Some(0));
        let mut watch = Watch::new(proc.path(), 2, &limits(huge, huge, 0));
        assert_eq!(watch.look(Instant::now()).unwrap(), None);
        let mut watch = Watch::new(proc.path(), 3, &limits(1, 9, 1));
        watch.look(Instant::now()).unwrap();
        assert_eq!(watch.usage().cpu_ms, Some(huge));
        let mut watch = Watch::new(proc.path(), 4, &limits(0, 0, 0));
        assert_eq!(watch.look(Instant::now()).unwrap(), None);
    }
}
