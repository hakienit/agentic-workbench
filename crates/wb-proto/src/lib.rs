//! Wire types of package `workbench.node.v1` (docs/p0/06 and docs/p0/04 section 4), generated
//! from `proto/` by `build.rs`. With feature `grpc` the crate also holds the `NodeGateway`
//! service code (`pb::node_gateway_server`, `pb::node_gateway_client`).

pub mod convert;

/// Encode and decode of the `pb` types, for crates without `prost` of their own.
pub use prost::Message;

#[allow(clippy::all, clippy::pedantic, clippy::nursery)]
pub mod pb {
    include!(concat!(env!("OUT_DIR"), "/workbench.node.v1.rs"));
    include!(concat!(env!("OUT_DIR"), "/workbench.node.v1.serde.rs"));
}

/// Encoded `google.protobuf.FileDescriptorSet` of `proto/`, imports included, no source info.
pub const FILE_DESCRIPTOR_SET: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/workbench.fds.bin"));

// Messages that hold a secret: prost's derived Debug is skipped in build.rs; these never print it.
impl std::fmt::Debug for pb::EnrollRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnrollRequest")
            .field("token_secret", &"[REDACTED]")
            .field("csr_der_len", &self.csr_der.len())
            .field("node_info", &self.node_info)
            .finish()
    }
}

