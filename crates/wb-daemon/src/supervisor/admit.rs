//! Accepting an execution (docs/specs/WB-010-tasks.md 10.2). Pure: it writes nothing.

use std::path::{Component, Path, PathBuf};

use uuid::Uuid;
use wb_domain::command::{CommandError, CredentialInjection};
use wb_domain::event::TaskRejectedReason as Reason;
use wb_domain::policy::{Filesystem, PolicySnapshot, RepoAgentConfig};
use wb_domain::values::{AgentFrameworkId, IsolationProfile};
use wb_proto::convert::{ConvertError, command_from_proto};
use wb_proto::pb;

use super::deny;
use super::journal::{self, Entry};
use crate::adapters::Adapter;
use crate::grants::{self, Source};
use crate::identity::Kind;
use crate::sandbox::{self, Launch, Places};

/// The smallest `killGraceMs` the daemon can keep.
const MIN_KILL_GRACE_MS: u64 = 3000;
/// Below this the launcher itself would be refused memory (WB-010 part C, section 6).
const MIN_MEMORY_MB: u64 = 64;

/// What the log says of a node whose `node.toml` holds no kind. It stands in the place of a field.
pub const UNKNOWN_KIND: &str = "node.toml";
/// The field of the snapshot that names who submitted the execution.
const SUBMITTER: &str = "submitterUserId";
/// The field of the command that says how the model credential reaches the worker.
const INJECTION: &str = "credentialInjection";

pub struct Context<'a> {
    pub node_id: Uuid,
    /// Who may give work to this node: kind and owner as one value (docs/p0/04 section 8.2, 7).
    pub kind: Kind,
    /// Unix seconds and nanoseconds of the local clock.
    pub now: (i64, i32),
    /// (`commandId`, `executionId`, fence) is in `commands.log`.
    pub seen: &'a dyn Fn(Uuid, Uuid, u64) -> bool,
    /// `max_workers` reached, the spool is high, or the daemon is stopping.
    pub full: bool,
    pub isolation: &'a dyn Fn(IsolationProfile) -> bool,
    pub adapter: &'a dyn Fn(&AgentFrameworkId) -> Option<Adapter>,
    /// `work/`, as the daemon writes it.
    pub work: &'a Path,
    /// The consent of the node's owner (WB-010 part C, section 4).
    pub consent: &'a Consent<'a>,
    /// `wb-worker` next to the daemon.
    pub worker: &'a Path,
    /// The variable and the program of every configured adapter.
    pub variables: &'a [(String, PathBuf)],
    /// [`sandbox::check`]: would the launcher take it? `Err`: the step that would fail.
    pub takes: &'a dyn Fn(&Launch) -> Result<(), &'static str>,
}

/// Project, snapshot and repository. `Ok(Some)`: the folder that was compared with the grant, held.
/// `Err`: the field for the log.
pub type Consent<'a> =
    dyn Fn(Uuid, &PolicySnapshot, Option<&Path>) -> Result<Option<Source>, &'static str> + 'a;

/// What an attempt needs of an accepted command.
pub struct Request {
    /// Exactly as received; the daemon fills `workspace_path`.
    pub input: pb::AgentExecutionInput,
    pub snapshot_bytes: Vec<u8>,
    pub snapshot_hash: String,
    pub snapshot: PolicySnapshot,
    /// `None`: the command names a URL, which part B cannot copy.
    pub repo_path: Option<PathBuf>,
    /// With a consent: the one folder that everything is judged on and copied from.
    pub source: Option<Source>,
    /// What admission knows of the start of the launcher; the attempt adds the ids.
    pub launch: Launch,
    /// The places of `filesystem.deny`.
    pub places: Places,
    pub lease_ms: u64,
    pub grace_ms: u64,
    pub kill_grace_ms: u64,
}

