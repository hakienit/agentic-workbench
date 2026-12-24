//! Carries the plan out (tasks section 1.2). Fail closed: the first error ends the launcher; nothing
//! is skipped and nothing is retried.

use std::collections::{BTreeMap, HashSet};
use std::convert::Infallible;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read as _};
use std::os::fd::{AsFd as _, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Component, Path};
use std::process::Command;

use landlock::{
    ABI, Access as _, AccessFs, BitFlags, CompatLevel, Compatible as _, PathBeneath, PathFd,
    Ruleset, RulesetAttr as _, RulesetCreatedAttr as _, RulesetStatus,
};
use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, ResolveFlags};
use rustix::io::Errno;
use rustix::mount::{
    FsMountFlags, FsOpenFlags, MountAttrFlags, MountPropagationFlags, MoveMountFlags,
    OpenTreeFlags, UnmountFlags,
};
use rustix::process::{Resource, Rlimit, Signal, WaitOptions};
use rustix::thread::{CapabilitySet, CapabilitySets};

use super::plan::{Attributes, Host, Mount, Rights, Tree, plan, rights};
use super::{Fail, Faults, Launch, WORKER_ARG0, sys};

/// Placeholders only.
const ROOT_SIZE: &str = "16m";
const TMP_SIZE: &str = "512m";
/// The folder of the two things that are laid over a denied place.
const MASKS: &str = ".wb-mask";
/// Most single mounts in the rebuilt `readOnly` folders (tasks section 3.3).
const SINGLE_MOUNTS_MAX: u32 = 10_000;

