//! The `NodeGateway` service. Part A: `Enroll`; `FetchSecret` and `UploadArtifact` refuse
//! (nothing is dispatched before M4); `Connect` is part B and `RenewCertificate` part C.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Instant;

use serde_json::json;
use tonic::codegen::tokio_stream::Empty;
use tonic::transport::server::TlsConnectInfo;
use tonic::{Request, Response, Status, Streaming};
use wb_domain::entity::{ActorType, AuditOutcome};
use wb_proto::pb;
use wb_proto::pb::node_gateway_server::NodeGateway;
use wb_store::audit::NewAudit;

use crate::node_gateway::pki::NodeIdentity;
use crate::node_gateway::{Gateway, NodeConnInfo, enroll};

pub struct Service(pub Arc<Gateway>);

fn peer_ip<T>(req: &Request<T>) -> Option<IpAddr> {
    req.extensions()
        .get::<TlsConnectInfo<NodeConnInfo>>()
        .and_then(|c| c.get_ref().peer)
        .map(|a| a.ip())
}

fn not_dispatched() -> Status {
    Status::permission_denied("not_dispatched")
}

#[tonic::async_trait]
impl NodeGateway for Service {
    type ConnectStream = Empty<Result<pb::ControlMessage, Status>>;

    async fn enroll(
        &self,
        request: Request<pb::EnrollRequest>,
    ) -> Result<Response<pb::EnrollResponse>, Status> {
        let peer = peer_ip(&request);
        enroll::enroll(&self.0, peer, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn renew_certificate(
        &self,
        _: Request<pb::RenewCertificateRequest>,
    ) -> Result<Response<pb::RenewCertificateResponse>, Status> {
        Err(Status::unimplemented("unimplemented"))
    }

    async fn connect(
        &self,
        _: Request<Streaming<pb::DaemonMessage>>,
    ) -> Result<Response<Self::ConnectStream>, Status> {
        Err(Status::unimplemented("unimplemented"))
    }

    async fn upload_artifact(
        &self,
        request: Request<Streaming<pb::ArtifactChunk>>,
    ) -> Result<Response<pb::ArtifactReceipt>, Status> {
        let node = request
            .extensions()
            .get::<NodeIdentity>()
            .map(|n| n.node_id);
        // One line per node and window, so that a node cannot fill the log.
        let key = node.unwrap_or_default();
        if self
            .0
            .refusals
            .reserve(key, "artifact.refused", Instant::now())
        {
            tracing::warn!(kind = "artifact_refused", node_id = ?node, "no execution was sent to this node");
        }
        Err(not_dispatched())
    }

    async fn fetch_secret(
        &self,
        request: Request<pb::FetchSecretRequest>,
    ) -> Result<Response<pb::FetchSecretResponse>, Status> {
        // The layer put the identity there; it is absent only with the check switched off.
        if let Some(node) = request.extensions().get::<NodeIdentity>() {
            let rec = NewAudit {
                // ponytail: `wb-store` has no reader of a node by id without a user; part B adds it
                // with the accept check, and this record gets the node's organization then.
                organization_id: None,
                actor_type: ActorType::Node,
                actor_id: Some(node.node_id),
                action: "secret.denied",
                target_type: "execution_node",
                target_id: Some(node.node_id.to_string()),
                outcome: AuditOutcome::Denied,
                correlation_id: None,
                details: json!({ "reason": "not_dispatched" }),
                client_ip: peer_ip(&request),
            };
            self.0
                .record_refusal(node.node_id, "secret.denied", &rec)
                .await
                .map_err(|e| {
                    tracing::error!(kind = "audit_failed", error = %e, "secret.denied not recorded");
                    Status::unavailable("unavailable")
                })?;
        }
        Err(not_dispatched())
    }
}