pub enum Verdict {
    /// Nothing starts and no event: the name of the field, never its value.
    Ignore(&'static str),
    Seen,
    /// The field that a log line names.
    Reject(Entry, Reason, Option<&'static str>),
    Accept(Entry, Box<(Request, Adapter)>),
}

/// The entry has `worker`, `stream` and `event` set to nil: the caller mints them.
pub fn admit(command: pb::Command, ctx: &Context) -> Verdict {
    let entry = match entry(&command, ctx.node_id) {
        Ok(entry) => entry,
        Err(field) => return Verdict::Ignore(field),
    };
    if (ctx.seen)(entry.command, entry.execution, entry.fence) {
        return Verdict::Seen;
    }
    let reject = |reason, field| Verdict::Reject(rejected(entry), reason, field);
    let deadline = command.deadline.as_ref().map(|d| (d.seconds, d.nanos));
    if deadline.is_none_or(|d| d <= ctx.now) {
        return reject(Reason::DeadlineExceeded, None);
    }
    if ctx.full {
        return reject(Reason::Capacity, None);
    }
    let Some(pb::command::Payload::DispatchTask(raw)) = command.payload.clone() else {
        return Verdict::Ignore("payload");
    };
    if let Err(error) = command_from_proto(command) {
        let (reason, field) = match error {
            ConvertError::Command(
                CommandError::Policy(_)
                | CommandError::PolicyHashMismatch
                | CommandError::SnapshotExecutionMismatch
                | CommandError::SnapshotIdMismatch,
            )
            | ConvertError::Mismatch("input.policySnapshotId" | "input.credentialMode") => {
                (Reason::SnapshotInvalid, None)
            }
            // `Command::new` checks this one before step 7 can.
            ConvertError::Command(CommandError::Invalid("leaseMs")) => {
                (Reason::PolicyUnsatisfiable, Some("leaseMs"))
            }
            // An empty or unknown word is a refusal, never a guess (12A-12). Every other field of
            // this branch stays `Ignore`.
            ConvertError::Unknown(INJECTION) => (Reason::AdapterUnavailable, Some(INJECTION)),
            ConvertError::Command(CommandError::Invalid(field))
            | ConvertError::Missing(field)
            | ConvertError::Unspecified(field)
            | ConvertError::Unknown(field)
            | ConvertError::Invalid(field)
            | ConvertError::Mismatch(field) => return Verdict::Ignore(field),
            _ => return Verdict::Ignore("command"),
        };
        // The owner comes before every other refusal: a snapshot that does not parse still names
        // its submitter, and this reads the text itself, so no hash check stands in the way.
        let submitter = || raw_submitter(&raw.policy_snapshot);
        if let Some(field) = refused_by_owner(ctx.kind, submitter) {
            return reject(Reason::ConsentMissing, Some(field));
        }
        return reject(reason, field);
    }
    // `command_from_proto` has parsed the same bytes.
    let (Ok(snapshot), Some(input)) = (
        PolicySnapshot::from_json(&raw.policy_snapshot),
        raw.input.clone(),
    ) else {
        return Verdict::Ignore("policySnapshot");
    };
    let submitter = || Submitter::Is(snapshot.submitter_user_id.as_uuid());
    if let Some(field) = refused_by_owner(ctx.kind, submitter) {
        return reject(Reason::ConsentMissing, Some(field));
    }
    // Only `relay`: the credential never reaches the worker or a container as an environment
    // variable. The field is named, never the value.
    if raw.credential_injection != CredentialInjection::Relay.as_str() {
        return reject(Reason::AdapterUnavailable, Some(INJECTION));
    }
    if !(ctx.isolation)(snapshot.isolation) {
        return reject(Reason::IsolationUnavailable, None);
    }
    let adapter = input
        .agent_definition
        .as_ref()
        .and_then(|d| d.framework_id.parse().ok())
        .and_then(|id| (ctx.adapter)(&id));
    let Some(adapter) = adapter else {
        return reject(Reason::AdapterUnavailable, None);
    };
    // An image runs in `container` only, a program of this machine never there (part D, 1.4).
    let contained = adapter.image.is_some();
    if contained != (snapshot.isolation == IsolationProfile::Container) {
        return reject(Reason::AdapterUnavailable, None);
    }
    if let Err(field) = deny::bounds(&snapshot.filesystem) {
        return reject(Reason::PolicyUnsatisfiable, Some(field));
    }
    let repo = raw.workspace.as_ref().and_then(|w| w.repo_path.as_deref());
    let repo = repo.map(PathBuf::from);
    let source = match (ctx.consent)(entry.project, &snapshot, repo.as_deref()) {
        Ok(source) => source,
        Err(field) => return reject(Reason::ConsentMissing, Some(field)),
    };
    // The policy schema allows 0 for each limit. For these it cannot be meant: no time, no process,
    // no CPU, no byte or event of a result. `maxPolicyDenials` 0 can: no denial at all.
    let limits = &snapshot.limits;
    let short = [
        (limits.memory_mb < MIN_MEMORY_MB, "limits.memoryMb"),
        (limits.wall_clock_seconds == 0, "limits.wallClockSeconds"),
        (
            limits.tool_call_timeout_seconds == 0,
            "limits.toolCallTimeoutSeconds",
        ),
        (limits.max_processes == 0, "limits.maxProcesses"),
        (limits.cpu_cores == 0, "limits.cpuCores"),
        (limits.max_file_bytes == 0, "limits.maxFileBytes"),
        (limits.max_event_bytes == 0, "limits.maxEventBytes"),
        (limits.max_events == 0, "limits.maxEvents"),
        (limits.max_artifact_bytes == 0, "limits.maxArtifactBytes"),
        (raw.grace_ms == 0, "graceMs"),
        (raw.kill_grace_ms < MIN_KILL_GRACE_MS, "killGraceMs"),
    ];
    if let Some((_, field)) = short.iter().find(|(bad, _)| *bad) {
        return reject(Reason::PolicyUnsatisfiable, Some(field));
    }
    let attempt = ctx.work.join(entry.name());
    if denies(&snapshot.filesystem.deny, &attempt) {
        return reject(Reason::PolicyUnsatisfiable, Some("filesystem.deny"));
    }
    // The folder that the consent holds is not resolved again: everything is judged on it.
    let resolved = match &source {
        Some(source) => Some(source.path.clone()),
        None => repo.as_deref().and_then(|repo| repo.canonicalize().ok()),
    };
    let variable = crate::adapters::variable(&adapter.health.framework_id);
    let agent = ctx.variables.iter().find(|(name, _)| *name == variable);
    let programs: Vec<&Path> = std::iter::once(ctx.worker)
        .chain(agent.map(|(_, program)| program.as_path()))
        .collect();
    let judged = match contained {
        true => contained_filesystem(&snapshot.filesystem, resolved.as_deref(), &adapter)
            .map(|()| Default::default()),
        false => filesystem(
            &snapshot.filesystem,
            resolved.as_deref(),
            &adapter,
            &programs,
        ),
    };
    let (read_only, places) = match judged {
        Ok(judged) => judged,
        Err(field) => return reject(Reason::PolicyUnsatisfiable, Some(field)),
    };
    let home_files = &adapter.health.read_only_home_files;
    let launch = Launch {
        dir: attempt,
        agent: agent.cloned(),
        read_only,
        denied: places.inside(),
        home_files: home_files.iter().map(PathBuf::from).collect(),
        max_file_bytes: limits.max_file_bytes,
        ..Launch::default()
    };
    // That check is of the launcher of `process`.
    if !contained && let Err(step) = (ctx.takes)(&launch) {
        return reject(Reason::PolicyUnsatisfiable, Some(step));
    }
    let request = Request {
        input,
        snapshot_hash: raw.policy_snapshot_hash,
        snapshot_bytes: raw.policy_snapshot,
        snapshot,
        repo_path: repo,
        source,
        launch,
        places,
        lease_ms: raw.lease_ms,
        grace_ms: raw.grace_ms,
        kill_grace_ms: raw.kill_grace_ms,
    };
    Verdict::Accept(entry, Box::new((request, adapter)))
}

/// What the log line of a refusal says after the reason: the field, never its value. A node with
/// no kind says which file to look at and what to do.
pub fn log_field(field: Option<&str>) -> String {
    match field {
        Some(UNKNOWN_KIND) => ": node.toml holds no kind of node; enroll the node again".to_owned(),
        Some(field) => format!(": field {field}"),
        None => String::new(),
    }
}

/// Who submitted an execution, as far as the text of the command says.
enum Submitter {
    Is(Uuid),
    /// The snapshot is JSON, and `submitterUserId` is missing, `null`, empty, not a UUID or nil.
    Missing,
    /// The text is no JSON object: there is no field to read, and the other reason stands.
    Unreadable,
}

/// The first half of step 7 (docs/p0/04 section 8.2): may this submitter give work to this node?
/// `Some(field)`: no, and the field for the log (`UNKNOWN_KIND` for a node without a kind). Only
/// the text of a personal node is read.
fn refused_by_owner(kind: Kind, submitter: impl FnOnce() -> Submitter) -> Option<&'static str> {
    match kind {
        Kind::Unknown => Some(UNKNOWN_KIND),
        Kind::Shared => None,
        Kind::Personal(owner) => match submitter() {
            Submitter::Is(id) if id == owner && !id.is_nil() => None,
            // Used on the error branch only, where a reason for the refusal stands anyway.
            Submitter::Unreadable => None,
            _ => Some(SUBMITTER),
        },
    }
}

/// `submitterUserId` of snapshot text that `command_from_proto` did not take. Nothing but the text
/// is looked at: a hash that does not match changes nothing here.
fn raw_submitter(bytes: &[u8]) -> Submitter {
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return Submitter::Unreadable;
    };
    if !json.is_object() {
        return Submitter::Unreadable;
    }
    match json[SUBMITTER]
        .as_str()
        .and_then(|text| Uuid::parse_str(text).ok())
    {
        Some(id) if !id.is_nil() => Submitter::Is(id),
        _ => Submitter::Missing,
    }
}

fn rejected(entry: Entry) -> Entry {
    Entry {
        accepted: false,
        ..entry
    }
}