impl std::fmt::Debug for pb::FetchSecretResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FetchSecretResponse")
            .field("secret_ref_id", &self.secret_ref_id)
            .field("value", &"[REDACTED]")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost::Message;
    use prost_types::{DescriptorProto, FileDescriptorSet};

    fn fds() -> FileDescriptorSet {
        FileDescriptorSet::decode(FILE_DESCRIPTOR_SET).expect("descriptor decodes")
    }

    fn messages(fds: &FileDescriptorSet) -> Vec<DescriptorProto> {
        fds.file
            .iter()
            .filter(|f| f.package() == "workbench.node.v1")
            .flat_map(|f| f.message_type.clone())
            .collect()
    }

    fn pascal(upper_snake: &str) -> String {
        upper_snake
            .split('_')
            .map(|w| w[..1].to_string() + &w[1..].to_lowercase())
            .collect()
    }

    #[test]
    fn rpc_paths_are_the_five() {
        let fds = fds();
        let mut paths: Vec<String> = fds
            .file
            .iter()
            .filter(|f| f.package() == "workbench.node.v1")
            .flat_map(|f| {
                f.service.iter().flat_map(move |s| {
                    s.method
                        .iter()
                        .map(move |m| format!("/workbench.node.v1.{}/{}", s.name(), m.name()))
                })
            })
            .collect();
        paths.sort();
        let mut want: Vec<String> = [
            "Connect",
            "Enroll",
            "FetchSecret",
            "RenewCertificate",
            "UploadArtifact",
        ]
        .iter()
        .map(|m| format!("/workbench.node.v1.NodeGateway/{m}"))
        .collect();
        want.sort();
        assert_eq!(paths, want);
    }

    #[test]
    fn one_payload_per_event_type() {
        let fds = fds();
        let msgs = messages(&fds);
        let names: Vec<&str> = msgs.iter().map(|m| m.name()).collect();
        let event_type = fds
            .file
            .iter()
            .flat_map(|f| f.enum_type.iter())
            .find(|e| e.name() == "EventType")
            .unwrap();
        // 28 types plus UNSPECIFIED.
        assert_eq!(event_type.value.len(), 29);
        let mut payloads = 0;
        for v in event_type.value.iter().filter(|v| v.number() != 0) {
            let upper = v.name().strip_prefix("EVENT_TYPE_").unwrap();
            let want = if upper == "NODE_HEARTBEAT" {
                "Heartbeat".to_string()
            } else {
                payloads += 1;
                format!("{}Payload", pascal(upper))
            };
            assert!(names.contains(&want.as_str()), "missing {want}");
        }
        assert_eq!(payloads, 27);
        let command = [
            "DispatchTask",
            "CancelExecution",
            "StopWorker",
            "ResolveApproval",
        ]
        .map(|n| format!("{n}Payload"));
        let total = names.iter().filter(|n| n.ends_with("Payload")).count();
        // Every message ending in Payload is an event payload or one of the four command payloads.
        assert_eq!(total, 27 + 4);
        for c in &command {
            assert!(names.contains(&c.as_str()), "missing {c}");
        }
        assert!(!names.contains(&"UploadArtifactPayload"));
    }

    #[test]
    fn command_type_has_upload_artifact() {
        let fds = fds();
        let e = fds
            .file
            .iter()
            .flat_map(|f| f.enum_type.iter())
            .find(|e| e.name() == "CommandType")
            .unwrap();
        assert!(
            e.value
                .iter()
                .any(|v| v.name() == "COMMAND_TYPE_UPLOAD_ARTIFACT")
        );
    }

    #[test]
    fn worker_ipc_frames_are_the_04_names() {
        let fds = fds();
        let msgs = messages(&fds);
        let ipc = msgs.iter().find(|m| m.name() == "WorkerIpc").unwrap();
        let names: Vec<&str> = ipc.field.iter().map(|f| f.name()).collect();
        assert_eq!(
            names,
            ["hello", "start", "cancel", "resolve_approval", "event"]
        );
    }

    #[test]
    fn no_poll_report_and_no_reserved_field_numbers() {
        let fds = fds();
        for f in fds
            .file
            .iter()
            .filter(|f| f.package() == "workbench.node.v1")
        {
            for m in f.service.iter().flat_map(|s| &s.method) {
                assert!(!matches!(m.name(), "Poll" | "Report"));
            }
            for m in &f.message_type {
                for fld in &m.field {
                    assert!(
                        !(19000..20000).contains(&fld.number()),
                        "{}.{}",
                        m.name(),
                        fld.name()
                    );
                }
            }
        }
    }

    fn event() -> pb::PlatformEvent {
        pb::PlatformEvent {
            event_id: "0195d8a0-0000-7000-8000-000000000001".into(),
            event_type: pb::EventType::ExecutionCancelled as i32,
            schema_version: 1,
            organization_id: "0195d8a0-0000-7000-8000-000000000002".into(),
            stream_id: "0195d8a0-0000-7000-8000-000000000003".into(),
            sequence: 7,
            fence: Some(0),
            occurred_at: Some(pbjson_types::Timestamp {
                seconds: 1_765_000_000,
                nanos: 0,
            }),
            source: Some(pb::EventSource {
                r#type: "worker".into(),
                id: "x".into(),
            }),
            correlation_id: "0195d8a0-0000-7000-8000-000000000004".into(),
            payload: Some(pb::platform_event::Payload::ExecutionCancelled(
                pb::ExecutionCancelledPayload {
                    confirmed: false,
                    final_worker_seq: None,
                },
            )),
            ..Default::default()
        }
    }

    #[test]
    fn wire_round_trip_keeps_presence() {
        let e = event();
        let back = pb::PlatformEvent::decode(e.encode_to_vec().as_slice()).unwrap();
        assert_eq!(back, e);
        // An explicit fence of 0 is present, an absent one is not.
        assert_eq!(back.fence, Some(0));
        assert_eq!(back.workspace_id, None);
    }

    #[test]
    fn json_mapping_is_protobuf_json() {
        // Frozen facts (C3, D8) are asserted on a payload message, the stored form. The envelope
        // JSON is not stored anywhere.
        let p = pb::TaskDispatchedPayload {
            node_id: String::new(),
            attempt: 3,
            command_id: "0195d8a0-0000-7000-8000-000000000005".into(),
            lease_expires_at: Some(pbjson_types::Timestamp {
                seconds: 1_765_000_000,
                nanos: 0,
            }),
        };
        let v = serde_json::to_value(&p).unwrap();
        // lowerCamelCase, uint64 as string, RFC 3339 timestamp with +00:00 (not Z),
        // default value (empty nodeId) omitted.
        assert_eq!(
            v,
            serde_json::json!({
                "attempt": "3",
                "commandId": "0195d8a0-0000-7000-8000-000000000005",
                "leaseExpiresAt": "2025-12-06T05:46:40+00:00",
            })
        );
        let back: pb::TaskDispatchedPayload = serde_json::from_value(v).unwrap();
        assert_eq!(back, p);

        // A proto3 optional is written whenever set, even to 0; absent is omitted.
        let c = pb::ExecutionCancelledPayload {
            confirmed: false,
            final_worker_seq: Some(0),
        };
        let v = serde_json::to_value(c).unwrap();
        assert_eq!(v, serde_json::json!({ "finalWorkerSeq": "0" }));
        let absent = serde_json::to_value(pb::ExecutionCancelledPayload::default()).unwrap();
        assert_eq!(absent, serde_json::json!({}));
    }

    // D10: the two secret-holding messages have no JSON mapping at all.
    #[test]
    fn secret_messages_have_no_json_mapping() {
        use std::marker::PhantomData;
        // Inherent associated consts win over the trait's when the bound holds, so `IS` is true
        // only for a type that implements the serde trait.
        trait Fallback {
            const SER: bool = false;
            const DE: bool = false;
        }
        impl<T> Fallback for T {}
        struct Probe<T>(PhantomData<T>);
        impl<T: serde::Serialize> Probe<T> {
            const SER: bool = true;
        }
        impl<T: serde::de::DeserializeOwned> Probe<T> {
            const DE: bool = true;
        }
        macro_rules! mapping {
            ($t:ty) => {
                (Probe::<$t>::SER, Probe::<$t>::DE)
            };
        }
        // Control: a message that does have the mapping.
        assert_eq!(mapping!(pb::NodeInfo), (true, true));
        assert_eq!(mapping!(pb::EnrollRequest), (false, false));
        assert_eq!(mapping!(pb::FetchSecretResponse), (false, false));

        // The generated serde file names neither type.
        let serde_src = include_str!(concat!(env!("OUT_DIR"), "/workbench.node.v1.serde.rs"));
        assert!(serde_src.contains("for NodeInfo"));
        for ty in ["EnrollRequest", "FetchSecretResponse"] {
            assert!(
                !serde_src.contains(&format!("for {ty}")),
                "serde impl for {ty}"
            );
            assert!(
                !serde_src.contains(&format!("pb::{ty}")),
                "serde reference to {ty}"
            );
        }
    }

    #[test]
    fn debug_never_prints_a_secret() {
        let r = pb::FetchSecretResponse {
            secret_ref_id: "id".into(),
            value: b"s3cr3t".to_vec(),
        };
        let q = pb::EnrollRequest {
            token_secret: "s3cr3t".into(),
            ..Default::default()
        };
        for s in [format!("{r:?}"), format!("{q:?}"), format!("{r:#?}")] {
            assert!(
                s.contains("[REDACTED]") && !s.contains("s3cr3t") && !s.contains("115"),
                "{s}"
            );
        }
    }
}
