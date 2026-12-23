//! The authentication layer of the node listener (docs/p0/08 section 10, WB-008 2.7): every method
//! needs a node certificate except the full paths of `ANONYMOUS`. A tower layer, not a `tonic`
//! interceptor: an interceptor does not see the method name. Unknown paths need a certificate.
//!
//! It also marks the connection as certified (the listener closes the others, 2.13) and reads the
//! whole body of every call but the client streams of `STREAMING` under a 16 KiB cap.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::task::{Context, Poll};

use tonic::Status;
use tonic::body::Body;
use tonic::codegen::http;
use tonic::transport::server::TlsConnectInfo;
use tower::{Layer, Service};

use crate::api::serve::buffer_body;
use crate::node_gateway::NodeConnInfo;
use crate::node_gateway::pki::{CERTIFICATE_REQUIRED, node_identity};

pub const ENROLL_PATH: &str = "/workbench.node.v1.NodeGateway/Enroll";

/// The ONLY methods that run without a client certificate, by full path.
pub const ANONYMOUS: [&str; 1] = [ENROLL_PATH];

/// The methods whose request is a stream, by full path: each message has the 64 KiB cap of the
/// server. Every other call is read whole in the layer under `MAX_UNARY_BODY`, so a new unary method
/// is capped without a change here.
pub const STREAMING: [&str; 2] = [
    "/workbench.node.v1.NodeGateway/Connect",
    "/workbench.node.v1.NodeGateway/UploadArtifact",
];

/// Largest request body of a unary call.
pub const MAX_UNARY_BODY: usize = 16 * 1024;

pub fn is_anonymous(path: &str) -> bool {
    ANONYMOUS.contains(&path)
}

/// The varint at the front of `b`, and the rest.
fn varint(b: &[u8]) -> Option<(u64, &[u8])> {
    let mut value = 0u64;
    for (i, byte) in b.iter().enumerate().take(10) {
        value |= u64::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return Some((value, &b[i + 1..]));
        }
    }
    None
}

/// The length-delimited fields numbered `want` of one protobuf message.
fn fields(mut b: &[u8], want: u64) -> Option<Vec<&[u8]>> {
    let mut found = Vec::new();
    while !b.is_empty() {
        let (tag, rest) = varint(b)?;
        b = match tag & 7 {
            0 => varint(rest)?.1,
            1 => rest.get(8..)?,
            2 => {
                let (len, rest) = varint(rest)?;
                let len = usize::try_from(len).ok()?;
                if tag >> 3 == want {
                    found.push(rest.get(..len)?);
                }
                rest.get(len..)?
            }
            5 => rest.get(4..)?,
            _ => return None,
        };
    }
    Some(found)
}

/// `/<package>.<Service>/<Method>` of every method of an encoded `FileDescriptorSet`.
// Hand-read (file 1; package 2, service 6; name 1, method 2): `wb-server` has no `prost` of its own.
pub(super) fn method_paths(descriptor: &[u8]) -> Option<Vec<String>> {
    let text = |b: &[u8], n| {
        fields(b, n)?
            .first()
            .and_then(|s| std::str::from_utf8(s).ok())
            .map(str::to_owned)
    };
    let mut paths = Vec::new();
    for file in fields(descriptor, 1)? {
        for service in fields(file, 6)? {
            let (package, name) = (text(file, 2)?, text(service, 1)?);
            for method in fields(service, 2)? {
                paths.push(format!("/{package}.{name}/{}", text(method, 1)?));
            }
        }
    }
    Some(paths)
}

/// Start-up check: every allowlisted full path is a method of the embedded descriptor, so a rename
/// cannot leave the list stale.
pub fn check_allowlist(allow: &[&str], descriptor: &[u8]) -> Result<(), String> {
    let paths = method_paths(descriptor).ok_or("the service descriptor is not readable")?;
    match allow.iter().find(|a| !paths.iter().any(|p| p == *a)) {
        None => Ok(()),
        Some(missing) => Err(format!(
            "allowlisted method {missing} is not in the service descriptor"
        )),
    }
}

#[derive(Debug, Clone, Copy)]
pub struct AuthLayer;

impl<S> Layer<S> for AuthLayer {
    type Service = Auth<S>;

    fn layer(&self, inner: S) -> Auth<S> {
        Auth { inner }
    }
}

#[derive(Debug, Clone)]
pub struct Auth<S> {
    inner: S,
}

fn refusal(status: Status) -> http::Response<Body> {
    status.into_http()
}

