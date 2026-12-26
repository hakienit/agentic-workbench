//! What WB-010 part B needs outside the daemon (task B-05): the test feed of contract 10.1, a
//! `DISPATCH_TASK` for it, readers of the spool, `commands.log` and `artifacts/`, and processes.
//!
//! A test signals a pid only after it saw its own data directory in the command line or the
//! environment of that process.

use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use uuid::Uuid;
use wb_domain::policy::{PolicySnapshot, Provider, ShellMode};
use wb_proto::Message as _;
use wb_proto::convert::command_from_proto;
use wb_proto::pb;

const SNAPSHOT: &str = include_str!("../../../wb-domain/tests/fixtures/policy_snapshot.json");

/// The owner of the personal node that `FakePlane` enrolls, and the submitter of every
/// [`Dispatch`]. A node of a real server has the user who minted its token instead.
pub const OWNER: &str = "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a05";

pub fn id() -> String {
    Uuid::now_v7().to_string()
}

// ---- the feed ----

/// A file of mode 0600 to which the test only appends.
pub fn private_file(path: &Path, content: &[u8]) {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
        .unwrap_or_else(|e| panic!("cannot open {}: {e}", path.display()));
    file.write_all(content).expect("write");
}

/// One frame: 4 bytes of big-endian length and the command.
pub fn append(feed: &Path, command: &pb::Command) {
    let body = command.encode_to_vec();
    let mut frame = u32::try_from(body.len()).unwrap().to_be_bytes().to_vec();
    frame.extend(body);
    private_file(feed, &frame);
}

/// One `DISPATCH_TASK`. Every field may be changed before [`Dispatch::command`].
#[derive(Clone)]
pub struct Dispatch {
    pub command_id: String,
    pub execution: String,
    pub fence: u64,
    pub framework: String,
    pub prompt: String,
    pub repo: PathBuf,
    /// Seconds from now; negative: passed.
    pub deadline_in: i64,
    pub timeout_ms: u64,
    pub secret_ref_ids: Vec<String>,
    /// Replaces the hash of the sealed snapshot.
    pub hash: Option<String>,
    pub snapshot: PolicySnapshot,
    pub project: String,
    pub credential_injection: String,
    /// Sent in place of the text of `snapshot`, for a text that does not parse (12A-03). The
    /// hash stays that of `snapshot`.
    pub raw_snapshot: Option<Vec<u8>>,
}

impl Dispatch {
    pub fn new(repo: &Path, prompt: String) -> Dispatch {
        let mut snapshot = PolicySnapshot::from_json(SNAPSHOT.as_bytes()).expect("the fixture");
        snapshot.id = id().parse().expect("an id");
        snapshot.submitter_user_id = OWNER.parse().expect("an id");
        snapshot.credential.provider = Provider::Anthropic;
        snapshot.shell.mode = ShellMode::Allowlist;
        snapshot.shell.allow = vec![vec!["echo".into(), "approved".into()]];
        snapshot.tools.allow = ["fs.read", "fs.write", "shell.exec", "agent.delegate"]
            .map(String::from)
            .to_vec();
        snapshot.tools.deny.clear();
        snapshot.tools.mcp_servers.clear();
        snapshot.subagents.max_depth = 1;
        // The paths of the fixture are not on this machine and in no grant.
        snapshot.filesystem.read_only.clear();
        snapshot.filesystem.deny.clear();
        let execution = id();
        snapshot.agent_execution_id = execution.parse().expect("an id");
        Dispatch {
            command_id: id(),
            execution,
            fence: 1,
            framework: "claude-code".to_owned(),
            prompt,
            repo: repo.to_path_buf(),
            deadline_in: 600,
            timeout_ms: 60_000,
            secret_ref_ids: Vec::new(),
            hash: None,
            snapshot,
            project: id(),
            credential_injection: "relay".to_owned(),
            raw_snapshot: None,
        }
    }

