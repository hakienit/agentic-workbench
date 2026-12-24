//! What is mounted where (tasks sections 3.1 and 3.3), as pure functions: the facts about the host
//! come in through `host`, so they are tested on every system.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::deny::keep_upper;
use super::{Faults, Launch};

/// What stands at a path of the host; a link is not followed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Host {
    Folder,
    File,
    Link(PathBuf),
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attributes {
    /// Read-only, without set-user-id and devices.
    ReadOnly,
    Writable,
    /// A device node that must stay usable.
    Device,
}

/// The denied places below a `readOnly` entry, name by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tree {
    Denied,
    Folder(BTreeMap<OsString, Tree>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mount {
    /// `source` of the host, visible at `at` inside. Always with everything that is mounted below.
    Bind {
        /// The fixed name of the step.
        step: &'static str,
        source: PathBuf,
        at: PathBuf,
        attributes: Attributes,
        /// A system path may be a link; every other source is reached without one.
        follow: bool,
    },
    /// A link of the host, made anew.
    Link { at: PathBuf, target: PathBuf },
    /// The new `/tmp`.
    Tmp,
    /// A `readOnly` entry with denied places: a folder of our own that holds, one by one, everything
    /// that is there except the denied places.
    Rebuild {
        at: PathBuf,
        tree: BTreeMap<OsString, Tree>,
    },
    /// A folder inside bound onto itself, so that it cannot be renamed. `create`: make it first.
    Hold { at: PathBuf, create: bool },
    /// An empty read-only file of the home folder.
    HomeFile { at: PathBuf },
    /// A file or folder without any mode bit over `at`. `create`: a folder that may be missing.
    Mask { at: PathBuf, create: bool },
}

/// Those of `/etc` that are mounted, if they exist (08 section 6.1).
pub const ETC: [&str; 7] = [
    "/etc/ld.so.cache",
    "/etc/ssl/certs",
    "/etc/ca-certificates",
    "/etc/passwd",
    "/etc/group",
    "/etc/nsswitch.conf",
    "/etc/localtime",
];
pub const DEVICES: [&str; 3] = ["/dev/null", "/dev/zero", "/dev/urandom"];
const MERGED: [&str; 4] = ["/bin", "/sbin", "/lib", "/lib64"];
/// What exists inside for a reason of its own (tasks section 3.1). No `filesystem.readOnly` entry
/// may lie at, above or below one of these; admission reads the same list.
pub const RESERVED: [&str; 13] = [
    "/work", "/proc", "/dev", "/tmp", "/run", "/var/run", "/sys", "/usr", "/etc", "/bin", "/sbin",
    "/lib", "/lib64",
];
const COPY: &str = "/work/repo";
const HOME: &str = "/work/home";
/// Always masked: what was moved there is not for the agent (tasks section 3.1).
const MOVED_CONFIG: &str = "/work/repo-agent-config";

pub fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// Whether something is at the end of the links at `path`.
fn stands(path: &Path, host: &dyn Fn(&Path) -> Option<Host>) -> bool {
    let mut path = path.to_owned();
    // As many links as the kernel follows.
    for _ in 0..40 {
        match host(&path) {
            Some(Host::Link(target)) => {
                path = path.parent().unwrap_or(Path::new("/")).join(target);
            }
            found => return found.is_some(),
        }
    }
    false
}

/// `<data>` of the attempt directory `<data>/work/<attempt>`. It holds the identity of the node.
fn data_of(dir: &Path) -> Option<&Path> {
    let data = dir.parent().and_then(Path::parent);
    data.filter(|d| d.parent().is_some())
}

/// The mounts in the order in which they are made. The error is the name of a step.
pub fn plan(
    launch: &Launch,
    worker: &Path,
    host: &dyn Fn(&Path) -> Option<Host>,
) -> Result<Vec<Mount>, &'static str> {
    let bind = |step, source: &Path, at: &Path, attributes, follow| Mount::Bind {
        step,
        source: source.to_owned(),
        at: at.to_owned(),
        attributes,
        follow,
    };
    let same = |step, path: &Path, attributes, follow| bind(step, path, path, attributes, follow);
    let mut mounts = Vec::new();

    if host(Path::new("/usr")) != Some(Host::Folder) {
        return Err("mount_usr");
    }
    mounts.push(same(
        "mount_usr",
        Path::new("/usr"),
        Attributes::ReadOnly,
        false,
    ));
    for path in MERGED.map(Path::new) {
        match host(path) {
            Some(Host::Link(target)) => mounts.push(Mount::Link {
                at: path.to_owned(),
                target,
            }),
            Some(Host::Folder) => {
                mounts.push(same("mount_usr", path, Attributes::ReadOnly, false));
            }
            None => {}
            Some(_) => return Err("mount_usr"),
        }
    }
    for path in ETC.map(Path::new) {
        // A link to nothing is as good as missing.
        if stands(path, host) {
            mounts.push(same("mount_etc", path, Attributes::ReadOnly, true));
        }
    }
    for path in DEVICES.map(Path::new) {
        if host(path).is_none() {
            return Err("mount_dev");
        }
        mounts.push(same("mount_dev", path, Attributes::Device, true));
    }
    mounts.push(Mount::Tmp);
    if host(&launch.dir) != Some(Host::Folder) {
        return Err("mount_work");
    }
    mounts.push(bind(
        "mount_work",
        &launch.dir,
        Path::new("/work"),
        Attributes::Writable,
        false,
    ));
    let data = data_of(&launch.dir).ok_or("mount_work")?;

    let mut read_only: BTreeSet<PathBuf> = launch.read_only.iter().cloned().collect();
    keep_upper(&mut read_only);

    // Each denied place is in the copy or below a `readOnly` entry. A test fault leaves one out.
    let mut denied: BTreeSet<PathBuf> = launch
        .denied
        .iter()
        .skip(usize::from(launch.faults.has(Faults::DROP_DENY)))
        .cloned()
        .collect();
    keep_upper(&mut denied);
    let mut in_copy = Vec::new();
    let mut trees: BTreeMap<&Path, BTreeMap<OsString, Tree>> = BTreeMap::new();
    for place in &denied {
        let below = |root: &Path| place.starts_with(root) && place != root;
        if below(Path::new(COPY)) {
            in_copy.push(place.clone());
            continue;
        }
        let entry = read_only.iter().find(|e| below(e)).ok_or("mask")?;
        let rest = place.strip_prefix(entry).map_err(|_| "mask")?;
        let mut names: Vec<OsString> = rest.iter().map(OsString::from).collect();
        let last = names.pop().ok_or("mask")?;
        let mut tree = trees.entry(entry).or_default();
        for name in names {
            let next = tree
                .entry(name)
                .or_insert_with(|| Tree::Folder(BTreeMap::new()));
            // Nested places are gone, so nothing on the way is denied itself.
            let Tree::Folder(next) = next else {
                return Err("mask");
            };
            tree = next;
        }
        tree.insert(last, Tree::Denied);
    }

    for path in &read_only {
        let path = path.as_path();
        let reserved = RESERVED.iter().any(|r| overlaps(path, Path::new(r)));
        let found = host(path);
        if reserved || overlaps(path, data) || !matches!(found, Some(Host::Folder | Host::File)) {
            return Err("mount_read_only");
        }
        match trees.remove(path) {
            None => mounts.push(same("mount_read_only", path, Attributes::ReadOnly, false)),
            Some(tree) if found == Some(Host::Folder) => mounts.push(Mount::Rebuild {
                at: path.to_owned(),
                tree,
            }),
            Some(_) => return Err("mask"),
        }
    }

    let agent = launch
        .agent
        .as_ref()
        .map(|(_, p)| ("mount_agent", p.as_path()));
    for (step, program) in std::iter::once(("mount_worker", worker)).chain(agent) {
        let inside = ["/work", "/proc", "/dev"]
            .iter()
            .any(|r| program.starts_with(r));
        // A program that is bound over a denied place would open it again.
        let hidden = denied.iter().any(|d| program.starts_with(d));
        if inside || hidden || host(program) != Some(Host::File) {
            return Err(step);
        }
        mounts.push(same(step, program, Attributes::ReadOnly, false));
    }

    // The folders that hold a mount in `/work`, then the files of the home folder, then the masks.
    let mut held: BTreeMap<PathBuf, bool> = BTreeMap::new();
    let mut hold = |root: &str, place: &Path, create: bool| {
        for folder in place.ancestors().skip(1) {
            if folder.starts_with(root) {
                held.insert(folder.to_owned(), create);
            }
        }
    };
    for place in &in_copy {
        hold(COPY, place, false);
    }
    let home_files: Vec<PathBuf> = launch
        .home_files
        .iter()
        .map(|f| Path::new(HOME).join(f))
        .collect();
    for file in &home_files {
        hold(HOME, file, true);
    }
    // Sorted, so a folder comes before what it holds.
    mounts.extend(
        held.into_iter()
            .map(|(at, create)| Mount::Hold { at, create }),
    );
    mounts.extend(home_files.into_iter().map(|at| Mount::HomeFile { at }));
    mounts.push(Mount::Mask {
        at: MOVED_CONFIG.into(),
        create: true,
    });
    mounts.extend(
        in_copy
            .into_iter()
            .map(|at| Mount::Mask { at, create: false }),
    );
    Ok(mounts)
}

