//! Q-03: the exported `FILE_DESCRIPTOR_SET` of `wb-proto` (A-08 to A-11).
//!
//! The expected lists are written out here from `docs/p0/06` sections 4, 7 and 13 and
//! `docs/p0/04` section 4.2, not derived from the descriptor, so a missing or extra item fails.

use prost::Message;
use prost_types::{DescriptorProto, EnumDescriptorProto, FileDescriptorSet};

const PACKAGE: &str = "workbench.node.v1";

fn fds() -> FileDescriptorSet {
    FileDescriptorSet::decode(wb_proto::FILE_DESCRIPTOR_SET).expect("descriptor decodes")
}

fn messages(fds: &FileDescriptorSet) -> Vec<&DescriptorProto> {
    fds.file
        .iter()
        .filter(|f| f.package() == PACKAGE)
        .flat_map(|f| &f.message_type)
        .collect()
}

fn message<'a>(fds: &'a FileDescriptorSet, name: &str) -> &'a DescriptorProto {
    messages(fds)
        .into_iter()
        .find(|m| m.name() == name)
        .unwrap_or_else(|| panic!("message {name} missing"))
}

fn enum_of<'a>(fds: &'a FileDescriptorSet, name: &str) -> &'a EnumDescriptorProto {
    fds.file
        .iter()
        .filter(|f| f.package() == PACKAGE)
        .flat_map(|f| &f.enum_type)
        .find(|e| e.name() == name)
        .unwrap_or_else(|| panic!("enum {name} missing"))
}

/// Field names and message types of the arms of one oneof, in declaration order.
fn oneof_arms<'a>(m: &'a DescriptorProto, oneof: &str) -> Vec<(&'a str, &'a str)> {
    let idx = m
        .oneof_decl
        .iter()
        .position(|o| o.name() == oneof)
        .unwrap_or_else(|| panic!("oneof {oneof} missing in {}", m.name()));
    let idx = i32::try_from(idx).unwrap();
    m.field
        .iter()
        .filter(|f| f.oneof_index == Some(idx) && !f.proto3_optional())
        .map(|f| (f.name(), f.type_name()))
        .collect()
}

/// `NODE_REGISTERED` -> `NodeRegistered`.
fn pascal(upper_snake: &str) -> String {
    upper_snake
        .split('_')
        .map(|w| w[..1].to_string() + &w[1..].to_lowercase())
        .collect()
}

/// The 28 event types of `docs/p0/06` section 4, in table order.
const EVENT_TYPES: [&str; 28] = [
    "NODE_REGISTERED",
    "NODE_HEARTBEAT",
    "NODE_UNAVAILABLE",
    "TASK_CREATED",
    "TASK_DISPATCHED",
    "TASK_ACCEPTED",
    "TASK_REJECTED",
    "EXECUTION_STARTED",
    "EXECUTION_PROGRESS",
    "EXECUTION_WAITING",
    "EXECUTION_COMPLETED",
    "EXECUTION_FAILED",
    "EXECUTION_CANCELLED",
    "AGENT_STARTED",
    "AGENT_TOOL_CALL",
    "AGENT_DELEGATED",
    "AGENT_COMPLETED",
    "EVIDENCE_CREATED",
    "APPROVAL_REQUIRED",
    "APPROVAL_GRANTED",
    "APPROVAL_REJECTED",
    "WORKFLOW_RUN_STATE_CHANGED",
    "WORKFLOW_TASK_STATE_CHANGED",
    "EXECUTION_LEASE_EXPIRED",
    "WORKER_STARTED",
    "WORKER_EXITED",
    "NODE_AVAILABLE",
    "EVENTS_DISCARDED",
];

const COMMAND_PAYLOADS: [&str; 4] = [
    "DispatchTaskPayload",
    "CancelExecutionPayload",
    "StopWorkerPayload",
    "ResolveApprovalPayload",
];

#[test]
fn a08_rpc_paths_are_exactly_the_five() {
    let fds = fds();
    let services: Vec<_> = fds
        .file
        .iter()
        .filter(|f| f.package() == PACKAGE)
        .flat_map(|f| &f.service)
        .collect();
    assert_eq!(services.len(), 1, "one service in the package");
    let mut paths: Vec<String> = services
        .iter()
        .flat_map(|s| {
            s.method
                .iter()
                .map(move |m| format!("/{PACKAGE}.{}/{}", s.name(), m.name()))
        })
        .collect();
    paths.sort();
    let mut want: Vec<String> = [
        "Enroll",
        "RenewCertificate",
        "Connect",
        "UploadArtifact",
        "FetchSecret",
    ]
    .iter()
    .map(|m| format!("/workbench.node.v1.NodeGateway/{m}"))
    .collect();
    want.sort();
    assert_eq!(paths, want);
    assert!(
        paths
            .iter()
            .all(|p| !p.ends_with("/Poll") && !p.ends_with("/Report")),
        "Poll and Report are reserved names"
    );
}

#[test]
fn a08_no_service_in_the_whole_set_defines_poll_or_report() {
    // Also covers a second service added in another file.
    for s in fds().file.iter().flat_map(|f| &f.service) {
        for m in &s.method {
            assert!(
                !matches!(m.name(), "Poll" | "Report"),
                "{}.{}",
                s.name(),
                m.name()
            );
        }
    }
}

#[test]
fn a09_event_type_enum_is_the_28_types_of_06() {
    let fds = fds();
    let e = enum_of(&fds, "EventType");
    assert_eq!(e.value[0].name(), "EVENT_TYPE_UNSPECIFIED");
    assert_eq!(e.value[0].number(), 0);
    let got: Vec<&str> = e
        .value
        .iter()
        .filter(|v| v.number() != 0)
        .map(|v| v.name().strip_prefix("EVENT_TYPE_").expect("prefix"))
        .collect();
    assert_eq!(got, EVENT_TYPES);
}