/// Step 0: the ids of the envelope, the scope, fence, deadline, task and node.
fn entry(c: &pb::Command, node_id: Uuid) -> Result<Entry, &'static str> {
    let id = |text: &str, field| journal::canonical(text).ok_or(field);
    let Some(pb::command::Payload::DispatchTask(p)) = &c.payload else {
        return Err("payload");
    };
    let input = p.input.as_ref().ok_or("input")?;
    let node = id(&c.node_id, "nodeId")?;
    if node != node_id {
        return Err("nodeId");
    }
    let fence = c
        .fence
        .filter(|f| (1..=i64::MAX as u64).contains(f))
        .ok_or("fence")?;
    Ok(Entry {
        accepted: true,
        node,
        command: id(&c.command_id, "commandId")?,
        execution: id(c.execution_id.as_deref().unwrap_or(""), "executionId")?,
        fence,
        attempt: input.attempt,
        deadline: c.deadline.as_ref().ok_or("deadline")?.seconds,
        organization: id(&p.organization_id, "organizationId")?,
        workspace: id(&p.workspace_id, "workspaceId")?,
        project: id(&p.project_id, "projectId")?,
        correlation: id(&c.correlation_id, "correlationId")?,
        task: id(&input.task_id, "input.taskId")?,
        worker: Uuid::nil(),
        stream: Uuid::nil(),
        event: Uuid::nil(),
    })
}

/// The `readOnly` entries as they are mounted and the places of the deny entries (3.1 and 3.3).
fn filesystem(
    filesystem: &Filesystem,
    repo: Option<&Path>,
    adapter: &Adapter,
    programs: &[&Path],
) -> Result<(Vec<PathBuf>, Places), &'static str> {
    let read_only = deny::read_only(&filesystem.read_only).ok_or("filesystem.readOnly")?;
    // Without a repository there is no copy, and the start fails for that.
    let Some(repo) = repo else {
        return Ok((read_only, Places::default()));
    };
    // Every `readOnly` folder is shown whole, ignored files included: none may be, hold or lie in
    // the source (WB-010 tasks-ignored-files, rule 5). By name, and by device and inode.
    let held = [repo.to_owned()];
    let entries = &filesystem.read_only;
    if entries.iter().any(|p| grants::opens(Path::new(p), &held)) {
        return Err("filesystem.readOnly");
    }
    let moved = match filesystem.repo_agent_config {
        RepoAgentConfig::Ignore => adapter.health.repo_config_paths.as_slice(),
        RepoAgentConfig::Allow => &[],
    };
    if moved_away(&filesystem.deny, repo, moved) {
        return Err("filesystem.deny");
    }
    let places = sandbox::translate(&filesystem.deny, repo, &read_only, programs, &sandbox::look);
    Ok((read_only, places.ok_or("filesystem.deny")?))
}

/// Part D, 1.4: what a container cannot enforce is refused, never run with less. The `deny`
/// entries are translated as for `process`, with its refusals; nothing of this machine is mounted
/// but the workspace, so there is no program to keep visible.
fn contained_filesystem(
    policy: &Filesystem,
    repo: Option<&Path>,
    adapter: &Adapter,
) -> Result<(), &'static str> {
    // Only the workspace and the proxy socket are mounted (10D-03).
    if !policy.read_only.is_empty() {
        return Err("filesystem.readOnly");
    }
    let (_, places) = filesystem(policy, repo, adapter, &[])?;
    // Choice D-2: the lock on a path of the copy is not built.
    if !places.copy.is_empty() || policy.deny.iter().any(|entry| in_the_image(entry)) {
        return Err("filesystem.deny");
    }
    Ok(())
}

/// The image holds more than the mounts of `process`: could the self-check find something there?
/// It looks at the path as written, never at where it leads on this machine.
fn in_the_image(entry: &str) -> bool {
    let parts: Vec<Component> = Path::new(entry)
        .components()
        .filter(|part| *part != Component::RootDir)
        .collect();
    let system = ["etc", "opt", "var", "run", "sys"];
    // A policy has no `..`.
    parts.len() < 2 || system.iter().any(|folder| parts[0].as_os_str() == *folder)
}

/// A denied place in the copy that is moved away as agent configuration: the file would no longer
/// be where its mask is (3.3). Every entry is looked at, also one below another.
fn moved_away(deny: &[String], repo: &Path, moved: &[String]) -> bool {
    deny.iter().map(Path::new).any(|entry| {
        let host = entry
            .strip_prefix("/work/repo")
            .map_or_else(|_| entry.to_owned(), |rest| repo.join(rest));
        host.strip_prefix(repo).is_ok_and(|place| {
            place.components().any(|part| {
                let part = part.as_os_str();
                moved
                    .iter()
                    .any(|name| part.eq_ignore_ascii_case(name.trim_end_matches('/')))
            })
        })
    })
}

/// Step 8: an absolute `deny` entry equal to the attempt directory or above it. Whole segments,
/// as written and resolved. The directory does not exist yet, so its parent is resolved.
fn denies(deny: &[String], attempt: &Path) -> bool {
    let resolved = attempt
        .parent()
        .zip(attempt.file_name())
        .and_then(|(work, name)| Some(work.canonicalize().ok()?.join(name)));
    deny.iter().map(Path::new).any(|entry| {
        entry.is_absolute()
            && (attempt.starts_with(entry)
                || resolved.as_ref().is_some_and(|attempt| {
                    attempt.starts_with(entry)
                        || entry
                            .canonicalize()
                            .is_ok_and(|entry| attempt.starts_with(entry))
                }))
    })
}

#[cfg(test)]
pub(super) mod tests {
    use std::os::unix::fs::symlink;

    use wb_domain::adapter::AdapterHealth;
    use wb_domain::policy::WorkspaceAccess;

    use super::*;
    use crate::identity::testing::TempDir;
    use crate::supervisor::testing::{self, NODE, OWNER};

    fn adapter() -> Adapter {
        Adapter {
            image: None,
            health: testing::health(),
        }
    }

    /// What `admit` answers for a command changed by `change`, in a context changed by `world`.
    fn answer(
        work: &Path,
        change: impl FnOnce(&mut pb::Command),
        world: impl FnOnce(&mut World),
    ) -> String {
        let mut command = testing::command(1);
        change(&mut command);
        let mut w = World::default();
        world(&mut w);
        let seen = |_, _, _| w.seen;
        let isolation = |_| w.isolation;
        let adapter = |id: &AgentFrameworkId| {
            let found = (w.adapter && id.as_str() == testing::FRAMEWORK).then(self::adapter);
            found.map(|mut adapter| {
                adapter.image = w.image.then(testing::image);
                adapter
            })
        };
        let consent = |project, snapshot: &PolicySnapshot, repo: Option<&Path>| match &w.node {
            None => match w.consent {
                None => Ok(None),
                Some(field) => Err(field),
            },
            Some((data, home)) => {
                let env = |name: &str| (name == "HOME").then(|| home.clone().into_os_string());
                crate::grants::check(data, &env, project, snapshot, repo, None)
            }
        };
        let takes = |launch: &Launch| {
            *w.launch.borrow_mut() = Some(launch.clone());
            w.takes.map_or(Ok(()), Err)
        };
        let context = Context {
            worker: Path::new("/opt/wb/wb-worker"),
            variables: &[],
            takes: &takes,
            consent: &consent,
            node_id: NODE,
            kind: w.kind,
            now: (w.now, 0),
            seen: &seen,
            full: w.full,
            isolation: &isolation,
            adapter: &adapter,
            work,
        };
        match admit(command, &context) {
            Verdict::Ignore(field) => format!("ignore {field}"),
            Verdict::Seen => "seen".into(),
            Verdict::Reject(entry, reason, field) => {
                assert!(!entry.accepted);
                format!("{reason:?} {}", field.unwrap_or("-"))
            }
            Verdict::Accept(entry, ..) => {
                assert!(entry.accepted);
                "accept".into()
            }
        }
    }

