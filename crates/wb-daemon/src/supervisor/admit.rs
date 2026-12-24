//! Accepting an execution (docs/specs/WB-010-tasks.md 10.2). Pure: it writes nothing.

use std::path::{Path, PathBuf};

use uuid::Uuid;
use wb_domain::command::CommandError;
use wb_domain::event::TaskRejectedReason as Reason;
use wb_domain::policy::PolicySnapshot;
use wb_domain::values::{AgentFrameworkId, IsolationProfile};
use wb_proto::convert::{ConvertError, command_from_proto};
use wb_proto::pb;

use super::journal::{self, Entry};
use crate::adapters::Adapter;

/// The smallest `killGraceMs` the daemon can keep.
const MIN_KILL_GRACE_MS: u64 = 3000;

pub struct Context<'a> {
    pub node_id: Uuid,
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
}

/// What an attempt needs of an accepted command.
pub struct Request {
    /// Exactly as received; the daemon fills `workspace_path`.
    pub input: pb::AgentExecutionInput,
    pub snapshot_bytes: Vec<u8>,
    pub snapshot_hash: String,
    pub snapshot: PolicySnapshot,
    /// `None`: the command names a URL, which part B cannot copy.
    pub repo_path: Option<PathBuf>,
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
        return match error {
            ConvertError::Command(
                CommandError::Policy(_)
                | CommandError::PolicyHashMismatch
                | CommandError::SnapshotExecutionMismatch
                | CommandError::SnapshotIdMismatch,
            )
            | ConvertError::Mismatch("input.policySnapshotId" | "input.credentialMode") => {
                reject(Reason::SnapshotInvalid, None)
            }
            // `Command::new` checks this one before step 7 can.
            ConvertError::Command(CommandError::Invalid("leaseMs")) => {
                reject(Reason::PolicyUnsatisfiable, Some("leaseMs"))
            }
            ConvertError::Command(CommandError::Invalid(field))
            | ConvertError::Missing(field)
            | ConvertError::Unspecified(field)
            | ConvertError::Unknown(field)
            | ConvertError::Invalid(field)
            | ConvertError::Mismatch(field) => Verdict::Ignore(field),
            _ => Verdict::Ignore("command"),
        };
    }
    // `command_from_proto` has parsed the same bytes.
    let (Ok(snapshot), Some(input)) = (
        PolicySnapshot::from_json(&raw.policy_snapshot),
        raw.input.clone(),
    ) else {
        return Verdict::Ignore("policySnapshot");
    };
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
    let short = [
        (raw.grace_ms == 0, "graceMs"),
        (raw.kill_grace_ms < MIN_KILL_GRACE_MS, "killGraceMs"),
        (raw.lease_ms == 0, "leaseMs"),
    ];
    if let Some((_, field)) = short.iter().find(|(bad, _)| *bad) {
        return reject(Reason::PolicyUnsatisfiable, Some(field));
    }
    let attempt = ctx.work.join(entry.name());
    if denies(&snapshot.filesystem.deny, &attempt) {
        return reject(Reason::PolicyUnsatisfiable, Some("filesystem.deny"));
    }
    let request = Request {
        input,
        snapshot_hash: raw.policy_snapshot_hash,
        snapshot_bytes: raw.policy_snapshot,
        snapshot,
        repo_path: raw.workspace.and_then(|w| w.repo_path).map(PathBuf::from),
        lease_ms: raw.lease_ms,
        grace_ms: raw.grace_ms,
        kill_grace_ms: raw.kill_grace_ms,
    };
    Verdict::Accept(entry, Box::new((request, adapter)))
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

    use super::*;
    use crate::identity::testing::TempDir;
    use crate::supervisor::testing::{self, NODE};

    fn adapter() -> Adapter {
        Adapter {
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
            (w.adapter && id.as_str() == testing::FRAMEWORK).then(self::adapter)
        };
        let context = Context {
            node_id: NODE,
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
        now: i64,
        seen: bool,
        full: bool,
        isolation: bool,
        adapter: bool,
    }

    impl Default for World {
        fn default() -> World {
            World {
                now: testing::NOW,
                seen: false,
                full: false,
                isolation: true,
                adapter: true,
            }
        }
    }

    fn dispatch(c: &mut pb::Command) -> &mut pb::DispatchTaskPayload {
        match &mut c.payload {
            Some(pb::command::Payload::DispatchTask(p)) => p,
            _ => unreachable!(),
        }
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
            node_id: NODE,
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
}
