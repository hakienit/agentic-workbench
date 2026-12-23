//! The `NodeGateway` service. `Enroll`, `RenewCertificate` (`renew.rs`), `Connect`
//! (`session.rs`); `FetchSecret` and `UploadArtifact` run the accept check and then refuse (nothing
//! is dispatched before M4).

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Instant;

use tonic::transport::server::TlsConnectInfo;
use tonic::{Request, Response, Status, Streaming};
use wb_proto::pb;
use wb_proto::pb::node_gateway_server::NodeGateway;

use crate::node_gateway::pki::NodeIdentity;
use crate::node_gateway::session::{self, Call, ControlStream};
use crate::node_gateway::{Gateway, NodeConnInfo, enroll, renew};

pub struct Service(pub Arc<Gateway>);

fn connection<T>(req: &Request<T>) -> Option<&NodeConnInfo> {
    req.extensions()
        .get::<TlsConnectInfo<NodeConnInfo>>()
        .map(TlsConnectInfo::get_ref)
}

fn peer_ip<T>(req: &Request<T>) -> Option<IpAddr> {
    connection(req).and_then(|c| c.peer).map(|a| a.ip())
}

/// Who calls, and on which connection. `None` only with the check of the layer switched off.
fn caller<T>(req: &Request<T>) -> Option<(NodeIdentity, NodeConnInfo)> {
    let node = req.extensions().get::<NodeIdentity>()?.clone();
    Some((node, connection(req)?.clone()))
}

fn not_dispatched() -> Status {
    Status::permission_denied("not_dispatched")
}

#[tonic::async_trait]
impl NodeGateway for Service {
    type ConnectStream = ControlStream;

    async fn enroll(
        &self,
        request: Request<pb::EnrollRequest>,
    ) -> Result<Response<pb::EnrollResponse>, Status> {
        let peer = peer_ip(&request);
        enroll::enroll(self.0.clone(), peer, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn renew_certificate(
        &self,
        request: Request<pb::RenewCertificateRequest>,
    ) -> Result<Response<pb::RenewCertificateResponse>, Status> {
        // No identity, nothing issued (only with the check of the layer switched off).
        let Some((node, conn)) = caller(&request) else {
            return Err(Status::invalid_argument("bad_request"));
        };
        renew::renew(self.0.clone(), node, conn, request.into_inner().csr_der)
            .await
            .map(Response::new)
    }

    async fn connect(
        &self,
        request: Request<Streaming<pb::DaemonMessage>>,
    ) -> Result<Response<Self::ConnectStream>, Status> {
        // No identity, no session (only with the check of the layer switched off).
        let Some((node, conn)) = caller(&request) else {
            return Err(Status::invalid_argument("protocol_violation"));
        };
        session::connect(self.0.clone(), node, conn, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn upload_artifact(
        &self,
        request: Request<Streaming<pb::ArtifactChunk>>,
    ) -> Result<Response<pb::ArtifactReceipt>, Status> {
        let node = match caller(&request) {
            Some((node, conn)) => {
                let id = node.node_id;
                self.0.clone().admit(node, conn, Call::Upload).await?;
                Some(id)
            }
            None => None,
        };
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
        if let Some((node, conn)) = caller(&request) {
            self.0.clone().admit(node, conn, Call::Secret).await?;
        }
        Err(not_dispatched())
    }
}