    struct World {
        kind: Kind,
        now: i64,
        seen: bool,
        full: bool,
        isolation: bool,
        adapter: bool,
        /// The adapter has an image, not a program.
        image: bool,
        consent: Option<&'static str>,
        /// The data and home folder of a node: the real check of the consent, instead of `consent`.
        node: Option<(PathBuf, PathBuf)>,
        takes: Option<&'static str>,
        /// The last launch that was checked.
        launch: std::rc::Rc<std::cell::RefCell<Option<Launch>>>,
    }

    impl Default for World {
        fn default() -> World {
            World {
                // The owner of every command of `testing`.
                kind: Kind::Personal(OWNER),
                now: testing::NOW,
                seen: false,
                full: false,
                isolation: true,
                adapter: true,
                image: false,
                consent: None,
                node: None,
                takes: None,
                launch: Default::default(),
            }
        }
    }

    fn dispatch(c: &mut pb::Command) -> &mut pb::DispatchTaskPayload {
        match &mut c.payload {
            Some(pb::command::Payload::DispatchTask(p)) => p,
            _ => unreachable!(),
        }
    }

    /// WB-010 part C: the consent of sections 3.1, 3.3 and 6 is asked after the profile, the
    /// adapter and the bounds of the lists, and before the limits and the rows of the files.
    #[test]
    fn the_consent_is_asked_between_the_adapter_and_the_limits() {
        use testing::{Order, order};
        let tmp = TempDir::new();
        let answered = |o: Order, change: fn(&mut World)| {
            answer(
                tmp.path(),
                |c| *c = order(1, &o),
                |w| {
                    w.consent = Some("grant");
                    change(w);
                },
            )
        };
        let asked = "ConsentMissing grant";
        assert_eq!(answered(Order::default(), |_| {}), asked);
        assert_eq!(
            answered(Order::default(), |w| w.isolation = false),
            "IsolationUnavailable -"
        );
        assert_eq!(
            answered(Order::default(), |w| w.adapter = false),
            "AdapterUnavailable -"
        );
        let bounds = Order {
            deny: vec!["/a".to_owned(); 257],
            ..Order::default()
        };
        assert_eq!(
            answered(bounds, |_| {}),
            "PolicyUnsatisfiable filesystem.deny"
        );
        let limit = Order {
            limit: Some(("memoryMb", 1)),
            ..Order::default()
        };
        assert_eq!(answered(limit, |_| {}), asked);
        // A missing entry passes the consent by its name, and is refused for its own reason.
        let missing = Order {
            read_only: vec!["/srv/missing".to_owned()],
            ..Order::default()
        };
        assert_eq!(answered(missing, |_| {}), asked);
    }

    /// 3.3: a denied place in the copy or below a `readOnly` entry stands, is no link, is not
    /// moved away as agent configuration, and no entry is at or above the repository.
    #[test]
    fn an_entry_without_a_usable_place_is_refused() {
        // Not in the temporary folder: on Linux that lies below `/tmp`, which no entry may touch.
        let tmp = TempDir::beside_the_tests();
        let root = tmp.path().canonicalize().unwrap();
        for file in ["repo/a/secret", "repo/.claude/x", "ro/key", "other/y"] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        symlink(root.join("repo/a"), root.join("repo/link")).unwrap();
        let mut adapter = adapter();
        adapter.health.repo_config_paths = vec![".claude/".to_owned()];
        let mut policy = Filesystem {
            workspace: WorkspaceAccess::Rw,
            read_only: vec![root.join("ro").to_str().unwrap().to_owned()],
            deny: Vec::new(),
            repo_agent_config: RepoAgentConfig::Ignore,
        };
        let repo = root.join("repo");
        let mut judged = |entry: &str, config| {
            policy.deny = vec![entry.to_owned()];
            policy.repo_agent_config = config;
            filesystem(&policy, Some(&repo), &adapter, &[]).err()
        };
        let host = |name: &str| root.join(name).to_str().unwrap().to_owned();
        for entry in [
            "/work/repo/a/secret".to_owned(),
            "/work/repo/a".to_owned(),
            host("repo/a/secret"),
            host("ro/key"),
            // Without a place: it need not exist.
            host("other/missing"),
            "/etc/shadow".to_owned(),
        ] {
            assert_eq!(judged(&entry, RepoAgentConfig::Ignore), None, "{entry}");
        }
        for entry in [
            "/work/repo".to_owned(),
            "/work".to_owned(),
            "/".to_owned(),
            host("repo"),
            root.to_str().unwrap().to_owned(),
            host("ro"),
            "/work/repo/missing".to_owned(),
            host("ro/missing"),
            "/work/repo/link/secret".to_owned(),
            "/work/repo/link".to_owned(),
            "/work/repo/.claude/x".to_owned(),
            "/work/repo/.CLAUDE".to_owned(),
        ] {
            let refused = judged(&entry, RepoAgentConfig::Ignore);
            assert_eq!(refused, Some("filesystem.deny"), "{entry}");
        }
        // Nothing is moved: the place stays.
        assert_eq!(judged("/work/repo/.claude/x", RepoAgentConfig::Allow), None);
    }

    /// What the launcher would not take refuses the execution, as a policy that cannot be met.
    #[test]
    fn a_launch_that_the_launcher_would_not_take_is_refused() {
        let tmp = TempDir::new();
        let seen = std::rc::Rc::<std::cell::RefCell<Option<Launch>>>::default();
        let got = answer(
            tmp.path(),
            |_| {},
            |w| {
                w.takes = Some("read_only");
                w.launch = std::rc::Rc::clone(&seen);
            },
        );
        assert_eq!(got, "PolicyUnsatisfiable read_only");
        let launch = seen.borrow_mut().take().unwrap();
        assert!(launch.dir.starts_with(tmp.path()) && launch.max_file_bytes > 0);
        assert_eq!(launch.agent, None);
    }

