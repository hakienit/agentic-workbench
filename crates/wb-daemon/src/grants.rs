//! The consent of the user for a project (docs/specs/WB-010-tasks-c.md section 4). Built in C-06.
//!
//! What the integration (C-10) calls:
//!
//! - `check(data, env, project, snapshot, repo)` at every admission, after the profile and the
//!   adapter and before the limits. `Err` names the field for the log line: `consent_missing`.
//!   `Ok(Some(source))` for the `process` profile: copy from `source.open()`, which refuses a
//!   folder that is not the one that was compared.
//! - `granted(data)`: the projects of the capability report.
//! - `problem(data, env)`: why every offer is refused, for the log at the start and for `status`.
//! - `command(data, env, project, path)`: `wb-daemon grant`, for `main`.
//!
//! The file is read each time, so a revocation holds for the next offer without a signal.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, BufRead as _, IsTerminal as _, Read as _, Write as _};
use std::os::fd::OwnedFd;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use rustix::fs::{Mode, OFlags};
use time::OffsetDateTime;
use uuid::Uuid;
use wb_domain::policy::{PolicySnapshot, Timestamp};
use wb_domain::values::IsolationProfile;

use crate::identity::{self, OWN_FILE_MAX as FILE_MAX};
use crate::supervisor::deny;
use crate::{Failure, config};

const NAME: &str = "grants.toml";
const LOCK: &str = "grants.lock";
/// The report of the capability `consent/projects` names them all in at most 4 KiB.
const PROJECTS_MAX: usize = 100;
/// The one scope of P0 (04 section 16): the folder is copied, and shell and network are what the
/// policy of the execution says, inside the sandbox. A narrower scope needs a new value.
const SCOPE: &str = "policy";

type Env<'a> = &'a dyn Fn(&str) -> Option<OsString>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    /// The resolved path at the time of the consent.
    pub path: PathBuf,
    pub granted_at: Timestamp,
    /// The user of the operating system who said `yes`.
    pub user: u32,
}

pub type Grants = BTreeMap<Uuid, Grant>;

/// The repository folder that was compared with the grant. It is held, so that its inode cannot be
/// used again for another folder.
#[derive(Debug)]
pub struct Source {
    pub path: PathBuf,
    held: OwnedFd,
}

impl Source {
    /// Opens the folder first and asks the descriptor where it is, so that what is compared is what
    /// is held, also when a folder on the way is swapped for a link meanwhile.
    fn take(path: &Path) -> io::Result<Source> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        Source::of(rustix::fs::open(path, flags, Mode::empty())?)
    }

    fn of(held: OwnedFd) -> io::Result<Source> {
        let path = path_of(&held)?;
        let source = Source { path, held };
        // The path leads back to this folder: it is not deleted, for one.
        source.open()?;
        Ok(source)
    }

    /// The folder, for the copy; refused if another one stands at the path by now.
    pub fn open(&self) -> io::Result<OwnedFd> {
        let now = open_folder(&self.path)?;
        let (held, found) = (rustix::fs::fstat(&self.held)?, rustix::fs::fstat(&now)?);
        if (held.st_dev, held.st_ino) != (found.st_dev, found.st_ino) {
            return Err(io::Error::other("the repository folder was replaced"));
        }
        Ok(now)
    }
}

/// Where an open folder is, without a link on the way.
#[cfg(target_os = "linux")]
pub fn path_of(folder: &OwnedFd) -> io::Result<PathBuf> {
    use std::os::fd::AsRawFd as _;
    fs::read_link(format!("/proc/self/fd/{}", folder.as_raw_fd()))
}

#[cfg(not(target_os = "linux"))]
pub fn path_of(folder: &OwnedFd) -> io::Result<PathBuf> {
    use std::os::unix::ffi::OsStringExt as _;
    let path = rustix::fs::getpath(folder)?.into_bytes();
    Ok(OsString::from_vec(path).into())
}

fn open_folder(path: &Path) -> io::Result<OwnedFd> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(rustix::fs::open(path, flags, Mode::empty())?)
}

/// The admission step. A bad file grants nothing and gets one log line.
pub fn check(
    data: &Path,
    env: Env,
    project: Uuid,
    snapshot: &PolicySnapshot,
    repo: Option<&Path>,
    // The socket that this run uses, whatever `daemon.toml` says by now.
    socket: Option<&Path>,
) -> Result<Option<Source>, &'static str> {
    // Without a home folder the list cannot be made: nothing passes.
    let mut blocked = blocked(data, env).ok_or("HOME")?;
    if let Some(socket) = socket {
        blocked.extend(fs::canonicalize(socket));
        blocked.push(socket.to_owned());
    }
    let grants = read(data).unwrap_or_else(|why| {
        warn(&format!("no grant is valid: {why}"));
        Grants::new()
    });
    consent(&grants, &blocked, project, snapshot, repo)
}

/// The projects with a valid grant, sorted, at most `PROJECTS_MAX` of them. The report asks each
/// minute, so what is wrong with the file is logged when it changes.
pub fn granted(data: &Path) -> Vec<Uuid> {
    static SAID: Mutex<Option<String>> = Mutex::new(None);
    let (ids, wrong) = reported(read(data));
    let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(line) = news(&mut said, wrong.as_ref()) {
        warn(line);
    }
    ids
}

/// The ids of the report, and the log line that the file calls for.
fn reported(read: Result<Grants, String>) -> (Vec<Uuid>, Option<String>) {
    match read {
        Err(why) => (Vec::new(), Some(format!("no grant is valid: {why}"))),
        Ok(grants) => {
            let more = (grants.len() > PROJECTS_MAX)
                .then(|| format!("{NAME}: more than 100 projects, the first 100 are reported"));
            (grants.into_keys().take(PROJECTS_MAX).collect(), more)
        }
    }
}

/// `now`, if it is not what `said` holds; `said` holds `now` afterwards.
fn news<'a>(said: &mut Option<String>, now: Option<&'a String>) -> Option<&'a String> {
    if said.as_ref() == now {
        return None;
    }
    *said = now.cloned();
    now
}

fn warn(line: &str) {
    let _ = writeln!(io::stderr(), "wb-daemon: warning: {line}");
}

