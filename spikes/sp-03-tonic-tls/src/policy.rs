//! Fail-closed RPC policy generated from the service descriptor, applied as a tower layer.
use prost::Message;
use prost_types::FileDescriptorSet;
use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};
use tonic::{
    body::Body,
    transport::server::{TcpConnectInfo, TlsConnectInfo},
    Status,
};
use tower::{Layer, Service};

/// Embedded by build.rs from the same proto the server code is generated from.
const FDS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/spike.fds.bin"));

/// The ONLY methods that run without a client certificate (ADR-0014 point 1).
pub const ANONYMOUS_ALLOWED: &[&str] = &["/spike.v1.NodeGateway/Enroll"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Anonymous,
    CertRequired,
}

/// Method table: every method of every service in the descriptor, CertRequired unless allowlisted.
#[derive(Clone)]
pub struct Policy {
    pub methods: Arc<Vec<(String, bool, Access)>>,
    table: Arc<HashMap<String, Access>>,
}

impl Policy {
    pub fn from_descriptor() -> Self {
        let fds = FileDescriptorSet::decode(FDS).expect("descriptor");
        let mut methods = Vec::new();
        for file in &fds.file {
            for svc in &file.service {
                for m in &svc.method {
                    let path = format!("/{}.{}/{}", file.package(), svc.name(), m.name());
                    let access = if ANONYMOUS_ALLOWED.contains(&path.as_str()) {
                        Access::Anonymous
                    } else {
                        Access::CertRequired
                    };
                    methods.push((path, m.client_streaming(), access));
                }
            }
        }
        // Every allowlisted name must exist, else the allowlist is stale (typo = silently closed is
        // safe, but a rename that drops Enroll would break enrollment: fail at startup).
        for a in ANONYMOUS_ALLOWED {
            assert!(
                methods.iter().any(|(p, _, acc)| p == a && *acc == Access::Anonymous),
                "allowlisted method {a} missing from descriptor"
            );
        }
        let table = methods.iter().map(|(p, _, a)| (p.clone(), *a)).collect();
        Policy { methods: Arc::new(methods), table: Arc::new(table) }
    }

    /// Unknown paths are CertRequired (fail closed).
    pub fn access(&self, path: &str) -> Access {
        self.table.get(path).copied().unwrap_or(Access::CertRequired)
    }
}

/// Identity the layer derives from the peer certificate and injects for handlers.
#[derive(Clone, Debug)]
pub struct NodeIdentity(pub String);

/// SAN URI `urn:wb:node:<id>` of the leaf certificate. Exactly one required.
pub fn node_id_from_cert(der: &[u8]) -> Result<String, &'static str> {
    use x509_parser::{extensions::GeneralName, prelude::*};
    let (_, cert) = X509Certificate::from_der(der).map_err(|_| "bad-der")?;
    let san = cert.subject_alternative_name().map_err(|_| "bad-san")?.ok_or("no-san")?;
    let ids: Vec<&str> = san
        .value
        .general_names
        .iter()
        .filter_map(|g| match g {
            GeneralName::URI(u) => u.strip_prefix("urn:wb:node:"),
            _ => None,
        })
        .collect();
    match ids.as_slice() {
        [id] if !id.is_empty() => Ok((*id).to_string()),
        _ => Err("no-node-uri-san"),
    }
}

#[derive(Clone)]
pub struct PolicyLayer(pub Option<Policy>); // None = no enforcement (negative control only)

impl<S> Layer<S> for PolicyLayer {
    type Service = PolicyService<S>;
    fn layer(&self, inner: S) -> Self::Service {
        PolicyService { inner, policy: self.0.clone() }
    }
}

#[derive(Clone)]
pub struct PolicyService<S> {
    inner: S,
    policy: Option<Policy>,
}

type Fut<R, E> = Pin<Box<dyn Future<Output = Result<R, E>> + Send>>;

impl<S, B> Service<http::Request<B>> for PolicyService<S>
where
    S: Service<http::Request<B>, Response = http::Response<Body>> + Clone + Send + 'static,
    S::Future: Send + 'static,
    B: Send + 'static,
{
    type Response = http::Response<Body>;
    type Error = S::Error;
    type Future = Fut<Self::Response, Self::Error>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, mut req: http::Request<B>) -> Self::Future {
        let Some(policy) = &self.policy else {
            let mut inner = self.inner.clone();
            std::mem::swap(&mut self.inner, &mut inner);
            return Box::pin(inner.call(req));
        };
        let access = policy.access(req.uri().path());
        // Leaf certificate presented in the TLS handshake of this connection, if any.
        let leaf = req
            .extensions()
            .get::<TlsConnectInfo<TcpConnectInfo>>()
            .and_then(|i| i.peer_certs())
            .and_then(|c| c.first().cloned());
        let deny = |msg: &'static str| -> Self::Future {
            Box::pin(async move { Ok(Status::unauthenticated(msg).into_http()) })
        };
        match (access, leaf) {
            (Access::Anonymous, _) => {}
            (Access::CertRequired, None) => return deny("client certificate required"),
            (Access::CertRequired, Some(der)) => match node_id_from_cert(der.as_ref()) {
                Ok(id) => {
                    req.extensions_mut().insert(NodeIdentity(id));
                }
                Err(_) => return deny("client certificate has no node identity"),
            },
        }
        let mut inner = self.inner.clone();
        std::mem::swap(&mut self.inner, &mut inner);
        Box::pin(inner.call(req))
    }
}