    #[test]
    fn a_policy_that_the_sandbox_cannot_enforce_is_refused() {
        use testing::{Order, order};
        let tmp = TempDir::new();
        let repo = tmp.path().canonicalize().unwrap();
        let answered = |o: Order| {
            answer(
                &repo,
                |c| {
                    *c = order(1, &o);
                    let workspace = dispatch(c).workspace.as_mut().unwrap();
                    workspace.repo_path = Some(repo.to_str().unwrap().to_owned());
                },
                |_| {},
            )
        };
        let limit = |name, value| Order {
            limit: Some((name, value)),
            ..Order::default()
        };
        assert_eq!(answered(limit("memoryMb", 64)), "accept");
        assert_eq!(answered(limit("maxPolicyDenials", 0)), "accept");
        let too_small = [
            ("memoryMb", 63),
            ("wallClockSeconds", 0),
            ("toolCallTimeoutSeconds", 0),
            ("maxProcesses", 0),
            ("cpuCores", 0),
            ("maxFileBytes", 0),
            ("maxEventBytes", 0),
            ("maxEvents", 0),
            ("maxArtifactBytes", 0),
        ];
        for (name, value) in too_small {
            let refused = format!("PolicyUnsatisfiable limits.{name}");
            assert_eq!(answered(limit(name, value)), refused);
        }
        let deny = |deny: Vec<&str>| Order {
            deny: deny.into_iter().map(str::to_owned).collect(),
            ..Order::default()
        };
        assert_eq!(answered(deny(vec!["/etc/shadow"])), "accept");
        for refused in [
            vec!["/work/repo"],
            vec!["/work/repo/missing"],
            vec!["/a"; 257],
        ] {
            assert_eq!(
                answered(deny(refused)),
                "PolicyUnsatisfiable filesystem.deny"
            );
        }
        let read_only = Order {
            read_only: vec!["/etc".to_owned()],
            ..Order::default()
        };
        assert_eq!(
            answered(read_only),
            "PolicyUnsatisfiable filesystem.readOnly"
        );
    }

    #[test]
    fn step_0_names_the_field_and_starts_nothing() {
        let tmp = TempDir::new();
        let ignored = |change: fn(&mut pb::Command)| answer(tmp.path(), change, |_| {});
        assert_eq!(ignored(|_| {}), "accept");
        assert_eq!(ignored(|c| c.command_id = "x".into()), "ignore commandId");
        assert_eq!(
            ignored(|c| c.command_id = c.command_id.to_uppercase().replace('0', "A")),
            "ignore commandId"
        );
        assert_eq!(
            ignored(|c| c.node_id = Uuid::nil().to_string()),
            "ignore nodeId"
        );
        assert_eq!(ignored(|c| c.execution_id = None), "ignore executionId");
        assert_eq!(ignored(|c| c.fence = None), "ignore fence");
        assert_eq!(ignored(|c| c.fence = Some(0)), "ignore fence");
        assert_eq!(ignored(|c| c.deadline = None), "ignore deadline");
        assert_eq!(
            ignored(|c| c.correlation_id.clear()),
            "ignore correlationId"
        );
        assert_eq!(
            ignored(|c| dispatch(c).organization_id.clear()),
            "ignore organizationId"
        );
        assert_eq!(
            ignored(|c| dispatch(c).workspace_id.clear()),
            "ignore workspaceId"
        );
        assert_eq!(
            ignored(|c| dispatch(c).project_id.clear()),
            "ignore projectId"
        );
        assert_eq!(
            ignored(|c| dispatch(c).input.as_mut().unwrap().task_id.clear()),
            "ignore input.taskId"
        );
    }

    #[test]
    fn each_later_step_in_its_order() {
        let tmp = TempDir::new();
        let run =
            |change: fn(&mut pb::Command), world: fn(&mut World)| answer(tmp.path(), change, world);
        let same: fn(&mut pb::Command) = |_| {};
        // 1 before 2.
        let past = |w: &mut World| w.now = i64::MAX;
        assert_eq!(run(same, |w| (w.seen, w.now) = (true, i64::MAX)), "seen");
        // 2 before 3.
        assert_eq!(
            run(same, |w| (w.now, w.full) = (i64::MAX, true)),
            "DeadlineExceeded -"
        );
        assert_eq!(run(same, past), "DeadlineExceeded -");
        // 3 before 4.
        let bad_hash: fn(&mut pb::Command) =
            |c| dispatch(c).policy_snapshot_hash = format!("sha256:{}", "0".repeat(64));
        assert_eq!(run(bad_hash, |w| w.full = true), "Capacity -");
        // 4, before 5.
        assert_eq!(run(bad_hash, |w| w.isolation = false), "SnapshotInvalid -");
        assert_eq!(
            run(|c| dispatch(c).policy_snapshot = b"{".to_vec(), |_| {}),
            "SnapshotInvalid -"
        );
        assert_eq!(
            run(
                |c| dispatch(c).input.as_mut().unwrap().policy_snapshot_id = NODE.to_string(),
                |_| {}
            ),
            "SnapshotInvalid -"
        );
        assert_eq!(
            run(
                |c| dispatch(c).input.as_mut().unwrap().credential_mode = "api-key".into(),
                |_| {}
            ),
            "SnapshotInvalid -"
        );
        // 4b.
        assert_eq!(
            run(|c| c.authorization = None, |_| {}),
            "ignore authorization"
        );
        // 5 before 6.
        assert_eq!(
            run(same, |w| (w.isolation, w.adapter) = (false, false)),
            "IsolationUnavailable -"
        );
        // 6 before 7.
        assert_eq!(
            run(|c| dispatch(c).grace_ms = 0, |w| w.adapter = false),
            "AdapterUnavailable -"
        );
        // 7.
        assert_eq!(
            run(|c| dispatch(c).grace_ms = 0, |_| {}),
            "PolicyUnsatisfiable graceMs"
        );
        assert_eq!(
            run(|c| dispatch(c).kill_grace_ms = 2999, |_| {}),
            "PolicyUnsatisfiable killGraceMs"
        );
        assert_eq!(run(|c| dispatch(c).kill_grace_ms = 3000, |_| {}), "accept");
        assert_eq!(
            run(|c| dispatch(c).lease_ms = 0, |_| {}),
            "PolicyUnsatisfiable leaseMs"
        );
    }

    /// The snapshot text of a command with one field changed. The hash stays as it was.
    fn edit_snapshot(c: &mut pb::Command, edit: impl FnOnce(&mut serde_json::Value)) {
        let payload = dispatch(c);
        let mut json: serde_json::Value = serde_json::from_slice(&payload.policy_snapshot).unwrap();
        edit(&mut json);
        payload.policy_snapshot = serde_json::to_vec(&json).unwrap();
    }

    fn other_user() -> Uuid {
        Uuid::from_u128(99)
    }