/// Why every offer of the `process` profile is refused, if it is so for a reason of this node.
pub fn problem(data: &Path, env: Env) -> Option<String> {
    if blocked(data, env).is_none() {
        return Some("HOME is not set to an absolute path: no execution is admitted".to_owned());
    }
    read(data)
        .err()
        .map(|why| format!("no grant is valid: {why}"))
}

/// Section 4, checks 1 and 2.
fn consent(
    grants: &Grants,
    blocked: &[PathBuf],
    project: Uuid,
    snapshot: &PolicySnapshot,
    repo: Option<&Path>,
) -> Result<Option<Source>, &'static str> {
    // Before any entry of the lists is resolved.
    deny::bounds(&snapshot.filesystem)?;
    let read_only = &snapshot.filesystem.read_only;
    // Every profile. `deny` opens nothing, so it is not looked at.
    if read_only.iter().any(|p| opens(Path::new(p), blocked)) {
        return Err("filesystem.readOnly");
    }
    let source = repo.and_then(|repo| Source::take(repo).ok());
    let held = source.as_ref().map(|source| source.path.as_path());
    if repo.is_some_and(|repo| repo_opens(repo, held, blocked)) {
        return Err("workspace.repoPath");
    }
    // A local path needs the consent in every profile (WB-010 part D, 1.4). Without one (a clone,
    // M4) only `process` asks.
    if repo.is_none() && snapshot.isolation != IsolationProfile::Process {
        return Ok(None);
    }
    let grant = grants.get(&project).ok_or("grant")?;
    let source = source
        .filter(|source| source.path.starts_with(&grant.path))
        .ok_or("workspace.repoPath")?;
    // Shell and network rules are all within the one scope of P0.
    let inside = |p: &String| resolved(Path::new(p)).starts_with(&grant.path);
    // Of `process`: a container refuses each `readOnly` entry at admission, with its own reason.
    if snapshot.isolation == IsolationProfile::Process && !read_only.iter().all(inside) {
        return Err("filesystem.readOnly");
    }
    Ok(Some(source))
}

/// The repository by the name it was given, and by where the folder that was opened is: the name
/// may lead elsewhere by now.
fn repo_opens(name: &Path, held: Option<&Path>, blocked: &[PathBuf]) -> bool {
    opens(name, blocked) || held.is_some_and(|held| opens(held, blocked))
}

