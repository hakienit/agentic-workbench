//! Server, client, TCP proxy and result recording shared by the experiments.
use crate::pb::{
    node_gateway_client::NodeGatewayClient,
    node_gateway_server::{NodeGateway, NodeGatewayServer},
    Blob,
};
use crate::pki::Pem;
use crate::policy::{node_id_from_cert, NodeIdentity, Policy, PolicyLayer};
use std::{
    error::Error as StdError,
    net::SocketAddr,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot},
};
use tokio_stream::{wrappers::{ReceiverStream, TcpListenerStream}, Stream};
use tonic::{
    transport::{Certificate, Channel, ClientTlsConfig, Endpoint, Identity, Server, ServerTlsConfig},
    Request, Response, Status, Streaming,
};

// ---------- result recording ----------
pub static RESULTS: Mutex<Vec<(String, String, bool)>> = Mutex::new(Vec::new());

pub fn check(q: &str, name: &str, ok: bool, detail: impl std::fmt::Display) {
    println!("[{}] {q} {name}: {detail}", if ok { "PASS" } else { "FAIL" });
    RESULTS.lock().unwrap().push((q.into(), name.into(), ok));
}
pub fn note(q: &str, detail: impl std::fmt::Display) {
    println!("[NOTE] {q}: {detail}");
}

pub fn chain(e: &(dyn StdError + 'static)) -> String {
    let mut out = e.to_string();
    let mut cur = e.source();
    while let Some(s) = cur {
        out.push_str(" <- ");
        out.push_str(&s.to_string());
        cur = s.source();
    }
    out
}
pub fn status_str(s: &Status) -> String {
    let mut out = format!("{:?}: {}", s.code(), s.message());
    if let Some(src) = StdError::source(s) {
        out.push_str(" <- ");
        out.push_str(&chain(src));
    }
    out
}

// ---------- service ----------
pub struct Svc {
    pub calls: Arc<AtomicUsize>,
    /// Number of Connect streams whose inbound side ended (EOF or error) as seen by the handler.
    pub ended: Arc<AtomicUsize>,
}

/// What the handler itself sees: raw peer certs (tonic `Request::peer_certs`) and the layer extension.
pub fn whoami<T>(req: &Request<T>) -> String {
    let certs = req.peer_certs();
    let n = certs.as_ref().map(|c| c.len()).unwrap_or(0);
    let san = certs
        .and_then(|c| c.first().map(|d| node_id_from_cert(d.as_ref()).unwrap_or_else(|_| "-".into())))
        .unwrap_or_else(|| "none".into());
    let ext = req.extensions().get::<NodeIdentity>().map(|n| n.0.as_str()).unwrap_or("none");
    format!("peer_certs={n} san_node={san} ext_node={ext}")
}
fn blob(s: impl Into<Vec<u8>>) -> Blob {
    Blob { data: s.into() }
}

type BoxStream = Pin<Box<dyn Stream<Item = Result<Blob, Status>> + Send>>;

#[tonic::async_trait]
impl NodeGateway for Svc {
    async fn enroll(&self, r: Request<Blob>) -> Result<Response<Blob>, Status> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(Response::new(blob(whoami(&r))))
    }
    async fn renew_certificate(&self, r: Request<Blob>) -> Result<Response<Blob>, Status> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(Response::new(blob(whoami(&r))))
    }
    async fn echo(&self, r: Request<Blob>) -> Result<Response<Blob>, Status> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(Response::new(r.into_inner()))
    }
    type ConnectStream = BoxStream;
    async fn connect(&self, r: Request<Streaming<Blob>>) -> Result<Response<BoxStream>, Status> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let who = whoami(&r);
        let mut inbound = r.into_inner();
        let ended = self.ended.clone();
        let (tx, rx) = mpsc::channel::<Result<Blob, Status>>(8);
        tx.send(Ok(blob(format!("hello {who}")))).await.ok();
        tokio::spawn(async move {
            loop {
                match inbound.message().await {
                    Ok(Some(m)) if m.data.starts_with(b"delay:") => {
                        let secs: u64 =
                            std::str::from_utf8(&m.data[6..]).unwrap().parse().unwrap();
                        let tx = tx.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_secs(secs)).await;
                            tx.send(Ok(blob("delayed"))).await.ok();
                        });
                    }
                    Ok(Some(m)) => {
                        if tx.send(Ok(m)).await.is_err() {
                            break;
                        }
                    }
                    Ok(None) => {
                        ended.fetch_add(1, Ordering::SeqCst);
                        break;
                    }
                    Err(e) => {
                        ended.fetch_add(1, Ordering::SeqCst);
                        tx.send(Err(e)).await.ok();
                        break;
                    }
                }
            }
        });
        Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
    }
}

// ---------- server ----------
#[derive(Clone)]
pub struct ServerOpts {
    pub identity: Pem,
    /// Client CA to trust for client certs; None = no client auth at all.
    pub client_ca: Option<String>,
    pub optional: bool,
    pub enforce_policy: bool,
    pub keepalive: Option<(Duration, Duration)>,
    pub dec: Option<usize>,
    pub enc: Option<usize>,
}
impl ServerOpts {
    pub fn new(identity: Pem) -> Self {
        Self { identity, client_ca: None, optional: false, enforce_policy: false, keepalive: None, dec: None, enc: None }
    }
}