    pub fn command(&self, node_id: &str) -> pb::Command {
        let snapshot = self.snapshot.clone().sealed();
        let structs = |values: Vec<Value>| {
            values
                .into_iter()
                .map(|v| serde_json::from_value(v).expect("a Struct"))
                .collect()
        };
        let (tools, permissions) = projection(&snapshot);
        let mut input = pb::AgentExecutionInput {
            execution_id: self.execution.clone(),
            task_id: id(),
            agent_definition_id: id(),
            prompt: self.prompt.clone(),
            timeout_ms: self.timeout_ms,
            attempt: 1,
            fence: self.fence,
            policy_snapshot_id: snapshot.id.to_string(),
            credential_mode: "api-key".to_owned(),
            agent_definition: Some(pb::AgentDefinitionSpec {
                version: 1,
                framework_id: self.framework.clone(),
                ..Default::default()
            }),
            ..Default::default()
        };
        input.tools = structs(tools);
        input.permissions = structs(permissions);
        let mut command = pb::Command {
            command_id: self.command_id.clone(),
            command_type: pb::CommandType::DispatchTask.into(),
            idempotency_key: self.command_id.clone(),
            node_id: node_id.to_owned(),
            execution_id: Some(self.execution.clone()),
            fence: Some(self.fence),
            authorization: Some(pb::CommandAuthorization {
                actor: Some(pb::Actor {
                    r#type: "user".to_owned(),
                    id: id(),
                }),
                policy_snapshot_id: Some(snapshot.id.to_string()),
                ..Default::default()
            }),
            correlation_id: id(),
            payload: Some(pb::command::Payload::DispatchTask(
                pb::DispatchTaskPayload {
                    input: Some(input),
                    policy_snapshot: snapshot.to_json(),
                    policy_snapshot_hash: self.hash.clone().unwrap_or(snapshot.hash.clone()),
                    secret_ref_ids: self.secret_ref_ids.clone(),
                    workspace: Some(pb::WorkspaceDescriptor {
                        repo_path: Some(self.repo.display().to_string()),
                        ..Default::default()
                    }),
                    lease_ms: 3_000,
                    grace_ms: 3_000,
                    kill_grace_ms: 3_000,
                    credential_injection: "relay".to_owned(),
                    organization_id: id(),
                    workspace_id: id(),
                    project_id: self.project.clone(),
                },
            )),
            ..Default::default()
        };
        let now = std::time::UNIX_EPOCH.elapsed().expect("a clock").as_secs();
        let now = i64::try_from(now).expect("a time");
        command.issued_at.get_or_insert_default().seconds = now - 700;
        command.deadline.get_or_insert_default().seconds = now + self.deadline_in;
        // A broken fixture must not pass for a refusal of the daemon. Checked before the two
        // fields that a test may set to what no command can hold.
        if self.hash.is_none() {
            command_from_proto(command.clone()).expect("the harness builds a valid command");
        }
        if let Some(pb::command::Payload::DispatchTask(payload)) = &mut command.payload {
            payload
                .credential_injection
                .clone_from(&self.credential_injection);
            if let Some(raw) = &self.raw_snapshot {
                payload.policy_snapshot.clone_from(raw);
            }
        }
        command
    }
}

/// The consent of the user for one project and everything below `path`, as `wb-daemon grant`
/// writes it (WB-010-tasks-c.md section 4; the format is that of `grants.rs`).
pub fn grant(data: &Path, project: &str, path: &Path) {
    let path = path.canonicalize().expect("the granted path");
    let user = std::fs::metadata(data).expect("the data directory");
    let user = std::os::unix::fs::MetadataExt::uid(&user);
    let text = format!(
        "[project.{project}]\npath = \"{}\"\ngranted_at = \"2026-12-25T00:00:00.000000Z\"\n\
         user = {user}\nscope = \"policy\"\n",
        path.display()
    );
    private_file(&data.join("grants.toml"), text.as_bytes());
}