    /// 12A-04: a node whose `node.toml` has no kind refuses every execution, for every profile and
    /// every credential word, and the log names the file. Never read as `shared`.
    #[test]
    fn a_node_without_a_kind_refuses_every_execution() {
        let tmp = TempDir::new();
        let unknown = |change: fn(&mut pb::Command), world: fn(&mut World)| {
            answer(tmp.path(), change, |w| {
                w.kind = Kind::Unknown;
                world(w);
            })
        };
        let refused = "ConsentMissing node.toml";
        assert_eq!(unknown(|_| {}, |_| {}), refused);
        // The control: the same command is taken by a node with a kind.
        assert_eq!(answer(tmp.path(), |_| {}, |_| {}), "accept");
        assert_eq!(
            answer(tmp.path(), |_| {}, |w| w.kind = Kind::Shared),
            "accept"
        );
        // Before the profile, the adapter and the credential word.
        assert_eq!(unknown(|_| {}, |w| w.isolation = false), refused);
        assert_eq!(unknown(|_| {}, |w| w.adapter = false), refused);
        assert_eq!(
            unknown(|c| dispatch(c).credential_injection = "env".into(), |_| {}),
            refused
        );
        // Also where the command does not parse as a snapshot: the kind says no first.
        assert_eq!(
            unknown(|c| dispatch(c).policy_snapshot = b"{".to_vec(), |_| {}),
            refused
        );
        assert_eq!(
            unknown(|c| dispatch(c).credential_injection.clear(), |_| {}),
            refused
        );
        // What comes before the owner stays before it.
        assert_eq!(unknown(|_| {}, |w| w.seen = true), "seen");
        assert_eq!(unknown(|_| {}, |w| w.now = i64::MAX), "DeadlineExceeded -");
        assert_eq!(unknown(|_| {}, |w| w.full = true), "Capacity -");
        // An envelope that does not parse has no event, with a kind or without.
        assert_eq!(
            unknown(|c| c.authorization = None, |_| {}),
            "ignore authorization"
        );
    }

    /// 12A-01 to 12A-03, 12A-05: a personal node takes the work of its owner only. A snapshot
    /// that does not parse names its submitter, and a hash that does not match changes nothing.
    #[test]
    fn a_personal_node_takes_the_work_of_its_owner_only() {
        let tmp = TempDir::new();
        let on = |kind: Kind, change: &dyn Fn(&mut pb::Command)| {
            answer(tmp.path(), change, |w| w.kind = kind)
        };
        let owned = Kind::Personal(OWNER);
        let refused = "ConsentMissing submitterUserId";
        assert_eq!(on(owned, &|_| {}), "accept");
        // Another user, through the parsed snapshot.
        assert_eq!(on(Kind::Personal(other_user()), &|_| {}), refused);
        // The nil UUID is no owner, whoever submits.
        assert_eq!(on(Kind::Personal(Uuid::nil()), &|_| {}), refused);
        // `None`: the field is left out.
        let values: [(&str, Option<serde_json::Value>); 7] = [
            ("missing", None),
            ("null", Some(serde_json::Value::Null)),
            ("empty", Some("".into())),
            ("nil", Some(Uuid::nil().to_string().into())),
            ("not a UUID", Some("zz9".into())),
            ("a number", Some(7.into())),
            ("another user", Some(other_user().to_string().into())),
        ];
        for (what, value) in values {
            let edit = |c: &mut pb::Command| {
                edit_snapshot(c, |j| match &value {
                    Some(value) => j["submitterUserId"] = value.clone(),
                    None => drop(j.as_object_mut().unwrap().remove("submitterUserId")),
                })
            };
            // The hash is that of the old text: the refusal does not wait for a hash check.
            assert_eq!(on(owned, &edit), refused, "{what}");
            // On a node with no owner, the owner check does not apply: the text is only bad.
            assert_eq!(on(Kind::Shared, &edit), "SnapshotInvalid -", "{what}");
        }
        // The right owner, and a text that its hash does not cover any more: only a bad snapshot.
        let changed =
            |c: &mut pb::Command| edit_snapshot(c, |j| j["limits"]["memoryMb"] = 1.into());
        assert_eq!(on(owned, &changed), "SnapshotInvalid -");
        assert_eq!(on(Kind::Shared, &changed), "SnapshotInvalid -");
        // Text that is no JSON object has no field to read: the old reason stands.
        for text in [&b"{"[..], b"[]", b"null", b""] {
            let got = on(owned, &|c| dispatch(c).policy_snapshot = text.to_vec());
            assert_eq!(got, "SnapshotInvalid -", "{text:?}");
        }
        // A node with an owner who is the submitter takes work in every credential check below.
        assert_eq!(
            on(owned, &|c| dispatch(c).credential_injection =
                "relay".into()),
            "accept"
        );
    }

