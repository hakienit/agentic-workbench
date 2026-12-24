//! The frames between daemon and worker (docs/p0/04 section 4): a 4-byte big-endian length, then one
//! `WorkerIpc`. Nothing of a refused frame is ever printed: an error names a field.

use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use uuid::Uuid;
use wb_domain::ids::{
    AgentExecutionId, NodeId, OrganizationId, ProjectId, StreamId, WorkerId, WorkflowRunId,
    WorkflowTaskId, WorkspaceId,
};
use wb_proto::Message as _;
use wb_proto::pb;

use crate::process::Reason;

pub const IPC_VERSION: u32 = 1;
const MAX_FRAME: usize = 4 * 1024 * 1024;

pub type Frame = pb::worker_ipc::Frame;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    /// The daemon closed the pipe, also inside a frame.
    Eof,
    /// Too long, not a `WorkerIpc`, or without content.
    Bad,
}

pub fn read_frame(from: &mut impl Read) -> Result<Frame, FrameError> {
    let mut length = [0; 4];
    from.read_exact(&mut length).map_err(|_| FrameError::Eof)?;
    let length = u32::from_be_bytes(length) as usize;
    if length > MAX_FRAME {
        return Err(FrameError::Bad);
    }
    let mut body = vec![0; length];
    from.read_exact(&mut body).map_err(|_| FrameError::Eof)?;
    pb::WorkerIpc::decode(body.as_slice())
        .ok()
        .and_then(|m| m.frame)
        .ok_or(FrameError::Bad)
}

pub fn encode_frame(frame: Frame) -> Vec<u8> {
    let body = pb::WorkerIpc { frame: Some(frame) }.encode_to_vec();
    // What the worker writes is far below 4 GiB.
    let mut out = (body.len() as u32).to_be_bytes().to_vec();
    out.extend(body);
    out
}

/// What every event of the run carries (2.3).
#[derive(Clone, Copy)]
pub struct Ids {
    pub organization: OrganizationId,
    pub workspace: WorkspaceId,
    pub project: ProjectId,
    pub run: WorkflowRunId,
    pub task: WorkflowTaskId,
    pub execution: AgentExecutionId,
    pub node: NodeId,
    pub worker: WorkerId,
    pub stream: StreamId,
    pub fence: u64,
}

/// A `Start` whose envelope can be built. The rest of the input is checked later, when a failure can
/// be an event.
pub struct Start {
    pub ids: Ids,
    pub input: pb::AgentExecutionInput,
    pub policy_snapshot: Vec<u8>,
    pub policy_snapshot_hash: String,
    pub egress_proxy_url: String,
    pub sandbox_check_paths: Vec<String>,
    pub sandbox_check_address: String,
    pub grace: Duration,
    pub kill_grace: Duration,
    pub workspace: PathBuf,
}

/// Only the canonical form, so that the id in an event is the id that was sent.
fn id(text: &str, field: &'static str) -> Result<Uuid, &'static str> {
    Uuid::parse_str(text)
        .ok()
        .filter(|u| u.to_string() == text)
        .ok_or(field)
}

/// The error is the name of the field, never its value.
pub fn parse_start(s: pb::IpcStart) -> Result<Start, &'static str> {
    if s.ipc_version != IPC_VERSION {
        return Err("ipc_version");
    }
    let input = s.input.ok_or("input")?;
    id(&input.agent_definition_id, "input.agent_definition_id")?;
    id(&input.policy_snapshot_id, "input.policy_snapshot_id")?;
    let ids = Ids {
        organization: OrganizationId::from_uuid(id(&s.organization_id, "organization_id")?),
        workspace: WorkspaceId::from_uuid(id(&s.workspace_id, "workspace_id")?),
        project: ProjectId::from_uuid(id(&s.project_id, "project_id")?),
        run: WorkflowRunId::from_uuid(id(&s.correlation_id, "correlation_id")?),
        task: WorkflowTaskId::from_uuid(id(&input.task_id, "input.task_id")?),
        execution: AgentExecutionId::from_uuid(id(&input.execution_id, "input.execution_id")?),
        node: NodeId::from_uuid(id(&s.node_id, "node_id")?),
        worker: WorkerId::from_uuid(id(&s.worker_id, "worker_id")?),
        stream: StreamId::from_uuid(id(&s.stream_id, "stream_id")?),
        fence: input.fence,
    };
    if !(1..=i64::MAX as u64).contains(&ids.fence) {
        return Err("input.fence");
    }
    if s.grace_ms == 0 {
        return Err("grace_ms");
    }
    if s.kill_grace_ms == 0 {
        return Err("kill_grace_ms");
    }
    let workspace = PathBuf::from(&input.workspace_path);
    if !workspace.is_absolute() {
        return Err("input.workspace_path");
    }
    Ok(Start {
        ids,
        workspace,
        input,
        policy_snapshot: s.policy_snapshot,
        policy_snapshot_hash: s.policy_snapshot_hash,
        egress_proxy_url: s.egress_proxy_url,
        sandbox_check_paths: s.sandbox_check_paths,
        sandbox_check_address: s.sandbox_check_address,
        grace: Duration::from_millis(s.grace_ms),
        kill_grace: Duration::from_millis(s.kill_grace_ms),
    })
}