#[test]
fn a09_one_payload_message_per_event_type_and_heartbeat() {
    let fds = fds();
    let names: Vec<&str> = messages(&fds).iter().map(|m| m.name()).collect();
    let mut payloads = Vec::new();
    for t in EVENT_TYPES {
        if t == "NODE_HEARTBEAT" {
            // Not stored (D-03): the transport message stands in for the payload.
            assert!(names.contains(&"Heartbeat"), "missing Heartbeat");
            assert!(!names.contains(&"NodeHeartbeatPayload"));
        } else {
            let want = format!("{}Payload", pascal(t));
            assert!(names.contains(&want.as_str()), "missing {want}");
            payloads.push(want);
        }
    }
    assert_eq!(payloads.len(), 27);

    // Nothing else is named like a payload: 27 event payloads plus the four commands.
    let mut found: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| n.ends_with("Payload"))
        .collect();
    found.sort_unstable();
    let mut want: Vec<&str> = payloads
        .iter()
        .map(String::as_str)
        .chain(COMMAND_PAYLOADS)
        .collect();
    want.sort_unstable();
    assert_eq!(found, want);
}

#[test]
fn a09_platform_event_oneof_carries_exactly_the_27_payloads_in_order() {
    let fds = fds();
    let arms = oneof_arms(message(&fds, "PlatformEvent"), "payload");
    let want: Vec<(String, String)> = EVENT_TYPES
        .iter()
        .filter(|t| **t != "NODE_HEARTBEAT")
        .map(|t| (t.to_lowercase(), format!(".{PACKAGE}.{}Payload", pascal(t))))
        .collect();
    let got: Vec<(String, String)> = arms
        .iter()
        .map(|(n, t)| ((*n).to_string(), (*t).to_string()))
        .collect();
    assert_eq!(got, want);
}

#[test]
fn a10_command_payloads_are_the_four() {
    let fds = fds();
    let names: Vec<&str> = messages(&fds).iter().map(|m| m.name()).collect();
    for c in COMMAND_PAYLOADS {
        assert!(names.contains(&c), "missing {c}");
    }
    let arms = oneof_arms(message(&fds, "Command"), "payload");
    let got: Vec<&str> = arms.iter().map(|(_, t)| *t).collect();
    let want: Vec<String> = COMMAND_PAYLOADS
        .iter()
        .map(|c| format!(".{PACKAGE}.{c}"))
        .collect();
    assert_eq!(got, want);
}

#[test]
fn a10_command_type_has_upload_artifact_with_no_payload_message() {
    let fds = fds();
    let e = enum_of(&fds, "CommandType");
    let got: Vec<&str> = e.value.iter().map(|v| v.name()).collect();
    assert_eq!(
        got,
        [
            "COMMAND_TYPE_UNSPECIFIED",
            "COMMAND_TYPE_DISPATCH_TASK",
            "COMMAND_TYPE_CANCEL_EXECUTION",
            "COMMAND_TYPE_STOP_WORKER",
            "COMMAND_TYPE_RESOLVE_APPROVAL",
            "COMMAND_TYPE_UPLOAD_ARTIFACT",
        ]
    );
    let names: Vec<&str> = messages(&fds).iter().map(|m| m.name()).collect();
    assert!(!names.contains(&"UploadArtifactPayload"));
    let arms = oneof_arms(message(&fds, "Command"), "payload");
    assert!(arms.iter().all(|(n, _)| !n.contains("upload_artifact")));
}

#[test]
fn a11_worker_ipc_has_the_frames_of_04() {
    let fds = fds();
    let arms = oneof_arms(message(&fds, "WorkerIpc"), "frame");
    let got: Vec<(&str, &str)> = arms;
    assert_eq!(
        got,
        [
            ("hello", ".workbench.node.v1.IpcHello"),
            ("start", ".workbench.node.v1.IpcStart"),
            ("cancel", ".workbench.node.v1.IpcCancel"),
            ("resolve_approval", ".workbench.node.v1.IpcResolveApproval"),
            ("event", ".workbench.node.v1.PlatformEvent"),
        ]
    );
}

#[test]
fn a11_worker_ipc_has_only_the_one_oneof_and_no_other_field() {
    let fds = fds();
    let m = message(&fds, "WorkerIpc");
    assert_eq!(m.oneof_decl.len(), 1);
    assert_eq!(m.field.len(), 5);
}

/// D41: `build.rs` lists the proto files by hand, so a new `.proto` file under
/// `proto/workbench/node/v1` would be left out of the descriptor, the lint (A-07), the
/// breaking check (A-12) and these tests without any failure. Compare the directory with
/// the descriptor.
#[test]
fn d41_proto_files_on_disk_are_exactly_the_files_of_the_descriptor() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../proto/workbench/node/v1");
    let mut on_disk: Vec<String> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot list {}: {e}", dir.display()))
        .map(|e| e.expect("dir entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "proto"))
        .map(|p| {
            format!(
                "workbench/node/v1/{}",
                p.file_name().unwrap().to_string_lossy()
            )
        })
        .collect();
    on_disk.sort();
    assert!(
        !on_disk.is_empty(),
        "no .proto file found in {}",
        dir.display()
    );

    let fds = fds();
    let mut in_set: Vec<String> = fds
        .file
        .iter()
        .filter(|f| f.package() == PACKAGE)
        .map(|f| f.name().to_string())
        .collect();
    in_set.sort();
    assert_eq!(
        on_disk, in_set,
        "a .proto file on disk is missing from FILE_DESCRIPTOR_SET (add it to FILES in build.rs) \
         or the set names a file that is not on disk"
    );
}