pub struct Running {
    pub addr: SocketAddr,
    pub calls: Arc<AtomicUsize>,
    pub ended: Arc<AtomicUsize>,
    _stop: oneshot::Sender<()>,
}
impl Running {
    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

pub async fn start(o: ServerOpts) -> Running {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let ended = Arc::new(AtomicUsize::new(0));
    let mut svc = NodeGatewayServer::new(Svc { calls: calls.clone(), ended: ended.clone() });
    if let Some(d) = o.dec {
        svc = svc.max_decoding_message_size(d);
    }
    if let Some(e) = o.enc {
        svc = svc.max_encoding_message_size(e);
    }
    let mut tls = ServerTlsConfig::new()
        .identity(Identity::from_pem(&o.identity.cert, &o.identity.key));
    if let Some(ca) = &o.client_ca {
        tls = tls.client_ca_root(Certificate::from_pem(ca)).client_auth_optional(o.optional);
    }
    let mut b = Server::builder().tls_config(tls).unwrap();
    if let Some((i, t)) = o.keepalive {
        b = b.http2_keepalive_interval(Some(i)).http2_keepalive_timeout(Some(t));
    }
    let policy = o.enforce_policy.then(Policy::from_descriptor);
    let (tx, rx) = oneshot::channel::<()>();
    let router = b.layer(PolicyLayer(policy)).add_service(svc);
    tokio::spawn(async move {
        router
            .serve_with_incoming_shutdown(TcpListenerStream::new(listener), async {
                rx.await.ok();
            })
            .await
            .ok();
    });
    Running { addr, calls, ended, _stop: tx }
}

// ---------- client ----------
pub struct ClientOpts<'a> {
    pub url: String,
    pub ca_pem: &'a str,
    pub identity: Option<&'a Pem>,
    pub keepalive: Option<(Duration, Duration)>,
}

/// Deliberately never calls `domain_name()`: the host of the URL drives the hostname check.
pub async fn connect(o: ClientOpts<'_>) -> Result<Channel, tonic::transport::Error> {
    let mut tls = ClientTlsConfig::new().ca_certificate(Certificate::from_pem(o.ca_pem));
    if let Some(id) = o.identity {
        tls = tls.identity(Identity::from_pem(&id.cert, &id.key));
    }
    let mut ep = Endpoint::from_shared(o.url)?.tls_config(tls)?.connect_timeout(Duration::from_secs(5));
    if let Some((i, t)) = o.keepalive {
        ep = ep.http2_keep_alive_interval(i).keep_alive_timeout(t).keep_alive_while_idle(true);
    }
    ep.connect().await
}

pub fn client(ch: Channel) -> NodeGatewayClient<Channel> {
    NodeGatewayClient::new(ch)
}

/// Generic by-path call, so tests iterate over the descriptor instead of a handwritten list.
pub async fn call_path(ch: &Channel, path: &str, streaming: bool) -> Result<String, Status> {
    let mut g = tonic::client::Grpc::new(ch.clone());
    g.ready().await.map_err(|e| Status::unavailable(chain(&e)))?;
    let codec = tonic_prost::ProstCodec::<Blob, Blob>::default();
    let p: http::uri::PathAndQuery = path.parse().unwrap();
    if streaming {
        let req = Request::new(tokio_stream::iter(vec![blob("x")]));
        let mut s = g.streaming(req, p, codec).await?.into_inner();
        let m = s.message().await?.ok_or_else(|| Status::unknown("empty stream"))?;
        Ok(String::from_utf8_lossy(&m.data).into_owned())
    } else {
        let r = g.unary(Request::new(blob("x")), p, codec).await?;
        Ok(String::from_utf8_lossy(&r.into_inner().data).into_owned())
    }
}

// ---------- freezable TCP forwarder ----------
pub struct Proxy {
    pub addr: SocketAddr,
    pub up: Arc<AtomicU64>,
    pub down: Arc<AtomicU64>,
    pub frozen: Arc<AtomicBool>,
}
pub async fn proxy(backend: SocketAddr) -> Proxy {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let (up, down, frozen) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
    let (u, d, f) = (up.clone(), down.clone(), frozen.clone());
    tokio::spawn(async move {
        loop {
            let Ok((c, _)) = l.accept().await else { return };
            let Ok(s) = TcpStream::connect(backend).await else { continue };
            let (cr, cw) = c.into_split();
            let (sr, sw) = s.into_split();
            tokio::spawn(pipe(cr, sw, u.clone(), f.clone()));
            tokio::spawn(pipe(sr, cw, d.clone(), f.clone()));
        }
    });
    Proxy { addr, up, down, frozen }
}
async fn pipe(
    mut r: tokio::net::tcp::OwnedReadHalf,
    mut w: tokio::net::tcp::OwnedWriteHalf,
    counter: Arc<AtomicU64>,
    frozen: Arc<AtomicBool>,
) {
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let Ok(n) = r.read(&mut buf).await else { return };
        if n == 0 {
            if frozen.load(Ordering::SeqCst) {
                // A frozen path must not relay a close either: keep this half open forever.
                std::future::pending::<()>().await;
            }
            return;
        }
        // Frozen: swallow bytes but keep both sockets open (a silently dead path).
        if frozen.load(Ordering::SeqCst) {
            continue;
        }
        counter.fetch_add(n as u64, Ordering::SeqCst);
        if w.write_all(&buf[..n]).await.is_err() {
            return;
        }
    }
}