/// The closed vocabulary of 04 section 4.2, with the times of the ladder.
pub fn parse_cancel(c: &pb::IpcCancel) -> Option<(Reason, Duration, Duration)> {
    let reason = match c.reason.as_str() {
        "user" => Reason::User,
        "timeout" => Reason::Timeout,
        "node_shutdown" => Reason::Shutdown,
        _ => return None,
    };
    Some((
        reason,
        Duration::from_millis(c.grace_ms),
        Duration::from_millis(c.kill_grace_ms),
    ))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn u(n: u128) -> String {
        Uuid::from_u128(n).to_string()
    }

    pub fn start() -> pb::IpcStart {
        pb::IpcStart {
            ipc_version: 1,
            worker_id: u(0xa1),
            stream_id: u(0xa2),
            node_id: u(0xa3),
            correlation_id: u(0xa4),
            organization_id: u(0xa5),
            workspace_id: u(0xa6),
            project_id: u(0xa7),
            grace_ms: 3000,
            kill_grace_ms: 3000,
            input: Some(pb::AgentExecutionInput {
                execution_id: u(0xb1),
                task_id: u(0xb2),
                agent_definition_id: u(0xb3),
                policy_snapshot_id: u(0xb4),
                fence: 1,
                workspace_path: "/w".into(),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn a_start_is_refused_by_the_name_of_the_field() {
        assert!(parse_start(start()).is_ok());
        type Change = fn(&mut pb::IpcStart);
        fn input(s: &mut pb::IpcStart) -> &mut pb::AgentExecutionInput {
            s.input.as_mut().unwrap()
        }
        let cases: [(&str, Change); 17] = [
            ("ipc_version", |s| s.ipc_version = 2),
            ("input", |s| s.input = None),
            ("organization_id", |s| s.organization_id.clear()),
            ("workspace_id", |s| s.workspace_id = "x".into()),
            ("project_id", |s| {
                s.project_id = "ABCDEF00-0000-0000-0000-000000000000".into()
            }),
            ("correlation_id", |s| {
                s.correlation_id = u(1).replace('-', "")
            }),
            ("node_id", |s| s.node_id = format!("{{{}}}", u(1))),
            ("worker_id", |s| s.worker_id = format!("urn:uuid:{}", u(1))),
            ("stream_id", |s| s.stream_id.clear()),
            ("input.task_id", |s| input(s).task_id.clear()),
            ("input.execution_id", |s| input(s).execution_id.clear()),
            ("input.agent_definition_id", |s| {
                input(s).agent_definition_id.clear()
            }),
            ("input.policy_snapshot_id", |s| {
                input(s).policy_snapshot_id.clear()
            }),
            ("input.fence", |s| input(s).fence = 0),
            ("grace_ms", |s| s.grace_ms = 0),
            ("kill_grace_ms", |s| s.kill_grace_ms = 0),
            ("input.workspace_path", |s| {
                input(s).workspace_path = "w".into()
            }),
        ];
        for (field, change) in cases {
            let mut s = start();
            change(&mut s);
            assert_eq!(parse_start(s).err(), Some(field));
        }
        let mut s = start();
        input(&mut s).workspace_path.clear();
        assert_eq!(parse_start(s).err(), Some("input.workspace_path"));
    }

    #[test]
    fn a_frame_round_trips_and_a_bad_one_is_told_apart_from_the_end() {
        let bytes = encode_frame(Frame::Start(start()));
        let mut two = [bytes.clone(), bytes.clone()].concat();
        let mut from = two.as_slice();
        for _ in 0..2 {
            assert!(read_frame(&mut from) == Ok(Frame::Start(start())));
        }
        assert!(read_frame(&mut from) == Err(FrameError::Eof));
        two.truncate(bytes.len() - 1);
        assert!(read_frame(&mut two.as_slice()) == Err(FrameError::Eof));
        // Above the limit: refused from the length alone, with no byte of a body there.
        let long = (MAX_FRAME as u32 + 1).to_be_bytes();
        assert!(read_frame(&mut long.as_slice()) == Err(FrameError::Bad));
        for bad in [&[0, 0, 0, 0][..], &[0, 0, 0, 2, 0xff, 0xff]] {
            assert!(read_frame(&mut { bad }) == Err(FrameError::Bad));
        }
    }

    #[test]
    fn a_cancel_has_one_of_three_reasons() {
        let cancel = |reason: &str| {
            parse_cancel(&pb::IpcCancel {
                reason: reason.into(),
                grace_ms: 5,
                kill_grace_ms: 7,
            })
        };
        for (text, reason) in [
            ("user", Reason::User),
            ("timeout", Reason::Timeout),
            ("node_shutdown", Reason::Shutdown),
        ] {
            let (got, grace, kill_grace) = cancel(text).unwrap();
            assert!(got == reason);
            assert_eq!((grace.as_millis(), kill_grace.as_millis()), (5, 7));
        }
        assert!(cancel("output").is_none() && cancel("").is_none());
    }
}