trait At<T> {
    /// Names the step that failed.
    fn at(self, step: &'static str) -> Result<T, Fail>;
}

impl<T, E: Into<io::Error>> At<T> for Result<T, E> {
    fn at(self, step: &'static str) -> Result<T, Fail> {
        self.map_err(|e| Fail {
            step,
            errno: e.into().raw_os_error().unwrap_or(0),
        })
    }
}

fn refuse<T>(step: &'static str) -> Result<T, Fail> {
    Err(Fail { step, errno: 0 })
}

/// Returns only when the sandbox was not built.
pub fn enter(launch: &Launch) -> Fail {
    match run(launch) {
        Err(fail) => fail,
    }
}

fn run(launch: &Launch) -> Result<Infallible, Fail> {
    // Step 1.
    let root = rustix::process::getuid().is_root()
        || rustix::process::geteuid().is_root()
        || rustix::process::getgid().is_root()
        || rustix::process::getegid().is_root();
    if root {
        return refuse("root");
    }
    sys::close_range(3, u32::MAX, 0).at("close_descriptors")?;
    rustix::process::setsid().at("setsid")?;
    let program = std::env::current_exe().at("own_program")?;
    let Some(folder) = program.parent() else {
        return refuse("own_program");
    };
    let worker = folder.join("wb-worker");
    let mounts = plan(launch, &worker, &host).or_else(refuse)?;
    let Some(environment) = launch.worker_environment() else {
        return refuse("environment");
    };

    // Step 2, before the namespaces: afterwards the cgroup tree is not reachable.
    if let Some(cgroup) = &launch.cgroup {
        fs::write(cgroup.join("cgroup.procs"), std::process::id().to_string()).at("cgroup")?;
    }

    // Step 3.
    let (uid, gid) = (
        rustix::process::getuid().as_raw(),
        rustix::process::getgid().as_raw(),
    );
    let mut namespaces = libc::CLONE_NEWUSER
        | libc::CLONE_NEWNS
        | libc::CLONE_NEWPID
        | libc::CLONE_NEWIPC
        | libc::CLONE_NEWUTS;
    if !launch.faults.has(Faults::NO_NET_NAMESPACE) {
        namespaces |= libc::CLONE_NEWNET;
    }
    sys::unshare(namespaces).at("namespaces")?;
    fs::write("/proc/self/setgroups", "deny").at("setgroups")?;
    fs::write("/proc/self/uid_map", format!("{uid} {uid} 1")).at("uid_map")?;
    fs::write("/proc/self/gid_map", format!("{gid} {gid} 1")).at("gid_map")?;

    // Step 4: after the change of credentials, which can clear the signal.
    die_with_parent()?;
    let parent = rustix::process::getppid().map(|p| p.as_raw_pid().unsigned_abs());
    if parent != Some(launch.parent) {
        return refuse("parent");
    }
    // Part of step 11, here so that the outer process has it too. 1, not 0: a core dump that goes
    // to a program is stopped only by 1.
    let core = Rlimit {
        current: Some(1),
        maximum: Some(1),
    };
    rustix::process::setrlimit(Resource::Core, core).at("core_limit")?;

    // Step 5.
    let (mut reader, writer) = io::pipe().at("pipe")?;
    if let Some(child) = sys::fork().at("fork")? {
        drop(reader);
        // The outer process gives up its rights while it can still say which step failed; if one
        // does, its death ends the inner process.
        empty_bounding_set()?;
        empty_capability_sets()?;
        rustix::thread::set_no_new_privs(true).at("no_new_privs")?;
        // So that the daemon sees the end of stdout when the worker closes it.
        let _ = sys::close_range(0, 2, 0);
        // The outer process holds `writer` until it dies; that is how the inner one sees it.
        let code = wait(child);
        drop(writer);
        std::process::exit(code);
    }

    // Step 6.
    drop(writer);
    die_with_parent()?;
    rustix::fs::fcntl_setfl(&reader, OFlags::NONBLOCK).at("parent_pipe")?;
    match reader.read(&mut [0]) {
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
        // The other end is closed: the outer process is dead.
        _ => return refuse("parent"),
    }

    // Steps 7 to 9.
    build_root(launch, &mounts)?;
    // Step 10.
    if !launch.faults.has(Faults::NO_NET_NAMESPACE) {
        sys::loopback_up().at("loopback")?;
    }
    // Step 11.
    // Ours, or the hard limit of the service if that is smaller: a limit cannot be raised.
    let ours = launch.max_file_bytes;
    let hard = rustix::process::getrlimit(Resource::Fsize).maximum;
    let size = Some(hard.map_or(ours, |hard| hard.min(ours)));
    let file = Rlimit {
        current: size,
        maximum: size,
    };
    rustix::process::setrlimit(Resource::Fsize, file).at("file_limit")?;
    sys::ignore_file_size_signal().at("file_signal")?;
    // Step 12.
    let keep = launch.faults.has(Faults::KEEP_CAPABILITIES);
    if !keep {
        empty_bounding_set()?;
    }
    rustix::thread::set_no_new_privs(true).at("no_new_privs")?;
    restrict_files(launch, &mounts)?;
    if !keep {
        empty_capability_sets()?;
    }
    // Step 13.
    sys::close_range(3, u32::MAX, libc::CLOSE_RANGE_CLOEXEC).at("close_descriptors")?;
    if !launch.faults.has(Faults::NO_LAUNCHER_FILTER) {
        filter_calls()?;
    }
    // Step 14.
    let error = Command::new(&worker)
        .arg0(WORKER_ARG0)
        .args(launch.worker_arguments())
        .env_clear()
        .envs(environment)
        .exec();
    Err(error).at("exec")
}

fn die_with_parent() -> Result<(), Fail> {
    rustix::process::set_parent_process_death_signal(Some(Signal::KILL)).at("parent_signal")
}

/// The outer process waits for the inner one. Returns the exit code. It can print nothing here,
/// so it never ends with [`super::SETUP_FAILED`] of its own.
fn wait(child: rustix::process::Pid) -> i32 {
    loop {
        match rustix::process::waitpid(Some(child), WaitOptions::empty()) {
            Ok(Some((_, status))) => {
                if let Some(code) = status.exit_status() {
                    return code;
                }
                if let Some(signal) = status.terminating_signal() {
                    sys::die_by(signal);
                    return 128 + signal;
                }
            }
            Ok(None) | Err(Errno::INTR) => {}
            // Cannot happen with a child of our own. The daemon sees a killed launcher.
            Err(_) => {
                sys::die_by(libc::SIGKILL);
                return 128 + libc::SIGKILL;
            }
        }
    }
}

fn empty_bounding_set() -> Result<(), Fail> {
    for bit in 0..64 {
        let capability = CapabilitySet::from_bits_retain(1 << bit);
        match rustix::thread::remove_capability_from_bounding_set(capability) {
            Ok(()) => {}
            // Above the last capability that this kernel has.
            Err(Errno::INVAL) => break,
            Err(e) => return Err(e).at("bounding_set"),
        }
    }
    Ok(())
}

/// The ambient, inheritable, permitted and effective sets.
fn empty_capability_sets() -> Result<(), Fail> {
    rustix::thread::clear_ambient_capability_set().at("capabilities")?;
    let none = CapabilitySets {
        effective: CapabilitySet::empty(),
        permitted: CapabilitySet::empty(),
        inheritable: CapabilitySet::empty(),
    };
    rustix::thread::set_capabilities(None, none).at("capabilities")
}

/// The number of the system error below an error of a library.
fn errno_of(error: &(dyn std::error::Error + 'static)) -> i32 {
    let mut next = Some(error);
    while let Some(error) = next {
        if let Some(io) = error.downcast_ref::<io::Error>() {
            return io.raw_os_error().unwrap_or(0);
        }
        next = error.source();
    }
    0
}

/// The second layer (tasks section 3.2). Anything but fully enforced is an error.
fn restrict_files(launch: &Launch, mounts: &[Mount]) -> Result<(), Fail> {
    let mut abi = sys::landlock_abi().at("landlock_abi")?;
    if launch.faults.has(Faults::LANDLOCK_ABI_2) {
        abi = 2;
    }
    if abi < 3 {
        return refuse("landlock_too_old");
    }
    let failed = |e: &(dyn std::error::Error + 'static)| Fail {
        step: "landlock",
        errno: errno_of(e),
    };
    let handled: BitFlags<AccessFs> = AccessFs::from_all(ABI::V3);
    let mut rules = Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(handled)
        .and_then(Ruleset::create)
        .map_err(|e| failed(&e))?;
    for (path, rights) in rights(launch, mounts) {
        let mut access = match rights {
            Rights::Read => AccessFs::from_read(ABI::V3),
            Rights::All => handled,
            Rights::Device => AccessFs::ReadFile | AccessFs::WriteFile,
            Rights::Look => AccessFs::ReadFile | AccessFs::ReadDir,
        };
        // A rule on a file takes only rights of files.
        if !fs::metadata(&path).at("landlock")?.is_dir() {
            access &= AccessFs::from_file(ABI::V3);
        }
        let beneath = PathBeneath::new(PathFd::new(&path).map_err(|e| failed(&e))?, access);
        rules = rules.add_rule(beneath).map_err(|e| failed(&e))?;
    }
    let status = rules.restrict_self().map_err(|e| failed(&e))?;
    if status.ruleset != RulesetStatus::FullyEnforced {
        return refuse("landlock");
    }
    Ok(())
}

fn filter_calls() -> Result<(), Fail> {
    let errno = libc::EPERM as u16;
    let Ok(filter) = wb_domain::seccomp::filter(errno) else {
        return refuse("seccomp");
    };
    for program in &filter.programs {
        if seccompiler::apply_filter(program).is_err() {
            // The last system call of this thread is the one that failed.
            return Err(io::Error::last_os_error()).at("seccomp");
        }
    }
    Ok(())
}

fn host(path: &Path) -> Option<Host> {
    super::deny::look(path).map(|node| node.kind)
}

/// A held source. Without `follow`, no part of the path may be a link.
fn open_source(path: &Path, follow: bool) -> io::Result<OwnedFd> {
    let resolve = if follow {
        ResolveFlags::empty()
    } else {
        ResolveFlags::NO_SYMLINKS
    };
    let flags = OFlags::PATH | OFlags::CLOEXEC;
    Ok(rustix::fs::openat2(
        CWD,
        path,
        flags,
        Mode::empty(),
        resolve,
    )?)
}

/// What stands at `at` below `root` now, through the mounts on the way and through no link.
fn open_inside(root: &OwnedFd, at: &Path) -> io::Result<OwnedFd> {
    let relative = at.strip_prefix("/").map_err(io::Error::other)?;
    let flags = OFlags::PATH | OFlags::CLOEXEC;
    let resolve = ResolveFlags::NO_SYMLINKS | ResolveFlags::BENEATH;
    Ok(rustix::fs::openat2(
        root,
        relative,
        flags,
        Mode::empty(),
        resolve,
    )?)
}

/// The entry `name` of a held folder; a link is the link itself.
fn open_entry(folder: &OwnedFd, name: &OsStr) -> io::Result<OwnedFd> {
    let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(rustix::fs::openat(folder, name, flags, Mode::empty())?)
}

fn new_filesystem(
    kind: &str,
    options: &[(&str, &str)],
    attributes: MountAttrFlags,
) -> io::Result<OwnedFd> {
    let filesystem = rustix::mount::fsopen(kind, FsOpenFlags::FSOPEN_CLOEXEC)?;
    for (key, value) in options {
        rustix::mount::fsconfig_set_string(filesystem.as_fd(), *key, *value)?;
    }
    rustix::mount::fsconfig_create(filesystem.as_fd())?;
    Ok(rustix::mount::fsmount(
        &filesystem,
        FsMountFlags::FSMOUNT_CLOEXEC,
        attributes,
    )?)
}

/// Neither set-user-id programs nor devices.
fn safe() -> MountAttrFlags {
    MountAttrFlags::MOUNT_ATTR_NOSUID | MountAttrFlags::MOUNT_ATTR_NODEV
}

/// Attaches the detached mount `tree` to what `to` holds.
fn attach(tree: &OwnedFd, to: &OwnedFd) -> io::Result<()> {
    Ok(rustix::mount::move_mount(
        tree,
        "",
        to,
        "",
        MoveMountFlags::MOVE_MOUNT_F_EMPTY_PATH | MoveMountFlags::MOVE_MOUNT_T_EMPTY_PATH,
    )?)
}

/// The folder of `at` below `root`, made on the way where it is missing, one component at a time
/// and through no link; and the last name of `at`.
fn parent_of<'a>(root: &OwnedFd, at: &'a Path) -> io::Result<(OwnedFd, &'a OsStr)> {
    let mut names = at.components().filter_map(|c| match c {
        Component::Normal(name) => Some(name),
        _ => None,
    });
    let mut name = names.next().ok_or(io::ErrorKind::InvalidInput)?;
    let mut folder = root.try_clone()?;
    for next in names {
        make_folder(&folder, name)?;
        folder = open_folder(&folder, name)?;
        name = next;
    }
    Ok((folder, name))
}

fn open_folder(parent: &OwnedFd, name: &OsStr) -> io::Result<OwnedFd> {
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(rustix::fs::openat(parent, name, flags, Mode::empty())?)
}

fn make_folder(parent: &OwnedFd, name: &OsStr) -> io::Result<()> {
    match rustix::fs::mkdirat(parent, name, Mode::RWXU) {
        Ok(()) | Err(Errno::EXIST) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// The place for a mount: a folder or an empty file of ours, or what already stands there.
fn place(root: &OwnedFd, at: &Path, folder: bool) -> io::Result<OwnedFd> {
    let (parent, name) = parent_of(root, at)?;
    if folder {
        make_folder(&parent, name)?;
    } else {
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
        match rustix::fs::openat(&parent, name, flags, Mode::RUSR) {
            Ok(_) | Err(Errno::EXIST) => {}
            Err(e) => return Err(e.into()),
        }
    }
    open_entry(&parent, name)
}

fn kind_of(fd: &OwnedFd) -> io::Result<FileType> {
    Ok(FileType::from_raw_mode(rustix::fs::fstat(fd)?.st_mode))
}

fn is_folder(fd: &OwnedFd) -> io::Result<bool> {
    Ok(kind_of(fd)? == FileType::Directory)
}

/// A copy of the mounts at `source`, detached, with `set` added to all of them.
fn copy_of(source: &OwnedFd, set: MountAttrFlags) -> io::Result<OwnedFd> {
    let tree = rustix::mount::open_tree(
        source,
        "",
        OpenTreeFlags::OPEN_TREE_CLONE
            | OpenTreeFlags::OPEN_TREE_CLOEXEC
            | OpenTreeFlags::AT_EMPTY_PATH
            | OpenTreeFlags::AT_RECURSIVE,
    )?;
    if !set.is_empty() {
        sys::mount_setattr(tree.as_fd(), set, true)?;
    }
    Ok(tree)
}

/// A copy of the mounts at `source`, with its attributes, attached at `at` below `root`.
fn bind(root: &OwnedFd, source: &OwnedFd, at: &Path, attributes: Attributes) -> io::Result<()> {
    let set = match attributes {
        Attributes::ReadOnly => safe() | MountAttrFlags::MOUNT_ATTR_RDONLY,
        Attributes::Writable => safe(),
        Attributes::Device => MountAttrFlags::MOUNT_ATTR_NOSUID,
    };
    let tree = copy_of(source, set)?;
    attach(&tree, &place(root, at, is_folder(source)?)?)
}

/// A read-only copy of `source` laid over what `to` holds.
fn cover(source: &OwnedFd, to: &OwnedFd) -> io::Result<()> {
    let tree = copy_of(source, safe() | MountAttrFlags::MOUNT_ATTR_RDONLY)?;
    attach(&tree, to)
}

/// A file and a folder without any mode bit.
struct Masks {
    file: OwnedFd,
    folder: OwnedFd,
}

impl Masks {
    fn new(root: &OwnedFd) -> io::Result<Masks> {
        let store = OsStr::new(MASKS);
        make_folder(root, store)?;
        let store = open_folder(root, store)?;
        let (file, folder) = (OsStr::new("file"), OsStr::new("folder"));
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
        drop(rustix::fs::openat(&store, file, flags, Mode::empty())?);
        rustix::fs::mkdirat(&store, folder, Mode::empty())?;
        Ok(Masks {
            file: open_entry(&store, file)?,
            folder: open_entry(&store, folder)?,
        })
    }

    /// Lays the mask of its type over what `to` holds.
    fn over(&self, to: &OwnedFd) -> io::Result<()> {
        let mask = match kind_of(to)? {
            FileType::Directory => &self.folder,
            FileType::RegularFile => &self.file,
            _ => return Err(io::Error::other("a place of another type")),
        };
        cover(mask, to)
    }
}

/// The identity of a file: device and number.
type Identity = (u64, u64);

/// Collects the identities of the denied things below `source`, so that a second name of one is
/// left out too, in this or in another rebuilt folder.
fn identities(
    source: &OwnedFd,
    tree: &BTreeMap<OsString, Tree>,
    into: &mut HashSet<Identity>,
) -> Result<(), Fail> {
    for (name, sub) in tree {
        match sub {
            Tree::Denied => {
                let stat =
                    rustix::fs::statat(source, name, AtFlags::SYMLINK_NOFOLLOW).at("mask")?;
                into.insert((stat.st_dev, stat.st_ino));
            }
            Tree::Folder(below) => {
                identities(&open_folder(source, name).at("mask")?, below, into)?;
            }
        }
    }
    Ok(())
}

/// Fills the folder `own` with what `source` holds, except the places of `tree` (tasks section
/// 3.3). `denied` leaves out second names inside the rebuilt folders; one that lies in the copy or in
/// an entry that is mounted whole is found by the daemon's walk alone. `mounts` counts the single
/// mounts.
fn fill(
    own: &OwnedFd,
    source: &OwnedFd,
    tree: &BTreeMap<OsString, Tree>,
    denied: &HashSet<Identity>,
    masks: &Masks,
    mounts: &mut u32,
) -> Result<(), Fail> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let listing = rustix::fs::openat(source, ".", flags, Mode::empty()).at("rebuild")?;
    let mut met = 0;
    for entry in Dir::read_from(&listing).at("rebuild")? {
        let entry = entry.at("rebuild")?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name == "." || name == ".." {
            continue;
        }
        match tree.get(name) {
            Some(Tree::Denied) => {
                let held = open_entry(source, name).at("mask")?;
                let folder = is_folder(&held).at("mask")?;
                let to = place(own, Path::new(name), folder).at("mask")?;
                masks.over(&to).at("mask")?;
                met += 1;
            }
            Some(Tree::Folder(below)) => {
                // Not a link: `open_folder` follows none.
                let from = open_folder(source, name).at("mask")?;
                make_folder(own, name).at("rebuild")?;
                let to = open_folder(own, name).at("rebuild")?;
                fill(&to, &from, below, denied, masks, mounts)?;
                met += 1;
            }
            None => {
                // What went away since it was listed is not there to be shown.
                let held = match open_entry(source, name) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    held => held.at("rebuild")?,
                };
                let stat = rustix::fs::fstat(&held).at("rebuild")?;
                if denied.contains(&(stat.st_dev, stat.st_ino)) {
                    continue;
                }
                match FileType::from_raw_mode(stat.st_mode) {
                    kind @ (FileType::Directory | FileType::RegularFile) => {
                        *mounts += 1;
                        if *mounts > SINGLE_MOUNTS_MAX {
                            return refuse("rebuild_limit");
                        }
                        let folder = kind == FileType::Directory;
                        let read_only = safe() | MountAttrFlags::MOUNT_ATTR_RDONLY;
                        let shown = copy_of(&held, read_only)
                            .and_then(|tree| attach(&tree, &place(own, Path::new(name), folder)?));
                        match shown {
                            // Removed by now: the kernel mounts no such thing.
                            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                            shown => shown.at("rebuild")?,
                        }
                    }
                    FileType::Symlink => {
                        // Of the held link itself, not of what has its name by now.
                        let to = rustix::fs::readlinkat(&held, "", Vec::new()).at("rebuild")?;
                        rustix::fs::symlinkat(to.as_c_str(), own, name).at("rebuild")?;
                    }
                    // Sockets, FIFOs and devices are left out.
                    _ => {}
                }
            }
        }
    }
    // A denied place that is gone by now is not masked: fail.
    if met != tree.len() {
        return refuse("mask");
    }
    Ok(())
}

/// Steps 7 to 9: the new root on an empty tmpfs, then nothing of the old one.
fn build_root(launch: &Launch, mounts: &[Mount]) -> Result<(), Fail> {
    rustix::mount::mount_change(
        "/",
        MountPropagationFlags::PRIVATE | MountPropagationFlags::REC,
    )
    .at("private")?;
    // Every source is held before the new root covers `/tmp`, so it can hide none.
    let mut sources = Vec::new();
    for mount in mounts {
        sources.push(match mount {
            Mount::Bind {
                step,
                source,
                follow,
                ..
            } => Some(open_source(source, *follow).at(step)?),
            Mount::Rebuild { at, .. } => Some(open_source(at, false).at("rebuild")?),
            _ => None,
        });
    }
    let writable_outside = match launch.dir.parent().and_then(Path::parent) {
        Some(data) if launch.faults.has(Faults::WRITABLE_OUTSIDE) => {
            Some((open_source(data, false).at("fault")?, data))
        }
        _ => None,
    };
    let root =
        new_filesystem("tmpfs", &[("size", ROOT_SIZE), ("mode", "0755")], safe()).at("new_root")?;
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let over = rustix::fs::openat(CWD, "/tmp", flags, Mode::empty()).at("new_root")?;
    attach(&root, &over).at("new_root")?;
    let masks = Masks::new(&root).at("mask")?;
    let mut single_mounts = 0;
    let mut denied = HashSet::new();
    for (mount, source) in mounts.iter().zip(&sources) {
        if let (Mount::Rebuild { tree, .. }, Some(source)) = (mount, source) {
            identities(source, tree, &mut denied)?;
        }
    }

    for (mount, source) in mounts.iter().zip(&sources) {
        match (mount, source) {
            (
                Mount::Bind {
                    step,
                    at,
                    attributes,
                    ..
                },
                Some(source),
            ) => bind(&root, source, at, *attributes).at(step)?,
            (Mount::Bind { step, .. }, None) => return refuse(step),
            (Mount::Rebuild { at, tree }, Some(source)) => {
                // A filesystem of its own, so that it is a mount that can be made read-only.
                let own = new_filesystem("tmpfs", &[("size", ROOT_SIZE), ("mode", "0755")], safe())
                    .at("rebuild")?;
                let to = place(&root, at, true).at("rebuild")?;
                attach(&own, &to).at("rebuild")?;
                fill(&own, source, tree, &denied, &masks, &mut single_mounts)?;
                sys::mount_setattr(own.as_fd(), MountAttrFlags::MOUNT_ATTR_RDONLY, false)
                    .at("rebuild")?;
            }
            (Mount::Rebuild { .. }, None) => return refuse("rebuild"),
            (Mount::Link { at, target }, _) => {
                let (parent, name) = parent_of(&root, at).at("link")?;
                rustix::fs::symlinkat(target, &parent, name).at("link")?;
            }
            (Mount::Tmp, _) => {
                let options = [("size", TMP_SIZE), ("mode", "1777")];
                let tmp = new_filesystem("tmpfs", &options, safe()).at("mount_tmp")?;
                let to = place(&root, Path::new("/tmp"), true).at("mount_tmp")?;
                attach(&tmp, &to).at("mount_tmp")?;
            }
            (Mount::Hold { at, create }, _) => {
                if *create {
                    place(&root, at, true).at("hold")?;
                }
                let folder = open_inside(&root, at).at("hold")?;
                let tree = copy_of(&folder, MountAttrFlags::empty()).at("hold")?;
                attach(&tree, &folder).at("hold")?;
            }
            (Mount::HomeFile { at }, _) => {
                place(&root, at, false).at("home_file")?;
                let file = open_inside(&root, at).at("home_file")?;
                cover(&file, &file).at("home_file")?;
            }
            (Mount::Mask { at, create }, _) => {
                if *create {
                    place(&root, at, true).at("mask")?;
                }
                let target = open_inside(&root, at).at("mask")?;
                masks.over(&target).at("mask")?;
            }
        }
    }
    if let Some((source, data)) = &writable_outside {
        bind(&root, source, data, Attributes::Writable).at("fault")?;
    }

    // A new `/proc`, while the old one is still visible: the kernel asks for that.
    let proc =
        new_filesystem("proc", &[], safe() | MountAttrFlags::MOUNT_ATTR_NOEXEC).at("mount_proc")?;
    let to = place(&root, Path::new("/proc"), true).at("mount_proc")?;
    attach(&proc, &to).at("mount_proc")?;

    rustix::process::fchdir(&root).at("pivot_root")?;
    rustix::process::pivot_root(".", ".").at("pivot_root")?;
    rustix::mount::unmount(".", UnmountFlags::DETACH).at("detach_old_root")?;
    rustix::process::chdir("/").at("detach_old_root")?;
    sys::mount_setattr(root.as_fd(), MountAttrFlags::MOUNT_ATTR_RDONLY, false)
        .at("root_read_only")?;
    rustix::process::chdir("/work/repo").at("chdir")?;
    Ok(())
}