/// `tools` and `permissions` of the input by the table of 08 section 3, written here on its own:
/// the control plane computes them, and product code must not check itself. The same
/// table as in `wb-worker/tests/support`.
fn projection(p: &PolicySnapshot) -> (Vec<Value>, Vec<Value>) {
    let (mut tools, mut permissions) = (Vec::new(), Vec::new());
    let mut rule = |resource: &str, target: &str, access: &str, effect: &str| {
        permissions.push(
            json!({"resource": resource, "target": target, "access": access, "effect": effect}),
        );
    };
    for name in &p.tools.allow {
        if p.tools.deny.contains(name)
            || (name == "agent.delegate" && !p.subagents.allowed)
            || (name == "shell.exec" && p.shell.mode == ShellMode::Deny)
        {
            continue;
        }
        let approval = if name == "shell.exec" && p.shell.mode == ShellMode::Approval {
            "required"
        } else {
            "never"
        };
        tools.push(json!({"name": name, "kind": "framework_builtin", "approval": approval}));
        rule("tool", name, "use", "allow");
    }
    if p.shell.mode != ShellMode::Deny {
        let plain = p.shell.allow.iter();
        for argv in plain.filter(|argv| argv.iter().all(|word| !word.contains(' '))) {
            rule("shell", &argv.join(" "), "execute", "allow");
        }
    }
    for entry in &p.network.allow {
        for port in &entry.ports {
            rule(
                "network",
                &format!("{}:{port}", entry.host),
                "connect",
                "allow",
            );
        }
    }
    for access in ["read", "write"] {
        rule("filesystem", "**", access, "allow");
        for path in &p.filesystem.deny {
            rule("filesystem", path, access, "deny");
        }
    }
    for path in &p.filesystem.read_only {
        let denied = |d: &String| Path::new(path).starts_with(d);
        if !p.filesystem.deny.iter().any(denied) {
            rule("filesystem", path, "read", "allow");
        }
    }
    (tools, permissions)
}

// ---- what the daemon wrote ----

/// One stream of the spool. `meta` is `None` for a stream of the daemon.
pub struct Stream {
    pub id: String,
    pub meta: Option<Value>,
    pub events: Vec<pb::PlatformEvent>,
}

/// Every stream, by name (a daemon stream is a boot id of version 7, so by age). The daemon may be
/// writing: a segment is read up to its last whole record.
pub fn streams(data: &Path) -> Vec<Stream> {
    let mut found = Vec::new();
    for entry in entries(&data.join("spool")) {
        let Some(name) = entry.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        // Also the folder of a worker stream before its rename.
        if Uuid::parse_str(name).is_err() {
            continue;
        }
        let meta = std::fs::read(entry.join("meta"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        let mut events = Vec::new();
        for segment in entries(&entry) {
            if segment.extension().is_none_or(|e| e != "seg") {
                continue;
            }
            let bytes = std::fs::read(&segment).unwrap_or_default();
            let mut at = 0;
            while let Some(header) = bytes.get(at..at + 8) {
                let len = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
                let Some(record) = bytes.get(at + 8..at + 8 + len) else {
                    break;
                };
                let Ok(event) = pb::PlatformEvent::decode(record) else {
                    break;
                };
                events.push(event);
                at += 8 + len;
            }
        }
        found.push(Stream {
            id: name.to_owned(),
            meta,
            events,
        });
    }
    found
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    found.sort();
    found
}

/// The whole lines of `commands.log`.
pub fn commands_log(data: &Path) -> Vec<Value> {
    let text = std::fs::read_to_string(data.join("commands.log")).unwrap_or_default();
    text.split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .map(|line| serde_json::from_str(line).expect("a line of commands.log is JSON"))
        .collect()
}

/// Every entry below `dir`, at any depth, without following a link; nothing is opened.
pub fn tree(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for path in entries(&dir) {
            if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
                todo.push(path.clone());
            }
            found.push(path);
        }
    }
    found
}

/// Every regular file below `dir` with its bytes. A link or a FIFO is never opened.
pub fn regular_files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    tree(dir)
        .into_iter()
        .filter(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
        .filter_map(|p| std::fs::read(&p).ok().map(|bytes| (p, bytes)))
        .collect()
}

// ---- processes ----

struct Process {
    pid: u32,
    parent: u32,
    /// Command line and environment as one text.
    text: String,
}

/// Every process that is no zombie. The Linux image of the CI has no `ps`, so there `/proc` is read.
fn processes() -> Vec<Process> {
    if cfg!(target_os = "linux") {
        return entries(Path::new("/proc"))
            .iter()
            .filter_map(|dir| {
                let pid: u32 = dir.file_name()?.to_str()?.parse().ok()?;
                let stat = std::fs::read_to_string(dir.join("stat")).ok()?;
                let mut fields = stat.rsplit_once(") ")?.1.split(' ');
                if fields.next()? == "Z" {
                    return None;
                }
                let parent = fields.next()?.parse().ok()?;
                let mut text = std::fs::read(dir.join("cmdline")).ok()?;
                text.extend(std::fs::read(dir.join("environ")).unwrap_or_default());
                let text = String::from_utf8_lossy(&text).replace('\0', " ");
                Some(Process { pid, parent, text })
            })
            .collect();
    }
    let out = std::process::Command::new("/bin/ps")
        .args(["-axEww", "-o", "pid=,ppid=,stat=,command="])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let (pid, rest) = line.trim_start().split_once(' ')?;
            let (parent, rest) = rest.trim_start().split_once(' ')?;
            let (stat, command) = rest.trim_start().split_once(' ')?;
            if stat.starts_with('Z') {
                return None;
            }
            Some(Process {
                pid: pid.parse().ok()?,
                parent: parent.parse().ok()?,
                text: command.trim_start().to_owned(),
            })
        })
        .collect()
}