    /// 12A-08, 12A-09, 12A-12: only `relay` passes, in both profiles. The refusal names the field
    /// and never the value.
    #[test]
    fn only_relay_passes_the_credential_check_in_both_profiles() {
        let tmp = TempDir::new();
        let injected = |isolation: &'static str, word: &str| {
            let order = testing::Order {
                isolation,
                ..Default::default()
            };
            answer(
                tmp.path(),
                |c| {
                    *c = testing::order(1, &order);
                    dispatch(c).credential_injection = word.to_owned();
                },
                |w| w.image = isolation == "container",
            )
        };
        for isolation in ["process", "container"] {
            assert_eq!(injected(isolation, "relay"), "accept", "{isolation}");
            for word in ["env", "", "file", "RELAY", "relay ", "Relay", "relay\0"] {
                let got = injected(isolation, word);
                assert_eq!(
                    got, "AdapterUnavailable credentialInjection",
                    "{isolation} {word:?}"
                );
            }
        }
        // The same on a shared node: the owner check does not apply, the word check does.
        let shared = answer(
            tmp.path(),
            |c| dispatch(c).credential_injection = "env".into(),
            |w| w.kind = Kind::Shared,
        );
        assert_eq!(shared, "AdapterUnavailable credentialInjection");
        // Another unknown word of the same branch is still no refusal: nothing can be told.
        let got = answer(
            tmp.path(),
            |c| {
                c.authorization
                    .as_mut()
                    .unwrap()
                    .actor
                    .as_mut()
                    .unwrap()
                    .r#type = "robot".into()
            },
            |_| {},
        );
        assert_eq!(got, "ignore authorization.actor.type");
        // An empty word with a missing field before it in the conversion stays an `Ignore`.
        let got = answer(
            tmp.path(),
            |c| {
                dispatch(c).workspace = None;
                dispatch(c).credential_injection.clear();
            },
            |_| {},
        );
        assert_eq!(got, "ignore workspace");
    }

    /// The owner is checked before the credential word, and that before the profile.
    #[test]
    fn the_owner_comes_before_the_credential_word_and_that_before_the_profile() {
        let tmp = TempDir::new();
        let env: fn(&mut pb::Command) = |c| dispatch(c).credential_injection = "env".into();
        let empty: fn(&mut pb::Command) = |c| dispatch(c).credential_injection.clear();
        let no_profile = |w: &mut World| w.isolation = false;
        let stranger = |w: &mut World| w.kind = Kind::Personal(other_user());
        let wrong = "ConsentMissing submitterUserId";
        for change in [env, empty] {
            // Wrong owner, bad word, no profile: the owner.
            let got = answer(tmp.path(), change, |w| {
                stranger(w);
                no_profile(w);
            });
            assert_eq!(got, wrong);
            // Right owner: the word, before the profile.
            let got = answer(tmp.path(), change, no_profile);
            assert_eq!(got, "AdapterUnavailable credentialInjection");
        }
        // Control: with `relay` the profile is the next refusal.
        let got = answer(tmp.path(), |_| {}, no_profile);
        assert_eq!(got, "IsolationUnavailable -");
        let got = answer(
            tmp.path(),
            |_| {},
            |w| {
                stranger(w);
                no_profile(w);
            },
        );
        assert_eq!(got, wrong);
    }

    #[test]
    fn the_log_names_the_file_and_the_remedy_for_a_node_without_a_kind() {
        let line = log_field(Some(UNKNOWN_KIND));
        assert!(
            line.contains("node.toml") && line.contains("enroll the node again"),
            "{line}"
        );
        assert_eq!(
            log_field(Some("submitterUserId")),
            ": field submitterUserId"
        );
        assert_eq!(
            log_field(Some("credentialInjection")),
            ": field credentialInjection"
        );
        assert_eq!(log_field(None), "");
    }

    /// Through the daemon: an unknown kind ends in `TASK_REJECTED (consent_missing)`, and nothing
    /// is made on disk.
    #[test]
    fn a_node_without_a_kind_answers_with_an_event_and_starts_nothing() {
        use testing::{Node, Options};
        for (kind, told) in [
            (Kind::Unknown, ["rejected consent_missing"]),
            (Kind::Personal(other_user()), ["rejected consent_missing"]),
        ] {
            let node = Node::with(Options {
                kind,
                ..Options::default()
            });
            node.worker("spit(\"$dir/started\", '');");
            node.dispatch(testing::command(1));
            node.wait();
            assert_eq!(node.told(), told);
            assert_eq!(node.states(), ["rejected"]);
            assert!(!node.tmp.path().join("started").exists());
            assert!(!node.tmp.path().join("work").exists());
        }
    }

    #[test]
    fn step_8_compares_whole_segments_as_written_and_resolved() {
        let tmp = TempDir::new();
        let real = tmp.path().canonicalize().unwrap();
        std::fs::create_dir_all(real.join("data/work")).unwrap();
        symlink(real.join("data"), real.join("alias")).unwrap();
        let work = real.join("alias/work");
        let name = work.join("e-1");
        let text = |p: PathBuf| vec![p.to_str().unwrap().to_owned()];
        for hit in [
            name.clone(),
            work.clone(),
            real.join("alias"),
            real.join("data"),
            real.join("data/work/e-1"),
            "/".into(),
        ] {
            assert!(denies(&text(hit.clone()), &name), "{hit:?}");
        }
        for miss in [
            work.join("e-"),
            work.join("e-1/repo"),
            real.join("dat"),
            "/etc".into(),
        ] {
            assert!(!denies(&text(miss.clone()), &name), "{miss:?}");
        }
        assert!(!denies(&["work".into()], &name));
        // Through the whole of `admit`.
        let command = testing::command_denying(1, work.to_str().unwrap());
        let adapter = |_: &AgentFrameworkId| Some(self::adapter());
        let context = Context {
            consent: &|_, _, _| Ok(None),
            worker: Path::new("/opt/wb/wb-worker"),
            variables: &[],
            takes: &|_| Ok(()),
            node_id: NODE,
            kind: Kind::Shared,
            now: (testing::NOW, 0),
            seen: &|_, _, _| false,
            full: false,
            isolation: &|_| true,
            adapter: &adapter,
            work: &work,
        };
        assert!(matches!(
            admit(command, &context),
            Verdict::Reject(_, Reason::PolicyUnsatisfiable, Some("filesystem.deny"))
        ));
    }

    #[test]
    fn an_adapter_health_is_kept() {
        let health: AdapterHealth = adapter().health;
        assert_eq!(health.framework_id.as_str(), testing::FRAMEWORK);
    }

    /// Security finding of part C: what `admit` makes of the three spellings, the launcher takes.
    #[test]
    fn the_launcher_takes_what_admission_makes_of_every_spelling() {
        use testing::{Order, order};
        // Not a temporary folder: on Linux that lies below `/tmp`, which no entry may touch.
        let program = std::env::current_exe().unwrap().canonicalize().unwrap();
        let tmp = TempDir::beside_the_tests();
        let root = tmp.path().canonicalize().unwrap();
        for file in ["repo/secret", "ref/secret"] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        let base = root.to_str().unwrap();
        for spelling in ["ref/", "/ref", "./ref"].map(|tail| format!("{base}/{tail}")) {
            let launch = std::rc::Rc::default();
            let got = answer(
                &root.join("data/work"),
                |c| {
                    let order_with = Order {
                        read_only: vec![spelling.clone()],
                        deny: vec![
                            format!("{spelling}/secret"),
                            "/work/repo/./secret".to_owned(),
                        ],
                        ..Order::default()
                    };
                    *c = order(1, &order_with);
                    let workspace = dispatch(c).workspace.as_mut().unwrap();
                    workspace.repo_path = Some(format!("{base}/repo"));
                },
                |w| w.launch = std::rc::Rc::clone(&launch),
            );
            assert_eq!(got, "accept", "{spelling}");
            let launch = launch.borrow();
            let checked = crate::sandbox::check(launch.as_ref().expect(&spelling), &program);
            assert_eq!(checked, Ok(()), "{spelling}");
        }
    }

    /// What `admit` answers for a command of `container` with these lists, and an adapter with an
    /// image.
    fn contained(root: &Path, deny: &[&str], read_only: &[&str]) -> String {
        let order = testing::Order {
            isolation: "container",
            deny: deny.iter().map(|&p| p.to_owned()).collect(),
            read_only: read_only.iter().map(|&p| p.to_owned()).collect(),
            ..Default::default()
        };
        answer(
            &root.join("work"),
            |c| {
                *c = testing::order(1, &order);
                let repo = root.join("repo").display().to_string();
                dispatch(c).workspace.as_mut().unwrap().repo_path = Some(repo);
            },
            |w| {
                w.image = true;
                // The check of the launcher of `process` is not asked for a container.
                w.takes = Some("launcher");
            },
        )
    }

    /// Rule 5 of the ignored files, through admission with the real consent: the field and the
    /// reason are those of a policy that cannot be met, and the blocked list still comes first.
    #[test]
    fn a_read_only_entry_at_above_or_below_the_source_is_unsatisfiable() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
        let tmp = TempDir::beside_the_tests();
        let root = tmp.path().canonicalize().unwrap();
        for folder in ["data", "home/.ssh", "work/repo/sub", "work/ref"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let (data, home, work) = (root.join("data"), root.join("home"), root.join("work"));
        let (repo, sub) = (work.join("repo"), work.join("repo/sub"));
        // Links to the source and to the folder that holds it: an entry with a link in it is
        // refused before rule 5, with the same field.
        symlink(&repo, work.join("ref/to-repo")).unwrap();
        symlink(&work, work.join("ref/to-work")).unwrap();
        let user = std::fs::metadata(&data).unwrap().uid();
        let project = dispatch(&mut testing::command(1)).project_id.clone();
        let grant = format!(
            "[project.{project}]\npath = \"{}\"\ngranted_at = \"2026-12-25T00:00:00.000000Z\"\n\
             user = {user}\nscope = \"policy\"\n",
            work.display()
        );
        std::fs::write(data.join("grants.toml"), grant).unwrap();
        for (path, mode) in [(data.clone(), 0o700), (data.join("grants.toml"), 0o600)] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        let answered = |source: &Path, entry: &Path| {
            let order = testing::Order {
                read_only: vec![entry.display().to_string()],
                ..Default::default()
            };
            answer(
                &root.join("data/work"),
                |c| {
                    *c = testing::order(1, &order);
                    let source = source.display().to_string();
                    dispatch(c).workspace.as_mut().unwrap().repo_path = Some(source);
                },
                |w| w.node = Some((data.clone(), home.clone())),
            )
        };
        let unsatisfiable = "PolicyUnsatisfiable filesystem.readOnly";
        for (source, entry) in [
            (&repo, repo.clone()),
            (&sub, repo.clone()),
            (&repo, sub.clone()),
            (&repo, work.clone()),
            (&repo, work.join("ref/to-repo")),
            (&sub, work.join("ref/to-work")),
        ] {
            assert_eq!(
                answered(source, &entry),
                unsatisfiable,
                "{source:?} {entry:?}"
            );
        }
        assert_eq!(answered(&repo, &work.join("ref")), "accept");
        // 10C-12: an entry on the always-blocked list is missing its consent, also when it holds
        // the source.
        for entry in [home.join(".ssh"), root.clone()] {
            let got = answered(&repo, &entry);
            assert_eq!(got, "ConsentMissing filesystem.readOnly", "{entry:?}");
        }
    }

    /// WB-010 part D, 1.4: an image runs in `container`, a program of the machine never there.
    #[test]
    fn the_profile_and_the_kind_of_the_adapter_must_match() {
        let tmp = TempDir::beside_the_tests();
        assert_eq!(contained(tmp.path(), &[], &[]), "accept");
        let order = testing::Order {
            isolation: "container",
            ..Default::default()
        };
        let program = answer(tmp.path(), |c| *c = testing::order(1, &order), |_| {});
        assert_eq!(program, "AdapterUnavailable -");
        let image = answer(tmp.path(), |_| {}, |w| w.image = true);
        assert_eq!(image, "AdapterUnavailable -");
    }

    /// 10C-12 for `container`, with the real check of the consent. `d_consent` of `wb-acceptance`
    /// cannot reach it: an image is offered only after a probe against a runtime.
    #[test]
    fn a_container_that_opens_a_blocked_path_has_no_consent_although_a_grant_covers_it() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        let tmp = TempDir::beside_the_tests();
        let root = tmp.path().canonicalize().unwrap();
        for folder in ["data", "home/.ssh/repo", "home/.sshx"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let (data, home) = (root.join("data"), root.join("home"));
        // The grant covers the whole file system, so only the blocked list can refuse.
        let user = std::fs::metadata(&data).unwrap().uid();
        let project = dispatch(&mut testing::command(1)).project_id.clone();
        let grant = format!(
            "[project.{project}]\npath = \"/\"\ngranted_at = \"2026-12-25T00:00:00.000000Z\"\n\
             user = {user}\nscope = \"policy\"\n"
        );
        std::fs::write(data.join("grants.toml"), grant).unwrap();
        for (path, mode) in [(data.clone(), 0o700), (data.join("grants.toml"), 0o600)] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        let answered = |repo: &Path, read_only: &[&Path]| {
            let order = testing::Order {
                isolation: "container",
                read_only: read_only.iter().map(|p| p.display().to_string()).collect(),
                ..Default::default()
            };
            answer(
                &root.join("work"),
                |c| {
                    *c = testing::order(1, &order);
                    let repo = repo.display().to_string();
                    dispatch(c).workspace.as_mut().unwrap().repo_path = Some(repo);
                },
                |w| {
                    w.image = true;
                    w.node = Some((data.clone(), home.clone()));
                },
            )
        };
        let (ssh, beside) = (home.join(".ssh"), home.join(".sshx"));
        let got = answered(&beside, &[&ssh]);
        assert_eq!(got, "ConsentMissing filesystem.readOnly");
        let got = answered(&ssh.join("repo"), &[]);
        assert_eq!(got, "ConsentMissing workspace.repoPath");
        // Control: with a path beside the list the consent passes. A container then refuses the
        // entry for its own reason, and takes the command without it.
        let got = answered(&beside, &[&beside]);
        assert_eq!(got, "PolicyUnsatisfiable filesystem.readOnly");
        assert_eq!(answered(&beside, &[]), "accept");
    }

    /// WB-010 part D, 1.4: what a container cannot enforce is refused.
    #[test]
    fn each_entry_that_a_container_cannot_enforce_is_refused() {
        // Not below `/tmp` or `/var`, which the extra rule itself refuses.
        let tmp = TempDir::beside_the_tests();
        let root = tmp.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("repo")).unwrap();
        std::fs::write(root.join("repo/.env"), "x").unwrap();
        let repo_entry = root.join("repo/.env").display().to_string();
        let list = "PolicyUnsatisfiable filesystem.readOnly";
        // Also an entry that stands, which `process` would take.
        std::fs::create_dir(root.join("ro")).unwrap();
        let standing = root.join("ro").display().to_string();
        assert_eq!(contained(&root, &[], &[&standing]), list);
        let refused = "PolicyUnsatisfiable filesystem.deny";
        for entry in [
            // A place in the copy, by both of its names.
            repo_entry.as_str(),
            "/work/repo/.env",
            // Refused as in `process`.
            "/usr/share",
            "/work/out",
            // The extra rule.
            "/root",
            "/home",
            "/secret",
            "/etc/shadow",
            "/var/lib/wb-daemon/.ssh",
            "/opt/x",
            "/sys/class",
            "/run/docker.sock",
            "/var/run/docker.sock",
        ] {
            assert_eq!(contained(&root, &[entry], &[]), refused, "{entry}");
        }
        for entry in ["/root/.ssh", "/home/u/.ssh", "/srv/a/b", "/varnish/x"] {
            assert_eq!(contained(&root, &[entry], &[]), "accept", "{entry}");
        }
    }

    /// 1.4: the extra rule looks at the path as written. Where `/home` is a link to `/var/home`,
    /// the resolved path would refuse what the policy may name (`sandbox/deny.rs` tests that the
    /// translation accepts it there).
    #[test]
    fn the_extra_rule_judges_the_path_as_written() {
        assert!(!in_the_image("/home/u/.ssh"));
        assert!(in_the_image("/var/home/u/.ssh"));
        // Rebuilt first: a slash or a `.` more is no other path.
        assert!(!in_the_image("//root/./.ssh/"));
        assert!(in_the_image("/root/."));
    }
}