/// What Landlock allows below one path (tasks section 3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rights {
    /// Read and execute.
    Read,
    All,
    /// Read and write one device.
    Device,
    /// Read files and folders.
    Look,
}

/// The rules of the second layer: the same rights as the mounts.
pub fn rights(launch: &Launch, mounts: &[Mount]) -> Vec<(PathBuf, Rights)> {
    let mut rules: Vec<(PathBuf, Rights)> = vec![("/proc".into(), Rights::Look)];
    for mount in mounts {
        match mount {
            Mount::Bind { at, attributes, .. } => {
                let rights = match attributes {
                    Attributes::ReadOnly => Rights::Read,
                    Attributes::Writable => Rights::All,
                    Attributes::Device => Rights::Device,
                };
                rules.push((at.clone(), rights));
            }
            Mount::Rebuild { at, .. } => rules.push((at.clone(), Rights::Read)),
            Mount::Tmp => rules.push(("/tmp".into(), Rights::All)),
            Mount::Link { .. }
            | Mount::Hold { .. }
            | Mount::HomeFile { .. }
            | Mount::Mask { .. } => {}
        }
    }
    // The test fault mounts the data directory writable; the second layer must not hide that.
    if launch.faults.has(Faults::WRITABLE_OUTSIDE)
        && let Some(data) = data_of(&launch.dir)
    {
        rules.push((data.to_owned(), Rights::All));
    }
    rules
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORKER: &str = "/usr/local/bin/wb-worker";
    const AGENT: &str = "/opt/agent/cli";
    const DIR: &str = "/home/u/data/work/a-1";

    /// An Ubuntu host with a merged `/usr`.
    fn ubuntu(path: &Path) -> Option<Host> {
        let text = path.to_str().unwrap();
        match text {
            "/bin" => Some(Host::Link("usr/bin".into())),
            "/sbin" => Some(Host::Link("usr/sbin".into())),
            "/lib" => Some(Host::Link("usr/lib".into())),
            "/usr" | "/etc/ssl/certs" | DIR | "/srv/ref" | "/srv/ref/sub" | "/tmp/x" => {
                Some(Host::Folder)
            }
            "/etc/passwd" | "/usr/share/zoneinfo/UTC" | WORKER | AGENT | "/srv/file" => {
                Some(Host::File)
            }
            // A link to nothing, which is left out.
            "/etc/nsswitch.conf" => Some(Host::Link("../run/gone".into())),
            "/etc/localtime" => Some(Host::Link("/usr/share/zoneinfo/UTC".into())),
            "/srv/link" => Some(Host::Link("/etc".into())),
            "/srv/socket" => Some(Host::Other),
            t if DEVICES.contains(&t) => Some(Host::Other),
            _ => None,
        }
    }

    fn launch() -> Launch {
        Launch {
            dir: DIR.into(),
            agent: Some(("WB_ADAPTER_A_BINARY".into(), AGENT.into())),
            read_only: vec!["/srv/ref/sub".into(), "/srv/ref".into()],
            ..Launch::default()
        }
    }

    fn made(launch: &Launch) -> Vec<Mount> {
        plan(launch, Path::new(WORKER), &ubuntu).unwrap()
    }

    /// One line for each mount: its kind and where it shows up inside.
    fn lines(mounts: &[Mount]) -> Vec<String> {
        let at = |p: &Path| p.display().to_string();
        mounts
            .iter()
            .map(|m| match m {
                Mount::Bind { at: p, .. } => at(p),
                Mount::Link { at: p, .. } => format!("link {}", at(p)),
                Mount::Tmp => "tmp".to_owned(),
                Mount::Rebuild { at: p, .. } => format!("rebuild {}", at(p)),
                Mount::Hold { at: p, create } => format!("hold {} {create}", at(p)),
                Mount::HomeFile { at: p } => format!("home {}", at(p)),
                Mount::Mask { at: p, create } => format!("mask {} {create}", at(p)),
            })
            .collect()
    }

    #[test]
    fn the_plan_holds_exactly_the_list_in_its_order() {
        let mounts = made(&launch());
        // `/lib64`, `/etc/group` and others are not there and left out; the nested readOnly entry
        // is dropped; `/tmp` comes before everything that a host path below it could need.
        assert_eq!(
            lines(&mounts),
            [
                "/usr",
                "link /bin",
                "link /sbin",
                "link /lib",
                "/etc/ssl/certs",
                "/etc/passwd",
                "/etc/localtime",
                "/dev/null",
                "/dev/zero",
                "/dev/urandom",
                "tmp",
                "/work",
                "/srv/ref",
                WORKER,
                AGENT,
                "mask /work/repo-agent-config true",
            ]
        );
        for mount in &mounts {
            let Mount::Bind {
                at,
                attributes,
                follow,
                ..
            } = mount
            else {
                continue;
            };
            let expected = match at.to_str().unwrap() {
                "/work" => Attributes::Writable,
                p if p.starts_with("/dev/") => Attributes::Device,
                _ => Attributes::ReadOnly,
            };
            assert_eq!(*attributes, expected, "{at:?}");
            let system = at.starts_with("/etc") || at.starts_with("/dev");
            assert_eq!(*follow, system, "{at:?}");
        }
    }

    #[test]
    fn a_denied_place_gets_its_parents_held_and_then_its_mask() {
        let mut launch = launch();
        launch.denied = vec![
            "/work/repo/a/b/key".into(),
            "/srv/ref/x/secret".into(),
            "/work/repo/.env".into(),
            "/srv/ref/x/deeper/key".into(),
            // Held by the mask of its folder.
            "/work/repo/a/b/key/below".into(),
        ];
        launch.home_files = vec![".agent/settings.json".into()];
        let mounts = made(&launch);
        let lines = lines(&mounts);
        let from = lines.iter().position(|l| l == "rebuild /srv/ref").unwrap();
        assert_eq!(
            lines[from..],
            [
                "rebuild /srv/ref",
                WORKER,
                AGENT,
                "hold /work/home true",
                "hold /work/home/.agent true",
                "hold /work/repo false",
                "hold /work/repo/a false",
                "hold /work/repo/a/b false",
                "home /work/home/.agent/settings.json",
                "mask /work/repo-agent-config true",
                "mask /work/repo/.env false",
                "mask /work/repo/a/b/key false",
            ]
        );
        let folder = |names: Vec<(&str, Tree)>| {
            names
                .into_iter()
                .map(|(n, t)| (OsString::from(n), t))
                .collect::<BTreeMap<_, _>>()
        };
        let deeper = folder(vec![("key", Tree::Denied)]);
        let x = folder(vec![
            ("deeper", Tree::Folder(deeper)),
            ("secret", Tree::Denied),
        ]);
        let tree = folder(vec![("x", Tree::Folder(x))]);
        let rebuilt = Mount::Rebuild {
            at: "/srv/ref".into(),
            tree,
        };
        assert_eq!(mounts[from], rebuilt);

        // The fault leaves exactly one place without its mask, and only the test build has it.
        launch.faults = Faults::DROP_DENY;
        launch.denied = vec!["/work/repo/.env".into()];
        let lines = self::lines(&made(&launch));
        let masked = lines.iter().any(|l| l.contains(".env"));
        assert_eq!(masked, !cfg!(feature = "failpoints"), "{lines:?}");
    }

    #[test]
    fn a_denied_place_that_cannot_be_masked_stops_the_plan() {
        for place in [
            "/work/repo",
            "/work/home/x",
            "/srv/ref",
            "/srv/other/x",
            "/etc/shadow",
        ] {
            let mut bad = launch();
            bad.denied = vec![place.into()];
            let got = plan(&bad, Path::new(WORKER), &ubuntu);
            assert_eq!(got, Err("mask"), "{place}");
        }
        let mut bad = launch();
        bad.read_only = vec!["/srv/file".into()];
        bad.denied = vec!["/srv/file/x".into()];
        assert_eq!(plan(&bad, Path::new(WORKER), &ubuntu), Err("mask"));
        // A program at or below a denied place would open it again.
        let mut bad = launch();
        bad.agent.as_mut().unwrap().1 = "/srv/ref/cli".into();
        bad.denied = vec!["/srv/ref/cli".into()];
        let cli =
            |p: &Path| ubuntu(p).or_else(|| (p == Path::new("/srv/ref/cli")).then_some(Host::File));
        assert_eq!(plan(&bad, Path::new(WORKER), &cli), Err("mount_agent"));
    }

    #[test]
    fn landlock_allows_what_the_mounts_allow() {
        let mut launch = launch();
        launch.denied = vec!["/srv/ref/secret".into()];
        let mounts = made(&launch);
        let rules = rights(&launch, &mounts);
        let of = |path: &str| {
            let found = rules.iter().find(|(p, _)| p == Path::new(path));
            found.map(|(_, r)| *r)
        };
        for (path, expected) in [
            ("/usr", Some(Rights::Read)),
            ("/srv/ref", Some(Rights::Read)),
            (WORKER, Some(Rights::Read)),
            ("/work", Some(Rights::All)),
            ("/tmp", Some(Rights::All)),
            ("/dev/null", Some(Rights::Device)),
            ("/proc", Some(Rights::Look)),
            ("/dev", None),
            ("/etc", None),
            ("/", None),
            ("/home/u/data", None),
        ] {
            assert_eq!(of(path), expected, "{path}");
        }
        launch.faults = Faults::WRITABLE_OUTSIDE;
        let rules = rights(&launch, &mounts);
        let outside = rules.contains(&("/home/u/data".into(), Rights::All));
        assert_eq!(outside, cfg!(feature = "failpoints"));
    }

    #[test]
    fn a_missing_mandatory_source_stops_the_plan() {
        for (gone, step) in [
            ("/usr", "mount_usr"),
            ("/dev/null", "mount_dev"),
            (DIR, "mount_work"),
            ("/srv/ref", "mount_read_only"),
            (WORKER, "mount_worker"),
            (AGENT, "mount_agent"),
        ] {
            let host = |p: &Path| ubuntu(p).filter(|_| p != Path::new(gone));
            assert_eq!(
                plan(&launch(), Path::new(WORKER), &host),
                Err(step),
                "{gone}"
            );
        }
        // A link where a folder or a file is expected.
        let mut bad = launch();
        bad.dir = "/srv/link".into();
        let worker = Path::new(WORKER);
        assert_eq!(plan(&bad, worker, &ubuntu), Err("mount_work"));
    }

    #[test]
    fn a_read_only_entry_that_would_open_too_much_is_refused() {
        for path in [
            "/work",
            "/work/x",
            "/proc",
            "/dev/shm",
            "/tmp/x",
            "/run",
            "/var",
            "/sys",
            "/usr/lib",
            "/etc",
            "/home",
            "/home/u/data",
            "/home/u/data/work",
            "/srv/link",
            "/srv/socket",
            "/srv/none",
        ] {
            let mut bad = launch();
            bad.read_only = vec![path.into()];
            // Whatever is unknown is a folder, so that the rules refuse and not a missing source.
            let host = |p: &Path| {
                ubuntu(p).or_else(|| (p != Path::new("/srv/none")).then_some(Host::Folder))
            };
            let worker = Path::new(WORKER);
            assert_eq!(plan(&bad, worker, &host), Err("mount_read_only"), "{path}");
        }
        let mut bad = launch();
        bad.agent.as_mut().unwrap().1 = "/work/repo/cli".into();
        let cli = |p: &Path| {
            ubuntu(p).or_else(|| (p == Path::new("/work/repo/cli")).then_some(Host::File))
        };
        assert_eq!(plan(&bad, Path::new(WORKER), &cli), Err("mount_agent"));
    }
}