impl<S> Service<http::Request<Body>> for Auth<S>
where
    S: Service<http::Request<Body>, Response = http::Response<Body>> + Clone + Send + 'static,
    S::Future: Send + 'static,
{
    type Response = http::Response<Body>;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, mut req: http::Request<Body>) -> Self::Future {
        let clone = self.inner.clone();
        let mut inner = std::mem::replace(&mut self.inner, clone);
        let anonymous = is_anonymous(req.uri().path());
        let buffered = !STREAMING.contains(&req.uri().path());

        // An anonymous method gets no identity, even from a client that sent a certificate.
        if !anonymous {
            let conn = req.extensions().get::<TlsConnectInfo<NodeConnInfo>>();
            let identity = conn
                .and_then(TlsConnectInfo::peer_certs)
                .and_then(|c| c.first().map(|leaf| node_identity(leaf.as_ref())))
                .unwrap_or(Err(CERTIFICATE_REQUIRED));
            match identity {
                Ok(identity) => {
                    if let Some(conn) = conn {
                        conn.get_ref().certified.store(true, Ordering::Relaxed);
                    }
                    req.extensions_mut().insert(identity);
                }
                // `false` in every build without the `failpoints` feature (8A-21, control case).
                Err(_) if wb_store::failpoint::armed("node.auth_layer_off") => {}
                Err(reason) => {
                    // A peer without a usable certificate does not keep its place (2.7).
                    if let Some(conn) = conn {
                        conn.get_ref().close_soon();
                    }
                    return Box::pin(async move { Ok(refusal(Status::unauthenticated(reason))) });
                }
            }
        }

        Box::pin(async move {
            if buffered {
                let (parts, body) = req.into_parts();
                let Some(body) = buffer_body(body, MAX_UNARY_BODY).await else {
                    return Ok(refusal(Status::invalid_argument("bad_request")));
                };
                req = http::Request::from_parts(parts, Body::new(body));
            }
            inner.call(req).await
        })
    }
}

#[cfg(test)]
mod tests {
    use wb_proto::FILE_DESCRIPTOR_SET;

    use super::*;

    #[test]
    fn the_descriptor_gives_the_five_methods_of_the_gateway() {
        let mut paths = method_paths(FILE_DESCRIPTOR_SET).unwrap();
        paths.sort();
        let want = [
            "Connect",
            "Enroll",
            "FetchSecret",
            "RenewCertificate",
            "UploadArtifact",
        ]
        .map(|m| format!("/workbench.node.v1.NodeGateway/{m}"));
        assert_eq!(paths, want);
    }

    /// The names left out of the cap are exactly the methods with `client_streaming` (field 5 of
    /// `MethodDescriptorProto`).
    #[test]
    fn only_the_client_streams_are_left_out_of_the_unary_cap() {
        let mut streaming = Vec::new();
        for file in fields(FILE_DESCRIPTOR_SET, 1).unwrap() {
            for service in fields(file, 6).unwrap() {
                for method in fields(service, 2).unwrap() {
                    let name = fields(method, 1).unwrap()[0];
                    // A `true` bool is the two bytes of tag 5 (varint) and 1.
                    if method.windows(2).any(|w| w == [5 << 3, 1]) {
                        streaming.push(std::str::from_utf8(name).unwrap());
                    }
                }
            }
        }
        let listed = STREAMING.map(|p| p.rsplit('/').next().unwrap());
        assert_eq!(streaming, listed);
    }

    /// Full paths only: neither a short method name nor the same name in another service passes.
    #[test]
    fn only_the_full_path_of_enroll_is_anonymous_and_it_is_in_the_descriptor() {
        check_allowlist(&ANONYMOUS, FILE_DESCRIPTOR_SET).unwrap();
        for path in method_paths(FILE_DESCRIPTOR_SET).unwrap() {
            assert_eq!(is_anonymous(&path), path == ENROLL_PATH, "{path}");
        }
        for path in [
            "Enroll",
            "/Enroll",
            "/evil.v1.NodeGateway/Enroll",
            "/workbench.node.v1.Other/Enroll",
            "/workbench.node.v1.NodeGateway/Enroll/",
            "/workbench.node.v1.NodeGateway/enroll",
        ] {
            assert!(!is_anonymous(path), "{path}");
        }
        for stale in [&["Enroll"][..], &["/workbench.node.v1.NodeGateway/Gone"]] {
            assert!(check_allowlist(stale, FILE_DESCRIPTOR_SET).is_err());
        }
        assert!(
            check_allowlist(&ANONYMOUS, b"\x0a\xff").is_err(),
            "cut short"
        );
    }
}