/// What a test of part B starts: the daemon, the workers, the fake agent and its child.
fn started_by_a_test(command: &str) -> bool {
    let program = command.split(' ').next().unwrap_or_default();
    let name = program.rsplit('/').next().unwrap_or_default();
    ["wb-daemon", "wb-worker", "fake_worker", "sleep"].contains(&name)
        || name.starts_with("wb-fake-agent")
}

/// Whether this is `<worker> run --id <id> ...` for one of these ids. The daemon calls a worker of
/// Linux `wb-sandbox-worker`, also without a sandbox.
fn worker_of(command: &str, ids: &[String]) -> bool {
    let mut words = command.split(' ');
    let program = words.next().unwrap_or_default();
    let name = program.rsplit('/').next().unwrap_or_default();
    ["wb-sandbox-worker", "wb-worker", "fake_worker"].contains(&name)
        && words.next() == Some("run")
        && words.next() == Some("--id")
        && words.next().is_some_and(|id| ids.iter().any(|i| i == id))
}

/// The workers of these ids. A worker of Linux is not dumpable: nobody reads its environment, so
/// the data directory does not name it. Its arguments do, by its id.
pub fn worker_pids(ids: &[String]) -> Vec<u32> {
    processes()
        .into_iter()
        .filter(|p| worker_of(&p.text, ids))
        .map(|p| p.pid)
        .collect()
}

/// Processes of the test that has the data directory `needle`: those that name it in their command
/// line or environment, and the workers of the streams in its spool. A process of another program
/// that merely names the path (an editor, a shell of the developer) is never taken. A stream that
/// the server has acknowledged can be gone: a test that searches for a worker that has ended names
/// it with [`worker_pids`] as well.
pub fn pids_naming(needle: &Path) -> Vec<u32> {
    let ids: Vec<String> = streams(needle)
        .into_iter()
        .filter_map(|s| Some(s.meta?["workerId"].as_str()?.to_owned()))
        .collect();
    let needle = needle.to_str().expect("UTF-8 path");
    processes()
        .into_iter()
        .filter(|p| {
            (started_by_a_test(&p.text) && p.text.contains(needle)) || worker_of(&p.text, &ids)
        })
        .map(|p| p.pid)
        .collect()
}

/// A zombie is dead: it only waits for its parent to collect it.
pub fn alive(pid: u32) -> bool {
    processes().iter().any(|p| p.pid == pid)
}

/// SIGKILL, only if [`pids_naming`] has the process: a test signals nothing that it did not start.
/// SIGKILL by the builtin of the shell: the CI image has no `/bin/kill`.
fn kill(pid: u32) {
    let _ = std::process::Command::new("/bin/sh")
        .args(["-c", &format!("kill -9 {pid}")])
        .status();
}

pub fn kill_ours(pid: u32, needle: &Path) -> bool {
    let ours = pids_naming(needle).contains(&pid);
    if ours {
        kill(pid);
    }
    ours
}

/// Kills, when dropped, whatever still names the data directory: a failed test leaves no process.
/// Also their children: macOS hides the environment of a system program such as `sleep`.
pub struct Sweep(pub PathBuf);

impl Drop for Sweep {
    fn drop(&mut self) {
        // Twice: a worker can start another between the listing and the kill.
        for _ in 0..2 {
            let ours = pids_naming(&self.0);
            // Listed while the parents live.
            let children: Vec<u32> = processes()
                .into_iter()
                .filter(|p| ours.contains(&p.parent) && !ours.contains(&p.pid))
                .map(|p| p.pid)
                .collect();
            for pid in ours {
                kill_ours(pid, &self.0);
            }
            for pid in children {
                kill(pid);
            }
        }
    }
}