/// The path itself where nothing can be resolved.
fn resolved(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

/// The always-blocked list of 04 section 8.2, each entry as it is written and as it resolves.
/// `None` without an absolute `HOME`.
fn blocked(data: &Path, env: Env) -> Option<Vec<PathBuf>> {
    let folder = |name| env(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let home = folder("HOME")?;
    let mut list = vec![data.to_owned()];
    list.extend(
        [
            ".ssh",
            ".aws",
            ".config/gcloud",
            ".kube",
            ".docker",
            "Library/Keychains",
        ]
        .map(|name| home.join(name)),
    );
    list.extend(
        [
            "/run/user",
            "/run/docker.sock",
            "/var/run/docker.sock",
            "/run/podman/podman.sock",
            "/var/run/podman/podman.sock",
        ]
        .map(PathBuf::from),
    );
    // Also the rootless socket of Podman, which is below it.
    list.extend(folder("XDG_RUNTIME_DIR"));
    // The socket of the runtime of `daemon.toml`: who writes there runs what it likes.
    list.extend(config::container(data).map(|c| c.path));
    let also: Vec<PathBuf> = list
        .iter()
        .filter_map(|p| fs::canonicalize(p).ok())
        .collect();
    list.extend(also);
    Some(list)
}

/// At, below or above an entry of the list.
pub fn opens(path: &Path, blocked: &[PathBuf]) -> bool {
    // Where `..` or a relative path leads is not what the names say.
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return true;
    }
    let real = resolved(path);
    blocked
        .iter()
        .any(|entry| overlaps(path, entry) || overlaps(&real, entry))
}

/// By name, without regard to case (more is refused, never less), or because one of the two is the
/// same folder as an ancestor of the other: another spelling, a firmlink or a mount.
fn overlaps(a: &Path, b: &Path) -> bool {
    below(a, b) || below(b, a) || holds(a, b) || holds(b, a)
}

fn below(path: &Path, top: &Path) -> bool {
    let mut names = path.components();
    top.components().all(|t| {
        names
            .next()
            .is_some_and(|n| n.as_os_str().eq_ignore_ascii_case(t.as_os_str()))
    })
}

/// `inner` or one of its ancestors is `folder`.
fn holds(folder: &Path, inner: &Path) -> bool {
    let id = |p: &Path| fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
    let Some(wanted) = id(folder) else {
        return false;
    };
    inner.ancestors().any(|at| id(at) == Some(wanted))
}

/// A path that can stand in the file and on a terminal as it is: no quote or backslash, and nothing
/// that moves or hides text.
fn plain(path: &Path) -> Option<&str> {
    path.to_str().filter(|text| {
        !text.chars().any(|c| {
            c.is_control()
                || matches!(c, '"' | '\\' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
        })
    })
}

/// The grants of the file; without a file, none. `Err`: why no grant is valid.
pub fn read(data: &Path) -> Result<Grants, String> {
    let own = identity::read_own(&data.join(NAME), false);
    let text = own.map_err(|why| format!("{NAME}: {why}"))?;
    parse(text.as_deref().unwrap_or_default())
        .map_err(|line| format!("{NAME} line {line}: not understood or incomplete"))
}

/// One section of the file, while it is read.
#[derive(Default)]
struct Section {
    line: usize,
    project: Uuid,
    path: Option<PathBuf>,
    granted_at: Option<Timestamp>,
    user: Option<u32>,
    scope: bool,
}

fn close(grants: &mut Grants, section: Option<Section>) -> Result<(), usize> {
    let Some(s) = section else { return Ok(()) };
    let (Some(path), Some(granted_at), Some(user), true) = (s.path, s.granted_at, s.user, s.scope)
    else {
        return Err(s.line);
    };
    let grant = Grant {
        path,
        granted_at,
        user,
    };
    match grants.insert(s.project, grant) {
        None => Ok(()),
        Some(_) => Err(s.line),
    }
}

/// `"text"` without escapes.
fn quoted(value: &str) -> Option<&str> {
    value
        .strip_prefix('"')?
        .strip_suffix('"')
        .filter(|text| !text.contains(['"', '\\']))
}

/// The hyphenated form only.
pub fn project_id(text: &str) -> Option<Uuid> {
    Uuid::try_parse(text).ok().filter(|_| text.len() == 36)
}

/// As strict as `daemon.toml`: comments, empty lines, `[project.<id>]` and its four keys, each
/// once. `Err`: the number of the first line that is refused.
fn parse(text: &str) -> Result<Grants, usize> {
    let mut grants = Grants::new();
    let mut open: Option<Section> = None;
    for (line, number) in text.lines().zip(1..) {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(header) = line.strip_prefix("[project.") {
            close(&mut grants, open.take())?;
            open = Some(Section {
                line: number,
                project: header
                    .strip_suffix(']')
                    .and_then(project_id)
                    .ok_or(number)?,
                ..Section::default()
            });
            continue;
        }
        let (key, value) = line.split_once('=').ok_or(number)?;
        let value = value.trim();
        let s = open.as_mut().ok_or(number)?;
        match key.trim() {
            "path" if s.path.is_none() => {
                let path = quoted(value).map(PathBuf::from).filter(|p| {
                    plain(p).is_some()
                        && p.is_absolute()
                        && !p.components().any(|c| c == Component::ParentDir)
                });
                s.path = Some(path.ok_or(number)?);
            }
            "granted_at" if s.granted_at.is_none() => {
                let at = quoted(value).and_then(|v| Timestamp::parse(v).ok());
                s.granted_at = Some(at.ok_or(number)?);
            }
            "user" if s.user.is_none() => {
                let user = Some(value)
                    .filter(|v| v.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|v| v.parse().ok());
                s.user = Some(user.ok_or(number)?);
            }
            "scope" if !s.scope && quoted(value) == Some(SCOPE) => s.scope = true,
            _ => return Err(number),
        }
    }
    close(&mut grants, open)?;
    Ok(grants)
}

fn render(grants: &Grants) -> Option<String> {
    let mut text = String::from(
        "# Written by `wb-daemon grant`. A line that is not understood voids every grant.\n",
    );
    for (project, grant) in grants {
        let _ = write!(
            text,
            "\n[project.{project}]\npath = \"{}\"\ngranted_at = \"{}\"\nuser = {}\nscope = \"{SCOPE}\"\n",
            plain(&grant.path)?,
            grant.granted_at,
            grant.user
        );
    }
    Some(text)
}

/// Reads, changes and replaces the file in one rename, under a lock of its own: a `grant` must not
/// bring back what a `--revoke` at the same moment removed.
fn change(data: &Path, edit: impl FnOnce(&mut Grants) -> bool) -> Result<bool, Failure> {
    let failed = |why: String| Failure::Failed(format!("{}: {why}", data.display()));
    let _lock =
        identity::wait_lock(data, LOCK).map_err(|e| failed(format!("cannot lock {LOCK}: {e}")))?;
    let mut grants = read(data).map_err(failed)?;
    if !edit(&mut grants) {
        return Ok(false);
    }
    let text = render(&grants)
        .filter(|text| text.len() <= FILE_MAX)
        .ok_or_else(|| {
            failed(format!(
                "{NAME} would grow past 64 KiB: revoke a project first"
            ))
        })?;
    identity::write_file(data, NAME, text.as_bytes())
        .map_err(|e| failed(format!("cannot write {NAME}: {e}")))?;
    Ok(true)
}

/// What `grant` talks to.
pub trait Terminal {
    /// Both stdin and stdout are a terminal.
    fn present(&self) -> bool;
    /// Shows `text` and reads one line.
    fn ask(&mut self, text: &str) -> io::Result<String>;
}

struct Console;

impl Terminal for Console {
    fn present(&self) -> bool {
        io::stdin().is_terminal() && io::stdout().is_terminal()
    }

    fn ask(&mut self, text: &str) -> io::Result<String> {
        let mut out = io::stdout();
        out.write_all(text.as_bytes())?;
        out.flush()?;
        let mut line = String::new();
        // Longer than `yes` is not `yes`.
        io::stdin().lock().take(16).read_line(&mut line)?;
        Ok(line)
    }
}

/// `wb-daemon grant`; without a `path`, `--revoke`.
pub fn command(
    data: &Path,
    env: Env,
    project: Uuid,
    path: Option<&Path>,
) -> Result<String, Failure> {
    run(data, env, project, path, &mut Console)
}

fn run(
    data: &Path,
    env: Env,
    project: Uuid,
    path: Option<&Path>,
    terminal: &mut dyn Terminal,
) -> Result<String, Failure> {
    // Before anything else: without a terminal `grant` is exit 2, whatever else is wrong.
    if path.is_some() && !terminal.present() {
        return Err(Failure::Usage(Some(
            "grant needs a terminal on stdin and stdout",
        )));
    }
    let euid = rustix::process::geteuid().as_raw();
    identity::check_dir(data, euid)?;
    if !data.is_dir() {
        return Err(Failure::Failed(format!(
            "{}: no data directory: run wb-daemon enroll first",
            data.display()
        )));
    }
    // Rights are only taken away: no terminal is needed.
    let Some(folder) = path else {
        let found = change(data, |grants| grants.remove(&project).is_some())?;
        return Ok(match found {
            true => {
                format!("revoked the grant of project {project}. Executions that run now go on.\n")
            }
            false => format!("project {project} has no grant\n"),
        });
    };
    let failed = |why: &str| Failure::Failed(format!("grant: {why}"));
    if !folder.is_absolute() {
        return Err(failed("--path must be an absolute path"));
    }
    let blocked = blocked(data, env).ok_or_else(|| failed("HOME is not set"))?;
    // Resolved as at admission, so that both say the same path.
    let path = Source::take(folder)
        .map_err(|_| failed("--path is no folder that can be read"))?
        .path;
    if opens(folder, &blocked) || opens(&path, &blocked) {
        return Err(failed(
            "this folder is, holds or lies in one that the daemon never opens",
        ));
    }
    let shown = plain(&path).ok_or_else(|| {
        failed("the path has characters that cannot be shown: quote, backslash or control")
    })?;
    let answer = terminal
        .ask(&format!(
            "Project: {project}\n\
             Folder:  {shown}\n\
             Scope:   the daemon copies this folder into a workspace. The agent runs shell and\n\
             \x20        network as the policy of each execution allows, inside the sandbox.\n\n\
             Warning: the agent can read everything that is copied. Files that git ignores are left out,\n\
             as far as this machine can tell; deploy/README.md lists the gaps. Copied are all other files,\n\
             also a .env that no ignore rule matches, and the .git folder with its history and stashes.\n\
             Settings, remotes and logs of git are left out; a token in a commit or a stash is not.\n\
             A folder that a policy adds as read-only is shown whole, ignored files included.\n\n\
             Type yes to grant: "
        ))
        .map_err(|_| failed("the answer cannot be read"))?;
    if answer.strip_suffix('\n').unwrap_or(&answer) != "yes" {
        return Err(failed("not granted: the answer was not yes"));
    }
    let grant = Grant {
        path: path.clone(),
        granted_at: Timestamp::new(OffsetDateTime::now_utc())
            .map_err(|_| failed("the clock of this machine is wrong"))?,
        user: euid,
    };
    let added = change(data, |grants| {
        let room = grants.len() < PROJECTS_MAX || grants.contains_key(&project);
        if room {
            grants.insert(project, grant);
        }
        room
    })?;
    if !added {
        return Err(failed(
            "100 projects are granted already: revoke one of them first",
        ));
    }
    Ok(format!(
        "granted project {project}. A running daemon reports it within a minute.\n"
    ))
}

#[cfg(test)]
mod tests {
    use std::fs::Permissions;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use serde_json::json;

    use super::*;
    use crate::identity::testing::TempDir;

    const PROJECT: &str = "01900000-0000-7000-8000-000000000001";
    const OTHER: &str = "01900000-0000-7000-8000-000000000002";

    fn project() -> Uuid {
        project_id(PROJECT).unwrap()
    }

    fn snapshot(isolation: &str, read_only: &[&Path], deny: &[&Path]) -> PolicySnapshot {
        let document = json!({
            "schemaVersion": 1,
            "id": OTHER,
            "agentExecutionId": OTHER,
            "createdAt": "2026-12-24T00:00:00.000000Z",
            "hash": format!("sha256:{}", "0".repeat(64)),
            "sources": [{"scope": "org", "id": OTHER, "version": 1}],
            "submitterUserId": OTHER,
            "isolation": isolation,
            "credential": {"mode": "cli-login", "provider": "anthropic"},
            "filesystem": {"workspace": "rw", "readOnly": read_only, "deny": deny,
                "repoAgentConfig": "ignore"},
            "network": {"allow": [{"host": "a.example", "ports": [443]}], "allowIpLiterals": false,
                "allowPrivateRanges": false, "allowPlainHttp": false},
            "shell": {"mode": "deny", "allow": [], "approvalTimeoutSeconds": 900},
            "tools": {"allow": [], "deny": [], "mcpServers": []},
            "secrets": [],
            "subagents": {"allowed": true, "maxDepth": 1},
            "limits": {
                "wallClockSeconds": 60, "toolCallTimeoutSeconds": 30, "memoryMb": 4096,
                "maxProcesses": 256, "cpuCores": 2, "maxFileBytes": 1048576,
                "maxEventBytes": 1048576, "maxEvents": 100, "maxArtifactBytes": 1048576,
                "maxPolicyDenials": 20
            }
        });
        PolicySnapshot::from_json(document.to_string().as_bytes()).unwrap()
    }

    /// A data directory and a home folder with a project in it, all resolved.
    struct Machine {
        data: PathBuf,
        home: PathBuf,
        repo: PathBuf,
        _tmp: TempDir,
    }

    impl Machine {
        fn new() -> Machine {
            let tmp = TempDir::new();
            let top = fs::canonicalize(tmp.path()).unwrap();
            let folder = |name: &str| {
                let path = top.join(name);
                fs::create_dir_all(&path).unwrap();
                path
            };
            let data = folder("data");
            let home = folder("home");
            let repo = folder("home/work/repo");
            fs::set_permissions(&data, Permissions::from_mode(0o700)).unwrap();
            Machine {
                data,
                home,
                repo,
                _tmp: tmp,
            }
        }

        fn env(&self) -> impl Fn(&str) -> Option<OsString> + use<> {
            let home = self.home.clone();
            move |name| (name == "HOME").then(|| home.clone().into_os_string())
        }

        /// `path` `None`: revoke. `answer` `None`: no terminal.
        fn run(
            &self,
            project: &str,
            path: Option<&Path>,
            answer: Option<&str>,
        ) -> (Result<String, Failure>, Fake) {
            let mut terminal = Fake {
                answer: answer.map(str::to_owned),
                asked: Vec::new(),
            };
            let project = project_id(project).unwrap();
            let result = run(&self.data, &self.env(), project, path, &mut terminal);
            (result, terminal)
        }

        fn grant(&self, project: &str, path: &Path, answer: &str) -> Result<String, Failure> {
            self.run(project, Some(path), Some(answer)).0
        }

        fn file(&self) -> Option<String> {
            fs::read_to_string(self.data.join(NAME)).ok()
        }

        fn check(&self, snapshot: &PolicySnapshot, repo: Option<&Path>) -> Option<&'static str> {
            check(&self.data, &self.env(), project(), snapshot, repo, None).err()
        }
    }

    /// `None`: no terminal.
    struct Fake {
        answer: Option<String>,
        asked: Vec<String>,
    }

    impl Terminal for Fake {
        fn present(&self) -> bool {
            self.answer.is_some()
        }

        fn ask(&mut self, text: &str) -> io::Result<String> {
            self.asked.push(text.to_owned());
            Ok(self.answer.clone().unwrap_or_default())
        }
    }

    fn why<T: std::fmt::Debug>(result: Result<T, Failure>) -> String {
        match result {
            Err(Failure::Failed(why)) => why,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn yes_at_a_terminal_writes_the_resolved_path_with_mode_0600() {
        let m = Machine::new();
        let link = m.home.join("link");
        symlink(&m.repo, &link).unwrap();
        let (result, terminal) = m.run(PROJECT, Some(&link), Some("yes\n"));
        assert!(
            result
                .unwrap()
                .starts_with(&format!("granted project {PROJECT}"))
        );
        let asked = &terminal.asked[0];
        // The warning as the design has it (WB-010 tasks-ignored-files, section 6, with I-04).
        let warning = concat!(
            "Warning: the agent can read everything that is copied. Files that git ignores are left out,\n",
            "as far as this machine can tell; deploy/README.md lists the gaps. Copied are all other files,\n",
            "also a .env that no ignore rule matches, and the .git folder with its history and stashes.\n",
            "Settings, remotes and logs of git are left out; a token in a commit or a stash is not.\n",
            "A folder that a policy adds as read-only is shown whole, ignored files included.\n",
        );
        for part in [PROJECT, m.repo.to_str().unwrap(), warning, "Type yes"] {
            assert!(asked.contains(part), "{part}: {asked}");
        }
        let mode = fs::metadata(m.data.join(NAME))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o7777, 0o600);
        let grants = read(&m.data).unwrap();
        assert_eq!(grants[&project()].path, m.repo);
        assert_eq!(grants[&project()].user, rustix::process::geteuid().as_raw());
        assert_eq!(granted(&m.data), [project()]);
    }

    #[test]
    fn nothing_but_yes_grants_and_without_a_terminal_nothing_is_asked() {
        let m = Machine::new();
        for answer in ["", "\n", "y\n", "YES\n", "yes please\n", " yes\n", "yes \n"] {
            let why = why(m.grant(PROJECT, &m.repo, answer));
            assert!(why.contains("not yes"), "{answer:?}: {why}");
        }
        let (result, terminal) = m.run(PROJECT, Some(&m.repo), None);
        assert!(matches!(result, Err(Failure::Usage(Some(_)))), "{result:?}");
        assert!(terminal.asked.is_empty());
        assert_eq!(m.file(), None);
        // Also before the data directory is looked at.
        fs::remove_dir(&m.data).unwrap();
        let (result, _) = m.run(PROJECT, Some(&m.repo), None);
        assert!(matches!(result, Err(Failure::Usage(Some(_)))), "{result:?}");
    }

    #[test]
    fn a_folder_that_is_never_opened_is_not_granted() {
        let m = Machine::new();
        let ssh = m.home.join(".ssh");
        fs::create_dir_all(ssh.join("sub")).unwrap();
        let linked = m.home.join("innocent");
        symlink(&ssh, &linked).unwrap();
        for folder in [
            ssh.clone(),
            ssh.join("sub"),
            m.home.clone(),
            m.data.clone(),
            linked,
            PathBuf::from("/"),
        ] {
            let why = why(m.grant(PROJECT, &folder, "yes\n"));
            assert!(why.contains("never opens"), "{}: {why}", folder.display());
        }
        for folder in [PathBuf::from("work/repo"), m.home.join("missing")] {
            why(m.grant(PROJECT, &folder, "yes\n"));
        }
        // A name that would rewrite what the terminal shows.
        let odd = m.home.join("work/a\u{1b}[2Kb");
        fs::create_dir(&odd).unwrap();
        assert!(why(m.grant(PROJECT, &odd, "yes\n")).contains("cannot be shown"));
        assert_eq!(m.file(), None);
    }

    #[test]
    fn revoke_needs_no_terminal_and_takes_one_project_away() {
        let m = Machine::new();
        m.grant(PROJECT, &m.repo, "yes\n").unwrap();
        m.grant(OTHER, &m.repo, "yes\n").unwrap();
        let (result, terminal) = m.run(PROJECT, None, None);
        assert!(result.unwrap().starts_with("revoked"));
        assert!(terminal.asked.is_empty());
        assert_eq!(granted(&m.data), [project_id(OTHER).unwrap()]);
        let before = m.file();
        let (result, _) = m.run(PROJECT, None, None);
        assert!(result.unwrap().contains("has no grant"));
        assert_eq!(m.file(), before);
    }

    const GOOD: &str = "# c\n\n[project.01900000-0000-7000-8000-000000000001]\n\
        path = \"/work/repo\"\ngranted_at = \"2026-12-25T10:00:00.000000Z\"\n\
        user = 501\nscope = \"policy\"\n";

    #[test]
    fn a_line_that_is_not_understood_voids_every_grant() {
        assert_eq!(
            parse(GOOD).unwrap()[&project()].path,
            Path::new("/work/repo")
        );
        assert_eq!(parse("").unwrap(), Grants::new());
        let second = GOOD.replace("0001]", "0002]");
        assert_eq!(parse(&format!("{GOOD}{second}")).unwrap().len(), 2);
        for (from, to, line) in [
            ("path = \"/work/repo\"", "path = \"work/repo\"", 4),
            ("path = \"/work/repo\"", "path = \"/work/../etc\"", 4),
            ("path = \"/work/repo\"", "path = /work/repo", 4),
            ("path = \"/work/repo\"", "path = \"/a\\\"b\"", 4),
            ("path = \"/work/repo\"", "path = \"/work/repo\" # all", 4),
            ("path = \"/work/repo\"\n", "", 3),
            (
                "granted_at = \"2026-12-25T10:00:00.000000Z\"",
                "granted_at = \"now\"",
                5,
            ),
            ("granted_at = \"2026-12-25T10:00:00.000000Z\"\n", "", 3),
            ("user = 501", "user = +501", 6),
            ("user = 501\n", "", 3),
            ("user = 501", "user = 501\nuser = 0", 7),
            ("scope = \"policy\"", "scope = \"all\"", 7),
            ("scope = \"policy\"\n", "", 3),
            (
                "scope = \"policy\"",
                "scope = \"policy\"\nnetwork = \"*\"",
                8,
            ),
            (
                "[project.01900000-0000-7000-8000-000000000001]",
                "[project.x]",
                3,
            ),
            ("[project.01900000-0000-7000-8000-000000000001]\n", "", 3),
            (
                "[project.01900000-0000-7000-8000-000000000001]",
                "[adapters.a]",
                3,
            ),
            ("# c", "nonsense", 1),
        ] {
            let bad = GOOD.replacen(from, to, 1);
            assert_ne!(bad, GOOD, "{from}");
            // Also after a good section: not one grant stays.
            assert_eq!(parse(&bad), Err(line), "{bad}");
        }
        assert_eq!(parse(&format!("{GOOD}{GOOD}")), Err(10));
    }

    #[test]
    fn the_file_is_a_small_0600_file_of_this_user() {
        let m = Machine::new();
        let path = m.data.join(NAME);
        let mode = |bits| fs::set_permissions(&path, Permissions::from_mode(bits)).unwrap();
        assert_eq!(read(&m.data), Ok(Grants::new()));
        fs::write(&path, GOOD).unwrap();
        mode(0o600);
        assert_eq!(read(&m.data).unwrap().len(), 1);
        for bits in [0o644, 0o660, 0o400] {
            mode(bits);
            assert!(read(&m.data).unwrap_err().contains("0600"), "{bits:o}");
        }
        mode(0o600);
        fs::write(&path, "#".repeat(FILE_MAX + 1)).unwrap();
        assert!(read(&m.data).unwrap_err().contains("64 KiB"));
        fs::remove_file(&path).unwrap();
        fs::write(m.data.join("real"), GOOD).unwrap();
        symlink(m.data.join("real"), &path).unwrap();
        assert!(read(&m.data).unwrap_err().contains("symbolic link"));
    }

    #[test]
    fn a_bad_file_is_not_overwritten() {
        let m = Machine::new();
        let path = m.data.join(NAME);
        fs::write(&path, "nonsense\n").unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
        assert!(why(m.grant(PROJECT, &m.repo, "yes\n")).contains("line 1"));
        why(m.run(PROJECT, None, None).0);
        assert_eq!(m.file().as_deref(), Some("nonsense\n"));
        // The lock is not reached through a link.
        fs::remove_file(&path).unwrap();
        fs::remove_file(m.data.join(LOCK)).unwrap();
        symlink(m.data.join("elsewhere"), m.data.join(LOCK)).unwrap();
        assert!(why(m.run(PROJECT, None, None).0).contains("cannot lock"));
        assert!(!m.data.join("elsewhere").exists());
    }

    /// Without the lock one writer replaces the file with what it read before another wrote.
    #[test]
    fn changes_at_the_same_time_lose_nothing() {
        let m = Machine::new();
        std::thread::scope(|scope| {
            for n in 1..=8u128 {
                let data = &m.data;
                scope.spawn(move || {
                    let grant = Grant {
                        path: PathBuf::from("/p"),
                        granted_at: Timestamp::parse("2026-12-25T10:00:00.000000Z").unwrap(),
                        user: 0,
                    };
                    change(data, |grants| {
                        // Long enough for the others to read the same file without a lock.
                        std::thread::sleep(std::time::Duration::from_millis(20));
                        grants.insert(Uuid::from_u128(n), grant);
                        true
                    })
                    .unwrap();
                });
            }
        });
        assert_eq!(read(&m.data).unwrap().len(), 8);
    }

    #[test]
    fn a_grant_that_would_make_the_file_too_large_is_refused() {
        let m = Machine::new();
        let entry = |length| Grant {
            path: PathBuf::from(format!("/{}", "p".repeat(length))),
            granted_at: Timestamp::parse("2026-12-25T10:00:00.000000Z").unwrap(),
            user: 0,
        };
        let mut n = 0u128;
        change(&m.data, |grants| {
            // As many as fit, long ones first, so that there is no room for any other.
            for length in [1000, 1] {
                while render(grants).unwrap().len() <= FILE_MAX {
                    n += 1;
                    grants.insert(Uuid::from_u128(n), entry(length));
                }
                grants.remove(&Uuid::from_u128(n));
                n -= 1;
            }
            true
        })
        .unwrap();
        assert!(n < PROJECTS_MAX as u128, "{n}");
        let before = m.file().unwrap();
        let long = m.home.join("work").join("d".repeat(200));
        fs::create_dir(&long).unwrap();
        assert!(why(m.grant(PROJECT, &long, "yes\n")).contains("64 KiB"));
        assert_eq!(m.file().unwrap(), before);
        assert_eq!(read(&m.data).unwrap().len(), usize::try_from(n).unwrap());
    }

    #[test]
    fn the_101st_project_is_refused_and_the_report_names_no_more_than_100() {
        let m = Machine::new();
        let grant = Grant {
            path: PathBuf::from("/p"),
            granted_at: Timestamp::parse("2026-12-25T10:00:00.000000Z").unwrap(),
            user: 0,
        };
        let fill = |from: u128, to: u128| {
            change(&m.data, |grants| {
                for n in from..to {
                    grants.insert(Uuid::from_u128(n), grant.clone());
                }
                true
            })
            .unwrap();
        };
        fill(1, 101);
        assert!(why(m.grant(PROJECT, &m.repo, "yes\n")).contains("100 projects"));
        assert_eq!(read(&m.data).unwrap().len(), 100);
        // One that is granted already can be granted again.
        let first = Uuid::from_u128(1).to_string();
        m.grant(&first, &m.repo, "yes\n").unwrap();
        // Written by hand: more than the report can carry.
        fill(101, 103);
        let named = granted(&m.data);
        assert_eq!(named.len(), 100);
        assert!(named.is_sorted());
        let (_, line) = reported(read(&m.data));
        assert!(line.unwrap().contains("first 100"));
        // And admission still reads the whole file.
        assert_eq!(read(&m.data).unwrap().len(), 102);
    }

    #[test]
    fn a_process_execution_needs_the_grant_and_a_path_inside_it() {
        let m = Machine::new();
        let process = snapshot("process", &[], &[]);
        let repo = Some(m.repo.as_path());
        assert_eq!(m.check(&process, repo), Some("grant"));
        m.grant(PROJECT, &m.repo, "yes\n").unwrap();
        assert_eq!(m.check(&process, repo), None);
        let sub = m.repo.join("sub");
        fs::create_dir(&sub).unwrap();
        assert_eq!(m.check(&process, Some(&sub)), None);
        // Another project, a sibling with the same start, above, a link out, a relative path.
        let other = check(
            &m.data,
            &m.env(),
            project_id(OTHER).unwrap(),
            &process,
            repo,
            None,
        );
        assert_eq!(other.err(), Some("grant"));
        let sibling = m.home.join("work/repo-2");
        fs::create_dir(&sibling).unwrap();
        let out = m.repo.join("out");
        symlink(&sibling, &out).unwrap();
        for bad in [
            sibling.clone(),
            m.home.join("work"),
            out,
            PathBuf::from("work/repo"),
            m.repo.join("missing"),
        ] {
            let got = m.check(&process, Some(&bad));
            assert_eq!(got, Some("workspace.repoPath"), "{}", bad.display());
        }
        assert_eq!(m.check(&process, None), Some("workspace.repoPath"));
        // Each `readOnly` entry too.
        let inside = snapshot("process", &[&sub], &[]);
        assert_eq!(m.check(&inside, repo), None);
        let outside = snapshot("process", &[&sub, &sibling], &[]);
        assert_eq!(m.check(&outside, repo), Some("filesystem.readOnly"));
        // A revocation holds at the next admission.
        m.run(PROJECT, None, None).0.unwrap();
        assert_eq!(m.check(&process, repo), Some("grant"));
    }

    /// WB-010 part D, 1.4: a local path needs the consent in a container too; without one (a clone)
    /// only `process` asks.
    #[test]
    fn a_container_needs_the_grant_for_every_local_path() {
        let m = Machine::new();
        let contained = snapshot("container", &[], &[]);
        let repo = Some(m.repo.as_path());
        assert_eq!(m.check(&contained, repo), Some("grant"));
        assert_eq!(m.check(&contained, None), None);
        let other = m.home.join("work/repo-2");
        fs::create_dir(&other).unwrap();
        m.grant(PROJECT, &other, "yes\n").unwrap();
        assert_eq!(m.check(&contained, repo), Some("workspace.repoPath"));
        m.grant(PROJECT, &m.repo, "yes\n").unwrap();
        // The folder that was compared is held, for the copy.
        let source = check(&m.data, &m.env(), project(), &contained, repo, None);
        assert_eq!(source.unwrap().unwrap().path, m.repo);
        // Admission refuses the entry itself, with its own reason.
        let listed = snapshot("container", &[Path::new("/usr/share")], &[]);
        assert_eq!(m.check(&listed, repo), None);
    }

    /// 1.4: who writes to the socket of the runtime runs what it likes.
    #[test]
    fn the_socket_of_the_runtime_is_on_the_blocked_list() {
        let m = Machine::new();
        let folder = m.home.join("work/run");
        fs::create_dir_all(&folder).unwrap();
        let socket = folder.join("runtime.sock");
        let contained = snapshot("container", &[], &[]);
        let listed = snapshot("container", &[&socket], &[]);
        m.grant(PROJECT, &folder, "yes\n").unwrap();
        // Control: without `[container]` it is a folder like any other.
        assert_eq!(m.check(&contained, Some(&folder)), None);
        let toml = format!("[container]\nsocket = \"{}\"\n", socket.display());
        let path = m.data.join("daemon.toml");
        fs::write(&path, toml).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
        let got = m.check(&contained, Some(&folder));
        assert_eq!(got, Some("workspace.repoPath"));
        assert_eq!(m.check(&listed, None), Some("filesystem.readOnly"));
        // The socket that the running daemon uses stays on the list, whatever the file says by now.
        for text in ["", "not toml ["] {
            fs::write(&path, text).unwrap();
            let asked = |repo| {
                let env = m.env();
                check(&m.data, &env, project(), &contained, repo, Some(&socket)).err()
            };
            assert_eq!(asked(Some(&folder)), Some("workspace.repoPath"), "{text}");
        }
    }

    #[test]
    fn a_folder_that_is_replaced_after_the_check_is_not_copied() {
        let m = Machine::new();
        m.grant(PROJECT, &m.repo, "yes\n").unwrap();
        let process = snapshot("process", &[], &[]);
        let checked = |m: &Machine| {
            check(&m.data, &m.env(), project(), &process, Some(&m.repo), None)
                .unwrap()
                .unwrap()
        };
        let source = checked(&m);
        assert_eq!(source.path, m.repo);
        source.open().unwrap();
        // A folder on the way swapped for a link to another tree.
        let work = m.home.join("work");
        let (moved, other) = (m.home.join("moved"), m.home.join("other"));
        fs::create_dir_all(other.join("repo")).unwrap();
        fs::rename(&work, &moved).unwrap();
        symlink(&other, &work).unwrap();
        assert!(source.open().is_err(), "a parent was swapped");
        fs::remove_file(&work).unwrap();
        fs::rename(&moved, &work).unwrap();
        source.open().unwrap();
        let aside = m.home.join("aside");
        fs::rename(&m.repo, &aside).unwrap();
        fs::create_dir(&m.repo).unwrap();
        assert!(source.open().is_err(), "another folder");
        fs::remove_dir(&m.repo).unwrap();
        symlink(&aside, &m.repo).unwrap();
        assert!(source.open().is_err(), "a link, also to the same folder");
    }

    /// What is compared comes from the descriptor, not from the name that it was opened by.
    #[test]
    fn the_path_of_a_source_is_that_of_the_folder_that_is_held() {
        let m = Machine::new();
        let flags = OFlags::RDONLY | OFlags::DIRECTORY;
        let held = rustix::fs::open(&m.repo, flags, Mode::empty()).unwrap();
        let work = m.home.join("work");
        let (moved, ssh) = (m.home.join("moved"), m.home.join(".ssh"));
        fs::create_dir_all(ssh.join("repo")).unwrap();
        fs::rename(&work, &moved).unwrap();
        symlink(&ssh, &work).unwrap();
        assert_eq!(Source::of(held).unwrap().path, moved.join("repo"));
        // A folder that is gone has no path to compare.
        let gone = m.home.join("gone");
        fs::create_dir(&gone).unwrap();
        let held = rustix::fs::open(&gone, flags, Mode::empty()).unwrap();
        fs::remove_dir(&gone).unwrap();
        assert!(Source::of(held).is_err());
    }

    /// The two can differ only when something changes between the open and this check.
    #[test]
    fn the_blocked_list_holds_for_the_name_and_for_the_held_folder() {
        let list = [PathBuf::from("/nowhere/blocked")];
        let (harmless, blocked) = (Path::new("/nowhere/a"), Path::new("/nowhere/blocked/b"));
        assert!(!repo_opens(harmless, Some(harmless), &list));
        assert!(!repo_opens(harmless, None, &list));
        assert!(repo_opens(blocked, Some(harmless), &list));
        assert!(repo_opens(harmless, Some(blocked), &list));
    }

    #[test]
    fn lists_above_their_bounds_are_refused_before_they_are_resolved() {
        let m = Machine::new();
        let entry = Path::new("/usr/share");
        for (read_only, deny, field) in
            [(65, 0, "filesystem.readOnly"), (0, 257, "filesystem.deny")]
        {
            let policy = snapshot("container", &vec![entry; read_only], &vec![entry; deny]);
            assert_eq!(m.check(&policy, Some(&m.repo)), Some(field));
        }
        let policy = snapshot("container", &[entry; 64], &[]);
        m.grant(PROJECT, &m.repo, "yes\n").unwrap();
        assert_eq!(m.check(&policy, Some(&m.repo)), None);
    }

    #[test]
    fn the_reason_of_a_node_that_refuses_everything_can_be_asked() {
        let m = Machine::new();
        assert_eq!(problem(&m.data, &m.env()), None);
        assert!(
            problem(&m.data, &|_| None)
                .unwrap()
                .starts_with("HOME is not set")
        );
        let path = m.data.join(NAME);
        fs::write(&path, "nonsense").unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
        assert!(problem(&m.data, &m.env()).unwrap().contains("line 1"));
    }

    #[test]
    fn a_reason_is_logged_when_it_changes() {
        let (a, b) = ("a".to_owned(), "b".to_owned());
        let mut said = None;
        assert_eq!(news(&mut said, None), None);
        assert_eq!(news(&mut said, Some(&a)), Some(&a));
        assert_eq!(news(&mut said, Some(&a)), None);
        assert_eq!(news(&mut said, Some(&b)), Some(&b));
        assert_eq!(news(&mut said, None), None);
        assert_eq!(news(&mut said, Some(&b)), Some(&b), "broken again");
    }

    #[test]
    fn no_profile_opens_the_always_blocked_list() {
        let m = Machine::new();
        let ssh = m.home.join(".ssh");
        fs::create_dir(&ssh).unwrap();
        let linked = m.home.join("work/keys");
        symlink(&ssh, &linked).unwrap();
        let missing = m.home.join(".aws/credentials");
        for isolation in ["process", "container"] {
            for entry in [
                &ssh,
                &ssh.join("id"),
                &m.home,
                &linked,
                &missing,
                &m.data.join("identity"),
                &m.home.join(".SSH"),
                &PathBuf::from("/run/user/1000"),
                &PathBuf::from("/var/run/docker.sock"),
                &PathBuf::from("/var"),
            ] {
                let policy = snapshot(isolation, &[entry], &[]);
                let got = m.check(&policy, Some(&m.repo));
                assert_eq!(got, Some("filesystem.readOnly"), "{}", entry.display());
            }
            for repo in [&ssh, &m.home, &linked, &m.data] {
                let got = m.check(&snapshot(isolation, &[], &[]), Some(repo));
                assert_eq!(got, Some("workspace.repoPath"), "{}", repo.display());
            }
        }
        for repo in ["work/repo", "/srv/x/../y"] {
            let got = m.check(&snapshot("container", &[], &[]), Some(Path::new(repo)));
            assert_eq!(got, Some("workspace.repoPath"), "{repo}");
        }
        // A policy that denies such a path opens nothing.
        m.grant(PROJECT, &m.repo, "yes\n").unwrap();
        let policy = snapshot("container", &[Path::new("/usr/share")], &[&ssh]);
        assert_eq!(m.check(&policy, Some(&m.repo)), None);
    }

    #[test]
    fn the_blocked_list_needs_a_home_and_knows_the_runtime_folder() {
        let m = Machine::new();
        assert_eq!(blocked(&m.data, &|_| None), None);
        assert_eq!(blocked(&m.data, &|_| Some("rel".into())), None);
        let policy = snapshot("container", &[], &[]);
        let none = check(&m.data, &|_| None, project(), &policy, None, None);
        assert_eq!(none.err(), Some("HOME"));
        let env = |name: &str| match name {
            "HOME" => Some(m.home.clone().into()),
            "XDG_RUNTIME_DIR" => Some(m.repo.clone().into()),
            _ => None,
        };
        let list = blocked(&m.data, &env).unwrap();
        assert!(opens(&m.repo.join("podman/podman.sock"), &list));
    }

    /// Two spellings of one folder that no comparison of names would join.
    #[test]
    fn a_folder_is_known_by_its_inode_too() {
        let m = Machine::new();
        let other = m.home.join("other-name");
        symlink(&m.repo, &other).unwrap();
        assert!(!below(&other, &m.repo));
        assert!(overlaps(&other, &m.repo));
        assert!(overlaps(&other.join("x"), &m.repo));
        let above = m.home.join("alias");
        symlink(m.home.join("work"), &above).unwrap();
        assert!(overlaps(&above, &m.repo) && overlaps(&m.repo, &above));
        assert!(!overlaps(&m.home.join("work/repo-2"), &m.repo));
        // Above an entry that does not exist: only the names can say so.
        assert!(overlaps(Path::new("/nowhere/a"), Path::new("/nowhere/a/b")));
        assert!(!below(Path::new("/a/bc"), Path::new("/a/b")));
        assert!(below(Path::new("/A/b/c"), Path::new("/a/b")));
    }
}
