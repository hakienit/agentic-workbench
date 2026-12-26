//! The egress proxy of one execution (docs/specs/WB-010-tasks-c.md section 5).
//!
//! What the integration (C-10) calls:
//!
//! - `Proxy::start(run, network, redactor, report)` listens on the Unix socket [`SOCKET`] in the
//!   held folder `run` until the proxy is stopped.
//! - `report` gets a [`Report`]: each refusal, and each allowed connection at its end, for a log line
//!   to which the caller adds the ids; and the refusals grouped, for the event: at once for the
//!   first one, then at most one [`Denied`] in 10 s. A window of 10 s has at most 100 lines of each
//!   kind; what is above comes as one sum. A host is redacted and cut already. `report` runs on a
//!   thread of the proxy or on the one that stops it, under a lock and one call at a time: it must
//!   not wait, and may call nothing of the proxy but `count()`.
//! - A request without a readable target is answered 400: not counted and not reported.
//! - `Proxy::count()` is the exact number of refusals so far, also of those without a line of their
//!   own. It never waits: the caller compares it with `maxPolicyDenials` and kills the worker.
//! - `Proxy::stop()` closes the socket and every connection; the count is final after it. What was not reported yet, also the
//!   line of each connection that is still open, is reported before it returns, so the last count is
//!   written before `WORKER_EXITED`. No report comes after it. Drop does the same.
//!
//! - A `CONNECT` that is allowed gets the answer 200, and then the proxy reads the first bytes of the
//!   client before one byte passes either way: they must be a ClientHello that names the host of the
//!   `CONNECT`, or, with `allowPlainHttp`, a request line (docs/specs/WB-012-tasks-2.md section 3.2).
//!
//! The relay in the worker decides nothing: who can reach the socket meets these rules.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::ToSocketAddrs as _;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpStream, UdpSocket};
use std::os::fd::OwnedFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use wb_domain::policy::Network;
use wb_domain::redact::Redactor;

use hello::First;

mod hello;

/// The name of the socket in `run/`.
pub const SOCKET: &str = "proxy.sock";
/// Connections of one execution at a time; an unfinished name resolution holds one too.
const PLACES: usize = 64;
const HEAD_MAX: usize = 16 * 1024;
/// What is read from a client after the head of a `CONNECT` before it has a verdict: the bytes that
/// came behind the head too.
const HELLO_MAX: usize = 16 * 1024;
/// The longest host name of the DNS.
const HOST_SHOWN: usize = 253;
/// For the head, the name resolution and the connection together.
const HEAD_LIMIT: Duration = Duration::from_secs(10);
const WINDOW: Duration = Duration::from_secs(10);
/// Log lines of one kind in one window; what is above goes into one sum.
const LINES: u32 = 100;
/// How often a plain request whose server says nothing asks whether its client is still there.
const IDLE: Duration = Duration::from_secs(60);
/// ponytail: the listener is polled, so that a stop needs no connection to a socket that the agent
/// may have removed. Waiting on two descriptors needs the `event` feature of rustix.
const TICK: Duration = Duration::from_millis(10);

/// Refusals since the last report, as one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denied {
    /// The target of the latest of them.
    pub host: String,
    pub port: u16,
    /// All refusals of this execution so far.
    pub count: u32,
}

/// What the caller writes: `Denied` as the event, everything else as a log line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    /// One refusal.
    Refused {
        host: String,
        port: u16,
    },
    Denied(Denied),
    /// An allowed connection, at its end; `sent` and `received` are bytes to and from the target.
    Allowed {
        host: String,
        port: u16,
        sent: u64,
        received: u64,
    },
    Rest(Rest),
    /// The refusals above `LINES` of a window, as one log line.
    RefusedRest {
        refusals: u64,
    },
}

/// The allowed connections of a window that got no line of their own, as sums.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rest {
    pub connections: u64,
    pub sent: u64,
    pub received: u64,
}

/// An allowed connection until it is reported.
struct Line {
    host: String,
    port: u16,
    sent: AtomicU64,
    received: AtomicU64,
}

/// Counts what the writer has taken.
/// ponytail: `io::copy` into this cannot use `splice`; count another way if the speed is too low.
struct Counted<'a, W>(W, &'a AtomicU64);

impl<W: Write> Write for Counted<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.0.write(bytes)?;
        self.1.fetch_add(n as u64, Ordering::SeqCst);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

type Resolve = dyn Fn(&str, u16) -> io::Result<Vec<IpAddr>> + Send + Sync;

/// What the proxy asks of the machine; the tests replace it.
struct Net {
    resolve: Arc<Resolve>,
    connect: Box<dyn Fn(SocketAddr, Duration) -> io::Result<TcpStream> + Send + Sync>,
    /// Whether the address is one of this node; `None`: cannot tell.
    own: Box<dyn Fn(IpAddr) -> Option<bool> + Send + Sync>,
    limit: Duration,
    idle: Duration,
    window: Duration,
}

impl Net {
    fn real() -> Net {
        Net {
            resolve: Arc::new(|host, port| {
                Ok((host, port).to_socket_addrs()?.map(|a| a.ip()).collect())
            }),
            connect: Box::new(|to, limit| TcpStream::connect_timeout(&to, limit)),
            own: Box::new(is_own),
            limit: HEAD_LIMIT,
            idle: IDLE,
            window: WINDOW,
        }
    }
}

/// A socket can be bound to an address of this node only; that needs no list of interfaces.
fn is_own(ip: IpAddr) -> Option<bool> {
    own_if(UdpSocket::bind(SocketAddr::new(ip, 0)).map(drop))
}

/// Only two errors say that the address is not one of this node. Any other one, such as no free
/// descriptor, says nothing: then there is no connection, and no refusal that counts.
fn own_if(bound: io::Result<()>) -> Option<bool> {
    let other_family = rustix::io::Errno::AFNOSUPPORT.raw_os_error();
    match bound {
        Ok(()) => Some(true),
        Err(e)
            if e.kind() == io::ErrorKind::AddrNotAvailable
                || e.raw_os_error() == Some(other_family) =>
        {
            Some(false)
        }
        Err(_) => None,
    }
}

type Sink = Box<dyn Fn(Report) + Send + Sync>;

struct Shared {
    rules: Network,
    redactor: Arc<Redactor>,
    report: Sink,
    net: Net,
    count: AtomicU32,
    places: AtomicUsize,
    groups: Mutex<Groups>,
    open: Mutex<Open>,
}

#[derive(Default)]
struct Open {
    stopped: bool,
    next: u64,
    streams: HashMap<u64, Streams>,
}

/// The two ends of a connection, so that a stop can shut them down, and its line while it is due.
struct Streams {
    client: Arc<UnixStream>,
    server: Option<Arc<TcpStream>>,
    line: Option<Arc<Line>>,
}

/// What is reported when.
#[derive(Default)]
struct Groups {
    last: Option<Instant>,
    held: Option<(String, u16)>,
    closed: bool,
    /// The window of the log lines, how many it has had of each kind, and what is above.
    since: Option<Instant>,
    lines: u32,
    rest: Rest,
    refusals: u32,
    refused_rest: u64,
}

impl Groups {
    fn note(
        &mut self,
        target: (String, u16),
        now: Instant,
        window: Duration,
    ) -> Option<(String, u16)> {
        self.held = Some(target);
        self.due(now, window)
    }

    fn due(&mut self, now: Instant, window: Duration) -> Option<(String, u16)> {
        if self.last.is_some_and(|l| now.duration_since(l) < window) {
            return None;
        }
        let target = self.held.take()?;
        self.last = Some(now);
        Some(target)
    }

    /// Whether a connection that ended now gets a line of its own; else it is added to the rest.
    /// `rest` comes first, so that an old window is over.
    fn line(&mut self, now: Instant, sent: u64, received: u64) -> bool {
        self.since.get_or_insert(now);
        if self.lines < LINES {
            self.lines += 1;
            return true;
        }
        self.rest.connections += 1;
        self.rest.sent = self.rest.sent.saturating_add(sent);
        self.rest.received = self.rest.received.saturating_add(received);
        false
    }

    /// Whether a refusal now gets a line of its own; else it is added to the rest.
    fn refusal(&mut self, now: Instant) -> bool {
        self.since.get_or_insert(now);
        if self.refusals < LINES {
            self.refusals += 1;
            return true;
        }
        self.refused_rest += 1;
        false
    }

    /// The sums, once their window is over.
    /// ponytail: fixed windows, so up to twice `LINES` can stand close together at an edge.
    fn rest(&mut self, now: Instant, window: Duration) -> [Option<Report>; 2] {
        if self.since.is_some_and(|s| now.duration_since(s) < window) {
            return [None, None];
        }
        self.since = None;
        self.lines = 0;
        self.refusals = 0;
        self.take_rest()
    }

    fn take_rest(&mut self) -> [Option<Report>; 2] {
        let allowed = (self.rest.connections > 0).then(|| std::mem::take(&mut self.rest));
        let refusals = std::mem::take(&mut self.refused_rest);
        [
            allowed.map(Report::Rest),
            (refusals > 0).then_some(Report::RefusedRest { refusals }),
        ]
    }

    fn close(&mut self) -> Option<(String, u16)> {
        self.closed = true;
        self.held.take()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn send(&self, (host, port): (String, u16)) {
        let count = self.count.load(Ordering::SeqCst);
        (self.report)(Report::Denied(Denied { host, port, count }));
    }

    /// What became due by time, or with the connection that ended.
    fn flush(&self, groups: &mut Groups, now: Instant) {
        if let Some(due) = groups.due(now, self.net.window) {
            self.send(due);
        }
        self.sums(groups, now);
    }

    fn sums(&self, groups: &mut Groups, now: Instant) {
        for sum in groups.rest(now, self.net.window).into_iter().flatten() {
            (self.report)(sum);
        }
    }

    fn ended(&self, groups: &mut Groups, line: &Line) {
        let now = Instant::now();
        self.flush(groups, now);
        let sent = line.sent.load(Ordering::SeqCst);
        let received = line.received.load(Ordering::SeqCst);
        if groups.line(now, sent, received) {
            (self.report)(Report::Allowed {
                host: line.host.clone(),
                port: line.port,
                sent,
                received,
            });
        }
    }

    /// Counts, then answers 403: who reads the answer finds the refusal counted.
    fn refuse(&self, client: &UnixStream, host: &str, port: u16) -> io::Result<()> {
        self.deny(host, port);
        answer(client, "403 Forbidden")
    }

    /// Counts and reports one refusal, and answers nothing.
    fn deny(&self, host: &str, port: u16) {
        let target = (label(&self.redactor, host), port);
        let mut groups = lock(&self.groups);
        if groups.closed {
            return;
        }
        let now = Instant::now();
        self.sums(&mut groups, now);
        // Counted first: `count()` in the report has this refusal.
        self.count.fetch_add(1, Ordering::SeqCst);
        if groups.refusal(now) {
            (self.report)(Report::Refused {
                host: target.0.clone(),
                port,
            });
        }
        if let Some(due) = groups.note(target, now, self.net.window) {
            self.send(due);
        }
    }
}

/// A host name as it may stand in a log line or an event: redacted first, so that the cut cannot
/// leave a part of a secret, then plain characters only.
fn label(redactor: &Redactor, host: &str) -> String {
    redactor
        .text(host)
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '-' | '_' | ':' | '[' | ']' | '*' => c,
            _ => '?',
        })
        .take(HOST_SHOWN)
        .collect()
}

pub struct Proxy {
    shared: Arc<Shared>,
    accept: Option<JoinHandle<()>>,
}

impl Proxy {
    pub fn start(
        run: &OwnedFd,
        network: Network,
        redactor: Arc<Redactor>,
        report: impl Fn(Report) + Send + Sync + 'static,
    ) -> io::Result<Proxy> {
        Proxy::start_with(run, network, redactor, Box::new(report), Net::real())
    }

    fn start_with(
        run: &OwnedFd,
        rules: Network,
        redactor: Arc<Redactor>,
        report: Sink,
        net: Net,
    ) -> io::Result<Proxy> {
        let listener = UnixListener::bind(socket_path(run)?)?;
        listener.set_nonblocking(true)?;
        let shared = Arc::new(Shared {
            rules,
            redactor,
            report,
            net,
            count: AtomicU32::new(0),
            places: AtomicUsize::new(0),
            groups: Mutex::default(),
            open: Mutex::default(),
        });
        let serving = Arc::clone(&shared);
        let accept = thread::Builder::new().spawn(move || accept(&serving, &listener))?;
        Ok(Proxy {
            shared,
            accept: Some(accept),
        })
    }

    pub fn count(&self) -> u32 {
        self.shared.count.load(Ordering::SeqCst)
    }

    /// Closes the socket and every connection, and reports what is due. After the return nothing is
    /// accepted and `count()` does not grow: a connection thread that decides late counts nothing.
    /// A second call does nothing. While a child that another thread has just forked holds a copy of
    /// the listener, until its exec, a connect still succeeds; nothing answers there.
    pub fn stop(&mut self) {
        {
            let mut open = lock(&self.shared.open);
            open.stopped = true;
            for streams in open.streams.values() {
                let _ = streams.client.shutdown(Shutdown::Both);
                if let Some(server) = &streams.server {
                    let _ = server.shutdown(Shutdown::Both);
                }
            }
        }
        if let Some(accept) = self.accept.take() {
            let _ = accept.join();
        }
        let mut groups = lock(&self.shared.groups);
        let unended: Vec<Arc<Line>> = lock(&self.shared.open)
            .streams
            .values_mut()
            .filter_map(|streams| streams.line.take())
            .collect();
        for line in unended {
            self.shared.ended(&mut groups, &line);
        }
        for sum in groups.take_rest().into_iter().flatten() {
            (self.shared.report)(sum);
        }
        if let Some(held) = groups.close() {
            self.shared.send(held);
        }
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The path of the socket through the held folder: the path of the folder itself can be longer than
/// the about 108 bytes that a socket address takes.
#[cfg(target_os = "linux")]
fn socket_path(run: &OwnedFd) -> io::Result<PathBuf> {
    use std::os::fd::AsRawFd as _;
    Ok(format!("/proc/self/fd/{}/{SOCKET}", run.as_raw_fd()).into())
}

/// Without `/proc`: the path of the folder. A path that is too long fails the bind.
#[cfg(not(target_os = "linux"))]
fn socket_path(run: &OwnedFd) -> io::Result<PathBuf> {
    use std::os::unix::ffi::OsStringExt as _;
    let folder = rustix::fs::getpath(run)?.into_bytes();
    Ok(PathBuf::from(std::ffi::OsString::from_vec(folder)).join(SOCKET))
}

fn accept(shared: &Arc<Shared>, listener: &UnixListener) {
    while !lock(&shared.open).stopped {
        shared.flush(&mut lock(&shared.groups), Instant::now());
        match listener.accept() {
            Ok((client, _)) => admit(shared, client),
            // Also out of descriptors: the next round tries again.
            Err(_) => thread::sleep(TICK),
        }
    }
}

/// One of the places; free again when the last holder drops it.
struct Place(Arc<Shared>);

impl Place {
    fn take(shared: &Arc<Shared>) -> Option<Arc<Place>> {
        // Only the accept thread adds.
        if shared.places.load(Ordering::SeqCst) >= PLACES {
            return None;
        }
        shared.places.fetch_add(1, Ordering::SeqCst);
        Some(Arc::new(Place(Arc::clone(shared))))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.places.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A connection that a stop knows of.
struct Conn {
    shared: Arc<Shared>,
    id: u64,
}

impl Conn {
    /// `false`: the proxy stops.
    fn server(&self, server: &Arc<TcpStream>) -> bool {
        let mut open = lock(&self.shared.open);
        if let Some(streams) = open.streams.get_mut(&self.id) {
            streams.server = Some(Arc::clone(server));
        }
        !open.stopped
    }

    /// Notes an allowed connection, whose line is due at its end. `None`: the proxy stops.
    fn allow(&self, host: &str, port: u16) -> Option<Arc<Line>> {
        let line = Arc::new(Line {
            host: label(&self.shared.redactor, host),
            port,
            sent: AtomicU64::new(0),
            received: AtomicU64::new(0),
        });
        let mut open = lock(&self.shared.open);
        if open.stopped {
            return None;
        }
        open.streams.get_mut(&self.id)?.line = Some(Arc::clone(&line));
        Some(line)
    }

    /// Refused after all: it has no such line.
    fn refused(&self) {
        if let Some(streams) = lock(&self.shared.open).streams.get_mut(&self.id) {
            streams.line = None;
        }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        // Held over the removal: a stop reports every line that this did not, and waits for this.
        let mut groups = lock(&self.shared.groups);
        let gone = lock(&self.shared.open).streams.remove(&self.id);
        if let Some(line) = gone.and_then(|streams| streams.line) {
            self.shared.ended(&mut groups, &line);
        }
    }
}

fn admit(shared: &Arc<Shared>, client: UnixStream) {
    // Inherited from the listener on some systems.
    if client.set_nonblocking(false).is_err() {
        return;
    }
    let Some(place) = Place::take(shared) else {
        let _ = answer(&client, "503 Service Unavailable");
        return;
    };
    let client = Arc::new(client);
    let id = {
        let mut open = lock(&shared.open);
        if open.stopped {
            return;
        }
        open.next += 1;
        let id = open.next;
        let streams = Streams {
            client: Arc::clone(&client),
            server: None,
            line: None,
        };
        open.streams.insert(id, streams);
        id
    };
    let conn = Conn {
        shared: Arc::clone(shared),
        id,
    };
    // Without a thread the connection is dropped, and with it the entry and the place.
    let _ = thread::Builder::new().spawn(move || {
        // Every error ends this one connection and nothing else.
        let _ = serve(&conn, &client, &place);
    });
}

/// In one write, so that a client that reads once has the whole answer.
fn answer(mut client: &UnixStream, status: &str) -> io::Result<()> {
    let head = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    client.write_all(head.as_bytes())
}

fn serve(conn: &Conn, client: &UnixStream, place: &Arc<Place>) -> io::Result<()> {
    let shared = &conn.shared;
    let deadline = Instant::now() + shared.net.limit;
    let Some((head, rest)) = read_head(client, deadline)? else {
        return answer(client, "431 Request Header Fields Too Large");
    };
    let request = match parse(&head) {
        Ok(request) => request,
        Err(Bad::Unreadable) => return answer(client, "400 Bad Request"),
        Err(Bad::Refused(host, port)) => return shared.refuse(client, &host, port),
    };
    let port = request.port;
    let Some(name) = permitted(&shared.rules, request.body.is_none(), &request.host, port) else {
        return shared.refuse(client, &request.host, port);
    };
    let Some(line) = conn.allow(&request.host, port) else {
        return Ok(());
    };
    let addresses = match name.parse::<IpAddr>() {
        Ok(literal) => vec![literal],
        Err(_) => match resolve(shared, place, name, port, deadline) {
            Ok(found) if !found.is_empty() => found,
            Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                return answer(client, "504 Gateway Timeout");
            }
            _ => return answer(client, "502 Bad Gateway"),
        },
    };
    // One address that is not allowed refuses the name.
    let private = shared.rules.allow_private_ranges;
    let verdicts: Vec<_> = addresses
        .iter()
        .map(|ip| may_connect(*ip, private, &shared.net.own))
        .collect();
    if verdicts.contains(&Some(false)) {
        conn.refused();
        return shared.refuse(client, &request.host, port);
    }
    // No rule refuses it, so nothing counts; and it is not reached either.
    if verdicts.contains(&None) {
        return answer(client, "502 Bad Gateway");
    }
    // The checked addresses, without another resolution. Each gets its share of the time that is
    // left, so that one that does not answer leaves some for the next.
    let waiting = (1..=addresses.len()).rev();
    let server = addresses.iter().zip(waiting).find_map(|(ip, waiting)| {
        let left = deadline.checked_duration_since(Instant::now())?;
        let share = left / u32::try_from(waiting).unwrap_or(u32::MAX);
        (shared.net.connect)(SocketAddr::new(*ip, port), share).ok()
    });
    let Some(server) = server else {
        return answer(client, "502 Bad Gateway");
    };
    let server = Arc::new(server);
    if !conn.server(&server) {
        return Ok(());
    }
    match request.body {
        None => {
            (&*client).write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
            // The client speaks only after the 200; its time starts here.
            let deadline = Instant::now() + shared.net.limit;
            let heard = hear(conn, client, rest, &request.host, port, deadline)?;
            let Some(heard) = heard else {
                return Ok(());
            };
            // The wait is over: its time limit must not cut the tunnel.
            client.set_read_timeout(None)?;
            tunnel(client, &server, &heard, &line)
        }
        Some(length) => {
            client.set_read_timeout(None)?;
            server.set_read_timeout(Some(shared.net.idle))?;
            plain(client, &server, &request.forward, &rest, length, &line)
        }
    }
}

/// Reads from the client until the first bytes have a verdict. Nothing is written to either side
/// here. `Some`: they pass, and these are the bytes read, which go to the server unchanged. `None`:
/// the connection is over, and its refusal, if there is one, is counted. `rest` came behind the head
/// of the `CONNECT`; it counts toward `HELLO_MAX` like the rest.
fn hear(
    conn: &Conn,
    mut client: &UnixStream,
    rest: Vec<u8>,
    host: &str,
    port: u16,
    deadline: Instant,
) -> io::Result<Option<Vec<u8>>> {
    let shared = &conn.shared;
    let plain = shared.rules.allow_plain_http;
    let mut read = rest;
    let mut block = [0; 4096];
    loop {
        match hello::first(&read, plain) {
            First::Tls(Some(name)) if hello::same_host(&name, host) => return Ok(Some(read)),
            First::Http if plain => return Ok(Some(read)),
            First::More if read.len() < HELLO_MAX => {}
            // Another name, no name, a hello that breaks a rule, other bytes, or too many bytes.
            _ => {
                conn.refused();
                shared.deny(host, port);
                return Ok(None);
            }
        }
        let room = HELLO_MAX.saturating_sub(read.len()).min(block.len());
        let left = deadline
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero());
        let got = match left {
            Some(left) => {
                client.set_read_timeout(Some(left))?;
                client.read(block.get_mut(..room).unwrap_or_default())
            }
            None => Err(io::ErrorKind::TimedOut.into()),
        };
        match got {
            Ok(n) if n > 0 => read.extend_from_slice(block.get(..n).unwrap_or_default()),
            // A signal is not the end of the client; the deadline bounds the loop.
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            // The end of the client, a failed read, or the time. A stop shuts the socket down: that
            // is not the client, so it counts nothing, whatever came.
            _ => {
                if !lock(&shared.open).stopped
                    && read.first().is_some_and(|b| *b != hello::HANDSHAKE)
                {
                    // Bytes that are not TLS and not decided: with `allowPlainHttp`, text that has no
                    // end of line. 12E-22 asks for a refusal for every kind of bytes but HTTP.
                    conn.refused();
                    shared.deny(host, port);
                }
                return Ok(None);
            }
        }
    }
}

/// The head with its empty line, and what came after it. `None`: the head is too long.
fn read_head(mut client: &UnixStream, deadline: Instant) -> io::Result<Option<(Vec<u8>, Vec<u8>)>> {
    let mut read = Vec::new();
    let mut block = [0; 4096];
    // Where the empty line can start now; before it was searched already.
    let mut from = 0;
    loop {
        let new = read.get(from..).unwrap_or_default();
        if let Some(at) = new.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = read.split_off(from + at + 4);
            return Ok((read.len() <= HEAD_MAX).then_some((read, rest)));
        }
        if read.len() >= HEAD_MAX {
            return Ok(None);
        }
        let left = deadline
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
            .ok_or(io::ErrorKind::TimedOut)?;
        client.set_read_timeout(Some(left))?;
        let n = client.read(&mut block)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        from = read.len().saturating_sub(3);
        read.extend_from_slice(block.get(..n).unwrap_or_default());
    }
}

/// On a thread of its own, which keeps the place until the resolver answers.
fn resolve(
    shared: &Arc<Shared>,
    place: &Arc<Place>,
    name: String,
    port: u16,
    deadline: Instant,
) -> io::Result<Vec<IpAddr>> {
    let (send, found) = mpsc::channel();
    let resolver = Arc::clone(&shared.net.resolve);
    let place = Arc::clone(place);
    thread::Builder::new().spawn(move || {
        let _ = send.send(resolver(&name, port));
        drop(place);
    })?;
    match found.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout) => Err(io::ErrorKind::TimedOut.into()),
        Err(RecvTimeoutError::Disconnected) => Err(io::ErrorKind::Other.into()),
    }
}

/// Bytes pass both ways until both sides have ended.
/// `first` is what the client has said so far; it is the first thing that the server gets.
fn tunnel(client: &UnixStream, server: &TcpStream, first: &[u8], line: &Line) -> io::Result<()> {
    let mut to = Counted(server, &line.sent);
    to.write_all(first)?;
    thread::scope(|scope| {
        thread::Builder::new().spawn_scoped(scope, || {
            match io::copy(&mut { server }, &mut Counted(client, &line.received)) {
                Ok(_) => drop(client.shutdown(Shutdown::Write)),
                Err(_) => close(client, server),
            }
        })?;
        match io::copy(&mut { client }, &mut to) {
            Ok(_) => drop(server.shutdown(Shutdown::Write)),
            Err(_) => close(client, server),
        }
        Ok(())
    })
}

fn close(client: &UnixStream, server: &TcpStream) {
    let _ = client.shutdown(Shutdown::Both);
    let _ = server.shutdown(Shutdown::Both);
}

/// One request: the head, `length` bytes of body and not one more; then the response.
fn plain(
    client: &UnixStream,
    server: &TcpStream,
    head: &[u8],
    rest: &[u8],
    length: u64,
    line: &Line,
) -> io::Result<()> {
    let early = usize::try_from(length).map_or(rest.len(), |n| n.min(rest.len()));
    let mut to = Counted(server, &line.sent);
    to.write_all(head)?;
    to.write_all(rest.get(..early).unwrap_or_default())?;
    let left = length.saturating_sub(early as u64);
    let gone = AtomicBool::new(false);
    thread::scope(|scope| {
        thread::Builder::new().spawn_scoped(scope, || {
            // The read limit of the server ends nothing while the client waits: a server may think
            // for long. It only bounds the hold of a silent server after the client has left.
            loop {
                match io::copy(&mut { server }, &mut Counted(client, &line.received)) {
                    Err(e) if silent(&e) && !gone.load(Ordering::SeqCst) => {}
                    _ => break,
                }
            }
            close(client, server);
        })?;
        let sent = io::copy(&mut client.take(left), &mut to);
        if !matches!(sent, Ok(n) if n == left) {
            close(client, server);
        }
        // What a client sends after its body is not passed on; its end says that it is gone. One
        // that only ends its own side counts as gone too, as most servers take it.
        let _ = io::copy(&mut &*client, &mut io::sink());
        gone.store(true, Ordering::SeqCst);
        Ok(())
    })
}

/// A read that ended at its time limit.
fn silent(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

#[derive(Debug, PartialEq)]
struct Request {
    /// As it was written; an IPv6 literal keeps its brackets.
    host: String,
    port: u16,
    /// `None`: `CONNECT`. Else the stated length of the body of a plain request.
    body: Option<u64>,
    /// The head of a plain request as the server gets it.
    forward: Vec<u8>,
}

#[derive(Debug, PartialEq)]
enum Bad {
    /// No target can be read: nothing to name, so nothing is counted.
    Unreadable,
    /// The target is clear and the request is not allowed as it is.
    Refused(String, u16),
}

fn token(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// The lines of a head that ends with an empty line. A bare CR or LF, or another control byte,
/// makes the head unreadable: a server might cut its lines elsewhere.
fn lines(head: &[u8]) -> Option<Vec<&[u8]>> {
    let body = head.strip_suffix(b"\r\n\r\n")?;
    let mut lines: Vec<&[u8]> = body.split(|b| *b == b'\n').collect();
    let last = lines.pop()?;
    for line in &mut lines {
        *line = line.strip_suffix(b"\r")?;
    }
    lines.push(last);
    lines
        .iter()
        .all(|line| {
            line.iter()
                .all(|b| *b == b'\t' || (*b >= 0x20 && *b != 0x7f))
        })
        .then_some(lines)
}

/// `host` or `host:port`, an IPv6 host in brackets. User information is not read: it is a secret.
fn authority(text: &str, default: Option<u16>) -> Option<(String, u16)> {
    let (host, port) = if text.starts_with('[') {
        let end = text.find(']')? + 1;
        let after = text.get(end..)?;
        let port = match after.is_empty() {
            true => None,
            false => Some(after.strip_prefix(':')?),
        };
        (text.get(..end)?, port)
    } else {
        match text.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (text, None),
        }
    };
    if host.is_empty() || host.contains('@') {
        return None;
    }
    let port = match port {
        // Digits only: `parse` would take `+443` too.
        Some(p) if p.bytes().all(|b| b.is_ascii_digit()) => p.parse().ok().filter(|p| *p != 0)?,
        Some(_) => return None,
        None => default?,
    };
    Some((host.to_owned(), port))
}

fn parse(head: &[u8]) -> Result<Request, Bad> {
    let lines = lines(head).ok_or(Bad::Unreadable)?;
    let (first, fields) = lines.split_first().ok_or(Bad::Unreadable)?;
    let first = std::str::from_utf8(first).map_err(|_| Bad::Unreadable)?;
    let mut parts = first.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Bad::Unreadable);
    };
    if !token(method) || target.contains('\t') || !matches!(version, "HTTP/1.1" | "HTTP/1.0") {
        return Err(Bad::Unreadable);
    }
    let mut headers = Vec::new();
    for field in fields {
        let colon = field
            .iter()
            .position(|b| *b == b':')
            .ok_or(Bad::Unreadable)?;
        let (name, value) = field.split_at_checked(colon).ok_or(Bad::Unreadable)?;
        // No folded line and no space before the colon.
        let name = std::str::from_utf8(name).ok().filter(|n| token(n));
        let value = value.get(1..).unwrap_or_default().trim_ascii();
        headers.push((name.ok_or(Bad::Unreadable)?, value, *field));
    }
    if method == "CONNECT" {
        let (host, port) = authority(target, None).ok_or(Bad::Unreadable)?;
        return Ok(Request {
            host,
            port,
            body: None,
            forward: Vec::new(),
        });
    }

    let after = target
        .split_at_checked(7)
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("http://"))
        .map(|(_, after)| after)
        .ok_or(Bad::Unreadable)?;
    let end = after.find(['/', '?', '#']).unwrap_or(after.len());
    let (to, path) = after.split_at_checked(end).ok_or(Bad::Unreadable)?;
    let (host, port) = authority(to, Some(80)).ok_or(Bad::Unreadable)?;
    let refused = || Bad::Refused(host.clone(), port);

    let values = |wanted: &str| {
        headers
            .iter()
            .filter(|(name, ..)| name.eq_ignore_ascii_case(wanted))
            .map(|(_, value, _)| std::str::from_utf8(value).ok())
            .collect::<Vec<_>>()
    };
    let [Some(named)] = values("host")[..] else {
        return Err(refused());
    };
    let named = authority(named, Some(80));
    if !named.is_some_and(|(h, p)| h.eq_ignore_ascii_case(&host) && p == port) {
        return Err(refused());
    }
    if !values("transfer-encoding").is_empty() {
        return Err(refused());
    }
    let length = match values("content-length")[..] {
        [] => 0,
        [Some(n)] if n.bytes().all(|b| b.is_ascii_digit()) => n.parse().map_err(|_| refused())?,
        _ => return Err(refused()),
    };

    let slash = if path.starts_with('/') { "" } else { "/" };
    let mut forward = format!("{method} {slash}{path} {version}\r\n").into_bytes();
    const HOP: [&str; 7] = [
        "connection",
        "keep-alive",
        "proxy-authorization",
        "proxy-connection",
        "te",
        "trailer",
        "upgrade",
    ];
    for (name, _, field) in &headers {
        if !HOP.iter().any(|hop| name.eq_ignore_ascii_case(hop)) {
            forward.extend_from_slice(field);
            forward.extend_from_slice(b"\r\n");
        }
    }
    forward.extend_from_slice(b"Connection: close\r\n\r\n");
    Ok(Request {
        host,
        port,
        body: Some(length),
        forward,
    })
}

/// Whether the last label is a number: resolvers read `127.1` or `0x7f.1` as an address.
fn ends_in_number(name: &str) -> bool {
    let name = name.strip_suffix('.').unwrap_or(name);
    let last = name.rsplit('.').next().unwrap_or_default();
    let digits = !last.is_empty() && last.bytes().all(|b| b.is_ascii_digit());
    digits || last.starts_with("0x")
}

fn labels(text: &str) -> bool {
    text.split('.').all(|label| {
        !label.is_empty()
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    })
}

/// The rules before any address is known. The name that may be resolved, in lower case and without
/// brackets; `None`: refused.
fn permitted(rules: &Network, connect: bool, host: &str, port: u16) -> Option<String> {
    // Port 80 is plain HTTP also inside a tunnel.
    if (!connect || port == 80) && !rules.allow_plain_http {
        return None;
    }
    let bracketed = host.strip_prefix('[').and_then(|h| h.strip_suffix(']'));
    let name = bracketed.unwrap_or(host).to_ascii_lowercase();
    let literal = name.parse::<IpAddr>().is_ok();
    let form = match literal {
        true => rules.allow_ip_literals,
        false => bracketed.is_none() && !ends_in_number(&name),
    };
    let listed = rules.allow.iter().any(|entry| {
        entry.ports.contains(&port)
            && match entry.host.strip_prefix("*.") {
                Some(domain) => {
                    !literal
                        && name
                            .strip_suffix(domain)
                            .and_then(|sub| sub.strip_suffix('.'))
                            .is_some_and(labels)
                }
                None => entry.host == name,
            }
    });
    (form && listed).then_some(name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Class {
    Public,
    /// With `allowPrivateRanges` only.
    Private,
    Never,
}

fn class_v4(ip: Ipv4Addr) -> Class {
    /// Metadata services outside link-local.
    const METADATA: [Ipv4Addr; 3] = [
        Ipv4Addr::new(100, 100, 100, 200),
        Ipv4Addr::new(168, 63, 129, 16),
        Ipv4Addr::new(192, 0, 0, 192),
    ];
    let [a, b, ..] = ip.octets();
    // From 224 on: multicast, the reserved block and broadcast.
    if a == 0 || a == 127 || a >= 224 || ip.is_link_local() || METADATA.contains(&ip) {
        Class::Never
    } else if ip.is_private()
        || (a == 100 && (64..128).contains(&b))
        || (a == 198 && (b == 18 || b == 19))
    {
        Class::Private
    } else {
        Class::Public
    }
}

fn class_v6(ip: Ipv6Addr) -> Class {
    /// The metadata service of Google Cloud.
    const METADATA: Ipv6Addr = Ipv6Addr::new(0xfd20, 0xce, 0, 0, 0, 0, 0, 0x254);
    let s = ip.segments();
    // `::/96` holds `::`, loopback and the old compatible addresses.
    if matches!(s, [0, 0, 0, 0, 0, 0, ..])
        || ip.is_unicast_link_local()
        || ip.is_multicast()
        || ip == METADATA
        // The services of AWS.
        || matches!(s, [0xfd00, 0x0ec2, ..])
        // The NAT64 prefix for local use: what stands behind it is not known.
        || matches!(s, [0x64, 0xff9b, 1, ..])
    {
        Class::Never
    } else if ip.is_unique_local()
        // Site-local.
        || s[0] & 0xffc0 == 0xfec0
    {
        Class::Private
    } else {
        Class::Public
    }
}

/// The IPv4 address inside an IPv6 one: mapped or translated, NAT64, 6to4.
fn embedded(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    let (high, low) = match ip.segments() {
        [0, 0, 0, 0, 0, 0xffff, h, l]
        | [0, 0, 0, 0, 0xffff, 0, h, l]
        | [0x64, 0xff9b, 0, 0, 0, 0, h, l]
        | [0x2002, h, l, ..] => (h, l),
        _ => return None,
    };
    Some(Ipv4Addr::from(u32::from(high) << 16 | u32::from(low)))
}

/// Whether a connection may go to this address. `None`: that depends on whether the address is one
/// of this node, and the machine cannot tell now.
fn may_connect(ip: IpAddr, private: bool, own: &dyn Fn(IpAddr) -> Option<bool>) -> Option<bool> {
    let inner = match ip {
        IpAddr::V6(v6) => embedded(v6).map(IpAddr::V4),
        IpAddr::V4(_) => None,
    };
    let range = |ip| match ip {
        IpAddr::V4(v4) => class_v4(v4),
        IpAddr::V6(v6) => class_v6(v6),
    };
    match inner.map_or(range(ip), |inner| range(inner).max(range(ip))) {
        Class::Never => Some(false),
        // With the flag an address of this node may be reached too.
        _ if private => Some(true),
        Class::Private => Some(false),
        Class::Public => {
            let found: Vec<_> = inner.into_iter().chain([ip]).map(own).collect();
            if found.contains(&Some(true)) {
                Some(false)
            } else if found.contains(&None) {
                None
            } else {
                Some(true)
            }
        }
    }
}

/// Whether nothing at `socket` answers a request. A test cannot ask for a failed connect: the tests
/// of this binary start children all the time, and a child holds a copy of the listener from its
/// fork to its exec. Shown with a child held there, on macOS: the connect then succeeds after the
/// stop, and nobody accepts. A `shutdown` of the listener fails there with `ENOTCONN` and changes
/// nothing. That this is what failed full runs is likely and not proven.
#[cfg(test)]
pub(crate) fn unanswered(socket: &std::path::Path) -> bool {
    let Ok(mut stream) = UnixStream::connect(socket) else {
        return true;
    };
    // It fails when the other end is gone, and then the read does not block either.
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let sent = stream.write_all(b"CONNECT a.example:443 HTTP/1.1\r\n\r\n");
    sent.is_err() || !matches!(stream.read(&mut [0]), Ok(1))
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader};
    use std::net::TcpListener;

    use wb_domain::policy::NetworkAllow;

    use super::hello::build;
    use super::*;
    use crate::identity::testing::TempDir;

    const PUBLIC: &str = "93.184.216.34";
    const SECRET: &str = "hunter2-hunter2";

    fn rules(allow: &[(&str, &[u16])]) -> Network {
        Network {
            allow: allow
                .iter()
                .map(|(host, ports)| NetworkAllow {
                    host: (*host).to_owned(),
                    ports: ports.to_vec(),
                })
                .collect(),
            allow_ip_literals: false,
            allow_private_ranges: false,
            allow_plain_http: false,
        }
    }

    fn redactor() -> Arc<Redactor> {
        Arc::new(Redactor::with_secrets(vec![("key".into(), SECRET.into())]).unwrap())
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn a_target_passes_with_its_exact_host_and_port() {
        let mut r = rules(&[("a.example", &[443]), ("*.b.example", &[8443])]);
        let tunnel = |r: &Network, host: &str, port| permitted(r, true, host, port);
        assert_eq!(tunnel(&r, "a.example", 443).as_deref(), Some("a.example"));
        assert_eq!(tunnel(&r, "A.Example", 443).as_deref(), Some("a.example"));
        assert!(tunnel(&r, "x.b.example", 8443).is_some());
        assert!(tunnel(&r, "y.x_1.b.example", 8443).is_some());
        for (host, port) in [
            ("a.example", 22),
            ("a.example.", 443),
            ("aa.example", 443),
            ("x.a.example", 443),
            ("b.example", 8443),
            ("xb.example", 8443),
            (".b.example", 8443),
            ("x..b.example", 8443),
            ("x/y.b.example", 8443),
            ("b.example.evil", 8443),
            ("x.b.example", 443),
        ] {
            assert_eq!(tunnel(&r, host, port), None, "{host}:{port}");
        }
        // A plain request only with the flag.
        assert_eq!(permitted(&r, false, "a.example", 443), None);
        r.allow_plain_http = true;
        assert!(permitted(&r, false, "a.example", 443).is_some());
    }

    #[test]
    fn a_tunnel_to_port_80_needs_the_plain_http_flag() {
        let mut r = rules(&[("a.example", &[80])]);
        assert_eq!(permitted(&r, true, "a.example", 80), None);
        r.allow_plain_http = true;
        assert!(permitted(&r, true, "a.example", 80).is_some());
    }

    #[test]
    fn a_literal_needs_the_flag_and_its_entry() {
        let mut r = rules(&[(PUBLIC, &[443]), ("*.1", &[443]), ("127.1", &[443])]);
        assert_eq!(permitted(&r, true, PUBLIC, 443), None, "no flag");
        r.allow_ip_literals = true;
        assert_eq!(permitted(&r, true, PUBLIC, 443).as_deref(), Some(PUBLIC));
        for (host, port) in [(PUBLIC, 80), ("93.184.216.35", 443), ("[2001:db8::1]", 443)] {
            assert_eq!(permitted(&r, true, host, port), None, "{host}:{port}");
        }
        // Forms that a resolver reads as an address are neither literals nor names.
        for host in ["127.1", "10.0.0.01", "0x7f.0.0.1", "2130706433", "a.0x1"] {
            r.allow[0].host = host.to_owned();
            assert_eq!(permitted(&r, true, host, 443), None, "{host}");
        }
        // Brackets are for IPv6 only.
        r.allow[0].host = "a.example".to_owned();
        assert_eq!(permitted(&r, true, "[a.example]", 443), None);
    }

    #[test]
    fn every_range_is_refused_or_needs_the_flag() {
        let never = [
            "127.0.0.1",
            "127.255.255.254",
            "169.254.169.254",
            "169.254.0.1",
            "0.0.0.0",
            "0.1.2.3",
            "224.0.0.1",
            "239.255.255.255",
            "255.255.255.255",
            "240.0.0.1",
            "100.100.100.200",
            "168.63.129.16",
            "192.0.0.192",
            "::",
            "::1",
            "::2",
            "fe80::1",
            "febf::1",
            "ff02::1",
            "fd00:ec2::254",
            "fd00:ec2::23",
            "fd00:ec2:ffff::1",
            "fd20:ce::254",
            "64:ff9b:1::5db8:d822",
        ];
        let private = [
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "100.64.0.1",
            "100.127.255.255",
            "198.18.0.1",
            "198.19.255.255",
            "fc00::1",
            "fd12:3456::1",
            "fec0::1",
            "fd00:ec3::1",
            "fd20:ce::253",
        ];
        let public = [
            PUBLIC,
            "1.1.1.1",
            "100.63.255.255",
            "100.128.0.1",
            "172.32.0.1",
            "198.20.0.1",
            "223.255.255.255",
            "2606:4700::1111",
            "64:ff9b::5db8:d822",
            "::ffff:93.184.216.34",
            "2002:5db8:d822::1",
        ];
        let none: &dyn Fn(IpAddr) -> Option<bool> = &|_| Some(false);
        for (list, without, with) in [
            (&never[..], false, false),
            (&private[..], false, true),
            (&public[..], true, true),
        ] {
            for address in list {
                let found = |private| may_connect(ip(address), private, none);
                assert_eq!(found(false), Some(without), "{address}");
                assert_eq!(found(true), Some(with), "{address}");
            }
        }
    }

    #[test]
    fn ipv4_inside_ipv6_is_checked_as_ipv4_too() {
        let none: &dyn Fn(IpAddr) -> Option<bool> = &|_| Some(false);
        for form in [
            "::ffff:127.0.0.1",
            "::ffff:0:127.0.0.1",
            "64:ff9b::7f00:1",
            "64:ff9b:1::7f00:1",
            "2002:7f00:1::",
            "::ffff:169.254.169.254",
            "64:ff9b::a9fe:a9fe",
            "2002:a9fe:a9fe::1",
        ] {
            assert_eq!(may_connect(ip(form), true, none), Some(false), "{form}");
        }
        for form in ["::ffff:10.0.0.1", "64:ff9b::a00:1", "2002:a00:1::"] {
            assert_eq!(may_connect(ip(form), false, none), Some(false), "{form}");
            assert_eq!(may_connect(ip(form), true, none), Some(true), "{form}");
        }
    }

    #[test]
    fn an_address_of_the_node_is_private_also_when_it_is_public() {
        let own: &dyn Fn(IpAddr) -> Option<bool> = &|a| Some(a == ip(PUBLIC));
        for form in [PUBLIC, "::ffff:93.184.216.34", "2002:5db8:d822::1"] {
            assert_eq!(may_connect(ip(form), false, own), Some(false), "{form}");
            assert_eq!(may_connect(ip(form), true, own), Some(true), "{form}");
        }
        assert_eq!(is_own(ip("127.0.0.1")), Some(true));
        // A documentation address is nobody's.
        assert_eq!(is_own(ip("203.0.113.1")), Some(false));
    }

    #[test]
    fn a_plain_request_is_one_request_to_the_host_that_it_names() {
        let get = |head: &str| parse(format!("{head}\r\n\r\n").as_bytes());
        let request = get("POST http://a.example:8080/p?q=1 HTTP/1.1\r\n\
             Host: a.example:8080\r\nContent-Length: 3\r\nProxy-Authorization: Basic x\r\n\
             Connection: keep-alive\r\nUpgrade: h2c\r\nAccept: */*")
        .unwrap();
        assert_eq!((request.host.as_str(), request.port), ("a.example", 8080));
        assert_eq!(request.body, Some(3));
        assert_eq!(
            String::from_utf8(request.forward).unwrap(),
            "POST /p?q=1 HTTP/1.1\r\nHost: a.example:8080\r\nContent-Length: 3\r\n\
             Accept: */*\r\nConnection: close\r\n\r\n"
        );
        let bare = get("GET http://a.example HTTP/1.1\r\nhost: A.Example:80").unwrap();
        assert!(bare.forward.starts_with(b"GET / HTTP/1.1\r\n"));
        assert_eq!((bare.port, bare.body), (80, Some(0)));

        let refused = Err(Bad::Refused("a.example".into(), 80));
        for headers in [
            "Accept: */*",
            "Host: b.example",
            "Host: a.example:81",
            "Host: a.example\r\nHost: a.example",
            "Host: a.example\r\nTransfer-Encoding: chunked",
            "Host: a.example\r\ntransfer-encoding: identity",
            "Host: a.example\r\nContent-Length: +1",
            "Host: a.example\r\nContent-Length: 1, 1",
            "Host: a.example\r\nContent-Length: 1\r\nContent-Length: 1",
            "Host: a.example\r\nContent-Length: 99999999999999999999",
        ] {
            let head = format!("GET http://a.example/ HTTP/1.1\r\n{headers}");
            assert_eq!(get(&head), refused, "{headers}");
        }
        for head in [
            "GET /p HTTP/1.1\r\nHost: a.example",
            "GET https://a.example/ HTTP/1.1\r\nHost: a.example",
            "GET http://u:pw@a.example/ HTTP/1.1\r\nHost: a.example",
            "GET http://a.example/ HTTP/2\r\nHost: a.example",
            "GET  http://a.example/ HTTP/1.1\r\nHost: a.example",
            "GET http://a.example/ HTTP/1.1\r\nHost : a.example",
            "GET http://a.example/ HTTP/1.1\r\nHost: a.example\r\n folded",
            "GET http://a.example/ HTTP/1.1\r\nHost: a.example\nX: y",
            "GET http://a.example/ HTTP/1.1\r\nHost: a.example\rX: y",
            "GET http://a.example/ HTTP/1.1\r\nHost: a.example\r\nX: \0",
            "CONNECT a.example HTTP/1.1",
            "CONNECT a.example:0 HTTP/1.1",
            "CONNECT a.example:+443 HTTP/1.1",
            "CONNECT a.example:65536 HTTP/1.1",
            "CONNECT ::1:443 HTTP/1.1",
            "CONNECT [::1]x:443 HTTP/1.1",
            "CONNECT u@a.example:443 HTTP/1.1",
        ] {
            assert_eq!(get(head), Err(Bad::Unreadable), "{head:?}");
        }
        let v6 = get("CONNECT [2001:db8::1]:443 HTTP/1.1").unwrap();
        assert_eq!(
            (v6.host.as_str(), v6.port, v6.body),
            ("[2001:db8::1]", 443, None)
        );
    }

    #[test]
    fn random_bytes_never_panic() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let pieces: [&[u8]; 16] = [
            b"CONNECT ",
            b"GET ",
            b"http://",
            b"[",
            b"]",
            b":",
            b"@",
            b" ",
            b"HTTP/1.1",
            b"\r\n",
            b"\r\n\r\n",
            b"Host: ",
            b"a.example",
            b"443",
            b"Content-Length: ",
            "\u{e9}\u{20ac}".as_bytes(),
        ];
        let redactor = redactor();
        let mut r = rules(&[("*.example", &[443]), (PUBLIC, &[443])]);
        r.allow_ip_literals = true;
        for round in 0..20_000 {
            let mut head = Vec::new();
            for _ in 0..next() % 24 {
                match next() % 4 {
                    0 => head.push(next() as u8),
                    _ => head.extend_from_slice(pieces[next() as usize % pieces.len()]),
                }
            }
            if round % 2 == 0 {
                head.extend_from_slice(b"\r\n\r\n");
            }
            match parse(&head) {
                Ok(request) => {
                    permitted(&r, request.body.is_none(), &request.host, request.port);
                    label(&redactor, &request.host);
                }
                Err(Bad::Refused(host, _)) => drop(label(&redactor, &host)),
                Err(Bad::Unreadable) => {}
            }
            let text = String::from_utf8_lossy(&head);
            permitted(&r, true, &text, 443);
            authority(&text, None);
            let bits = u128::from(next()) << 64 | u128::from(next());
            may_connect(IpAddr::V6(bits.into()), false, &|_| Some(false));
            may_connect(IpAddr::V4((bits as u32).into()), false, &|_| Some(false));
        }
    }

    #[test]
    fn a_hostile_host_name_is_redacted_cleaned_and_cut() {
        let redactor = redactor();
        let shown = label(&redactor, &format!("{SECRET}.a.example"));
        assert!(
            !shown.contains("hunter2") && shown.ends_with(".a.example"),
            "{shown}"
        );
        assert_eq!(label(&redactor, "a\u{1b}[31m b\"\n\u{e9}"), "a?[31m?b???");
        // Redacted before the cut: no part of the secret is left at the end.
        let long = format!("{}{SECRET}", "a".repeat(HOST_SHOWN - 8));
        let shown = label(&redactor, &long);
        assert!(
            shown.len() <= HOST_SHOWN && !shown.contains("hunter2"),
            "{shown}"
        );
    }

    #[test]
    fn refusals_are_reported_at_once_and_then_once_in_each_window() {
        let window = Duration::from_secs(10);
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let t = |host: &str| (host.to_owned(), 443);
        let mut groups = Groups::default();
        assert_eq!(groups.note(t("a"), at(0), window), Some(t("a")));
        assert_eq!(groups.note(t("b"), at(1), window), None);
        assert_eq!(groups.note(t("c"), at(9), window), None);
        assert_eq!(groups.due(at(9), window), None);
        assert_eq!(groups.due(at(10), window), Some(t("c")));
        assert_eq!(groups.due(at(30), window), None, "nothing new");
        assert_eq!(groups.note(t("d"), at(30), window), Some(t("d")));
        assert_eq!(groups.note(t("e"), at(31), window), None);
        assert_eq!(groups.close(), Some(t("e")));
        assert!(groups.closed);
    }

    /// A proxy on a socket in a folder of its own. Names resolve by `names`; every connection is
    /// recorded and goes to `server` on loopback.
    struct Fixture {
        proxy: Option<Proxy>,
        reports: Arc<Mutex<Vec<Denied>>>,
        dialled: Arc<Mutex<Vec<SocketAddr>>>,
        /// Every report but the events, which are in `reports`.
        logged: Arc<Mutex<Vec<Report>>>,
        socket: PathBuf,
        _tmp: TempDir,
    }

    type Names = Box<dyn Fn(&str) -> Vec<&'static str> + Send + Sync>;

    fn names(of: impl Fn(&str) -> Vec<&'static str> + Send + Sync + 'static) -> Names {
        Box::new(of)
    }

    impl Fixture {
        fn new(rules: Network, names: Names, server: SocketAddr) -> Fixture {
            Fixture::with(rules, names, server, HEAD_LIMIT, WINDOW)
        }

        fn with(
            rules: Network,
            names: Names,
            server: SocketAddr,
            limit: Duration,
            window: Duration,
        ) -> Fixture {
            let (net, dialled) = Fixture::net(names, server);
            let net = Net {
                limit,
                window,
                ..net
            };
            Fixture::start(rules, net, dialled)
        }

        /// The machine of the tests, and the record of what it was asked to dial.
        fn net(names: Names, server: SocketAddr) -> (Net, Arc<Mutex<Vec<SocketAddr>>>) {
            let dialled: Arc<Mutex<Vec<SocketAddr>>> = Arc::default();
            let record = Arc::clone(&dialled);
            let net = Net {
                resolve: Arc::new(move |host, _| Ok(names(host).iter().map(|a| ip(a)).collect())),
                connect: Box::new(move |to, limit| {
                    lock(&record).push(to);
                    TcpStream::connect_timeout(&server, limit)
                }),
                own: Box::new(|_| Some(false)),
                limit: HEAD_LIMIT,
                idle: IDLE,
                window: WINDOW,
            };
            (net, dialled)
        }

        fn start(rules: Network, net: Net, dialled: Arc<Mutex<Vec<SocketAddr>>>) -> Fixture {
            let tmp = TempDir::new();
            let run: OwnedFd = std::fs::File::open(tmp.path()).unwrap().into();
            let reports: Arc<Mutex<Vec<Denied>>> = Arc::default();
            let record = Arc::clone(&reports);
            let logged: Arc<Mutex<Vec<Report>>> = Arc::default();
            let lines = Arc::clone(&logged);
            let report = Box::new(move |report| match report {
                Report::Denied(denied) => lock(&record).push(denied),
                line => lock(&lines).push(line),
            });
            let proxy = Proxy::start_with(&run, rules, redactor(), report, net).unwrap();
            Fixture {
                proxy: Some(proxy),
                reports,
                dialled,
                logged,
                socket: tmp.path().join(SOCKET),
                _tmp: tmp,
            }
        }

        fn connect(&self) -> UnixStream {
            let stream = UnixStream::connect(&self.socket).unwrap();
            let limit = Some(Duration::from_secs(5));
            stream.set_read_timeout(limit).unwrap();
            stream
        }

        /// Everything that the proxy answers to `request`, up to its close.
        fn ask(&self, request: &str) -> String {
            let mut stream = self.connect();
            // The proxy may close before it has taken everything.
            let _ = stream.write_all(request.as_bytes());
            read_all(&stream)
        }

        fn status(&self, target: &str) -> String {
            let answer = self.ask(&format!("CONNECT {target} HTTP/1.1\r\n\r\n"));
            answer.lines().next().unwrap_or_default().to_owned()
        }

        fn logged(&self, count: usize) -> Vec<Report> {
            let until = Instant::now() + Duration::from_secs(5);
            while lock(&self.logged).len() < count {
                assert!(Instant::now() < until, "{:?}", lock(&self.logged));
                thread::sleep(TICK);
            }
            lock(&self.logged).clone()
        }

        fn count(&self) -> u32 {
            self.proxy.as_ref().unwrap().count()
        }

        fn stop(&mut self) -> Vec<Denied> {
            self.proxy.take().unwrap().stop();
            lock(&self.reports).clone()
        }
    }

    fn read_all(stream: &UnixStream) -> String {
        String::from_utf8_lossy(&read_bytes(stream)).into_owned()
    }

    fn read_bytes(mut stream: &UnixStream) -> Vec<u8> {
        let mut answer = Vec::new();
        // A reset after the answer is an end too.
        let _ = stream.read_to_end(&mut answer);
        answer
    }

    const HEAD: &str = "CONNECT a.example:443 HTTP/1.1\r\n\r\n";
    /// The 200 of a tunnel, and with it all that the proxy says when it refuses after the 200.
    const OPEN: &str = "HTTP/1.1 200 Connection Established\r\n\r\n";

    /// A server that records what each connection sends until its end, one record for each.
    fn recorder() -> (SocketAddr, mpsc::Receiver<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (send, got) = mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let send = send.clone();
                thread::spawn(move || {
                    let mut read = Vec::new();
                    let _ = (&stream).read_to_end(&mut read);
                    let _ = send.send(read);
                });
            }
        });
        (address, got)
    }

    /// What the server of `recorder` got from the next connection that has ended.
    fn delivered(got: &mpsc::Receiver<Vec<u8>>) -> Vec<u8> {
        got.recv_timeout(Duration::from_secs(5))
            .expect("the server connection ends")
    }

    /// The answer of the proxy to `CONNECT target` and then `bytes`, after which the client ends its
    /// side; up to the close.
    fn tunnel_answer(fixture: &Fixture, target: &str, bytes: &[u8]) -> Vec<u8> {
        let mut stream = fixture.connect();
        // The proxy may close before it has taken everything.
        let _ = stream.write_all(format!("CONNECT {target} HTTP/1.1\r\n\r\n").as_bytes());
        let _ = stream.write_all(bytes);
        let _ = stream.shutdown(Shutdown::Write);
        read_bytes(&stream)
    }

    /// Waits until no connection is left in the proxy.
    fn quiet(fixture: &Fixture) {
        let shared = Arc::clone(&fixture.proxy.as_ref().unwrap().shared);
        let until = Instant::now() + Duration::from_secs(5);
        while !lock(&shared.open).streams.is_empty() || shared.places.load(Ordering::SeqCst) > 0 {
            assert!(Instant::now() < until, "a connection stays");
            thread::sleep(TICK);
        }
    }

    fn refused_line(host: &str, port: u16) -> Report {
        Report::Refused {
            host: host.to_owned(),
            port,
        }
    }

    /// A server that sends back what it gets, on every connection.
    fn echo() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                thread::spawn(move || io::copy(&mut &stream, &mut &stream));
            }
        });
        address
    }

    /// A server of one connection: it reads until nothing comes for a moment, answers and ends.
    fn server() -> (SocketAddr, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (send, got) = mpsc::channel();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_millis(300)))
                .unwrap();
            let mut read = Vec::new();
            let _ = stream.read_to_end(&mut read);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\n\r\nseen");
            let _ = send.send(String::from_utf8_lossy(&read).into_owned());
        });
        (address, got)
    }

    const FORBIDDEN: &str = "HTTP/1.1 403 Forbidden";

    fn allowed(host: &str, port: u16, sent: u64, received: u64) -> Report {
        Report::Allowed {
            host: host.to_owned(),
            port,
            sent,
            received,
        }
    }

    #[test]
    fn an_allowed_host_gets_a_tunnel_to_the_address_that_was_checked() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        // The second answer is bad: a proxy that asks again would connect there.
        let names = names(move |_| match counted.fetch_add(1, Ordering::SeqCst) {
            0 => vec![PUBLIC],
            _ => vec!["127.0.0.1"],
        });
        let fixture = Fixture::new(rules(&[("a.example", &[443])]), names, echo());
        let mut stream = fixture.connect();
        // The first part of the hello comes with the head, and it belongs to the tunnel, after the
        // verdict. What comes behind the hello is the tunnel's.
        let hello = build::hello(Some("a.example"));
        let (early, late) = hello.split_at(hello.len() / 2);
        stream
            .write_all(&[HEAD.as_bytes(), early].concat())
            .unwrap();
        stream.write_all(late).unwrap();
        stream.write_all(b"after").unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        assert_eq!(
            read_bytes(&stream),
            [OPEN.as_bytes(), &hello, b"after"].concat()
        );
        assert_eq!(*lock(&fixture.dialled), [SocketAddr::new(ip(PUBLIC), 443)]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(fixture.count(), 0);
        // The hello and "after" there and back.
        let bytes = hello.len() as u64 + 5;
        assert_eq!(fixture.logged(1), [allowed("a.example", 443, bytes, bytes)]);
    }

    #[test]
    fn a_refusal_answers_403_counts_and_connects_nowhere() {
        let names = names(|host| match host {
            "mixed.example" => vec![PUBLIC, "10.0.0.1"],
            "meta.example" => vec!["::ffff:169.254.169.254"],
            _ => vec![PUBLIC],
        });
        let allow = rules(&[("mixed.example", &[443]), ("meta.example", &[443])]);
        let mut fixture = Fixture::new(allow, names, echo());
        for target in [
            "mixed.example:443",
            "meta.example:443",
            "other.example:443",
            "mixed.example:22",
            "93.184.216.34:443",
        ] {
            assert_eq!(fixture.status(target), FORBIDDEN, "{target}");
        }
        assert_eq!(fixture.count(), 5);
        assert!(lock(&fixture.dialled).is_empty());
        // The first at once, the rest with the stop.
        let denied = |host: &str, port, count| Denied {
            host: host.to_owned(),
            port,
            count,
        };
        assert_eq!(
            fixture.stop(),
            [
                denied("mixed.example", 443, 1),
                denied("93.184.216.34", 443, 5)
            ]
        );
        assert!(unanswered(&fixture.socket));
    }

    /// The event is grouped, the log is not: a target in the middle of a window is in it.
    #[test]
    fn each_refusal_has_its_log_line_with_the_host_redacted() {
        let mut fixture = Fixture::new(rules(&[]), names(|_| vec![]), echo());
        for target in ["a.example:1", "b.example:2", &format!("{SECRET}.example:3")] {
            assert_eq!(fixture.status(target), FORBIDDEN);
        }
        // Nothing readable: not counted, and no line that could repeat it.
        assert!(
            fixture
                .ask("CONNECT x y z\r\n\r\n")
                .starts_with("HTTP/1.1 400")
        );
        assert_eq!(fixture.stop().len(), 2);
        let logged = lock(&fixture.logged).clone();
        let refused = |host: &str, port| Report::Refused {
            host: host.to_owned(),
            port,
        };
        assert_eq!(
            logged[..2],
            [refused("a.example", 1), refused("b.example", 2)]
        );
        assert_eq!(logged.len(), 3);
        assert!(!format!("{logged:?}").contains(SECRET), "{logged:?}");
    }

    #[test]
    fn an_allowed_connection_that_reaches_nothing_has_its_line() {
        let closed = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let names = names(|host| match host {
            "dead.example" => vec![PUBLIC],
            "private.example" => vec!["10.0.0.1"],
            _ => vec![],
        });
        let hosts = ["dead.example", "unknown.example", "private.example"];
        let allow = rules(&hosts.map(|h| (h, &[443u16][..])));
        let mut fixture = Fixture::new(allow, names, closed);
        for host in hosts {
            fixture.status(&format!("{host}:443"));
        }
        fixture.logged(3);
        fixture.stop();
        let logged = lock(&fixture.logged).clone();
        assert_eq!(logged.len(), 3, "{logged:?}");
        assert!(logged.contains(&allowed("dead.example", 443, 0, 0)));
        assert!(logged.contains(&allowed("unknown.example", 443, 0, 0)));
        // Refused by its address: a refusal and no `Allowed`.
        assert!(logged.contains(&Report::Refused {
            host: "private.example".into(),
            port: 443
        }));
    }

    /// The tree is dead while its request is still being decided: once `stop` is back, nothing
    /// answers and that decision counts nothing.
    #[test]
    fn a_decision_that_comes_after_the_stop_counts_nothing() {
        let (entered, inside) = mpsc::channel();
        let (release, held) = mpsc::channel::<()>();
        let held = Mutex::new(held);
        let private = names(move |_| {
            let _ = entered.send(());
            let _ = lock(&held).recv();
            vec!["10.0.0.1"]
        });
        let mut fixture = Fixture::new(rules(&[("a.example", &[443])]), private, echo());
        let mut stream = fixture.connect();
        stream
            .write_all(b"CONNECT a.example:443 HTTP/1.1\r\n\r\n")
            .unwrap();
        inside.recv_timeout(Duration::from_secs(5)).unwrap();
        let proxy = fixture.proxy.as_mut().unwrap();
        proxy.stop();
        assert!(unanswered(&fixture.socket));
        release.send(()).unwrap();
        // The threads of the connection hold its place until they are done.
        let until = Instant::now() + Duration::from_secs(5);
        while proxy.shared.places.load(Ordering::SeqCst) > 0 {
            assert!(Instant::now() < until);
            thread::sleep(TICK);
        }
        assert_eq!(proxy.count(), 0);
        assert!(lock(&fixture.reports).is_empty());
    }

    #[test]
    fn a_stop_reports_the_line_of_an_open_connection_once() {
        let allow = rules(&[("a.example", &[443])]);
        let mut fixture = Fixture::new(allow, names(|_| vec![PUBLIC]), echo());
        let mut stream = fixture.connect();
        stream.write_all(HEAD.as_bytes()).unwrap();
        // The answer first: these bytes do not come with the head.
        let mut answer = [0; 39];
        stream.read_exact(&mut answer).unwrap();
        let hello = build::hello(Some("a.example"));
        stream.write_all(&hello).unwrap();
        let mut back = vec![0; hello.len()];
        stream.read_exact(&mut back).unwrap();
        assert_eq!(back, hello);
        thread::sleep(Duration::from_millis(50));
        fixture.stop();
        let n = hello.len() as u64;
        let line = [allowed("a.example", 443, n, n)];
        assert_eq!(*lock(&fixture.logged), line);
        thread::sleep(Duration::from_millis(100));
        assert_eq!(*lock(&fixture.logged), line, "also its end reported it");
    }

    /// The same stop while the proxy still waits for the hello: the line is reported once, with
    /// nothing sent, and no refusal comes with it.
    #[test]
    fn a_stop_reports_the_line_of_a_connection_that_waits_for_its_hello_once() {
        let allow = rules(&[("a.example", &[443])]);
        let mut fixture = Fixture::new(allow, names(|_| vec![PUBLIC]), echo());
        let mut stream = fixture.connect();
        stream.write_all(HEAD.as_bytes()).unwrap();
        let mut answer = [0; 39];
        stream.read_exact(&mut answer).unwrap();
        thread::sleep(Duration::from_millis(50));
        assert!(fixture.stop().is_empty());
        let line = [allowed("a.example", 443, 0, 0)];
        assert_eq!(*lock(&fixture.logged), line);
        thread::sleep(Duration::from_millis(100));
        assert_eq!(*lock(&fixture.logged), line, "also its end reported it");
        assert_eq!(read_bytes(&stream), b"");
    }

    /// The thread of this connection is still busy: only the stop can report it in time.
    #[test]
    fn a_stop_reports_the_line_of_a_connection_that_waits_for_the_resolver() {
        let (entered, waiting) = mpsc::channel();
        let names = names(move |_| {
            let _ = entered.send(());
            thread::sleep(Duration::from_secs(2));
            vec![]
        });
        let mut fixture = Fixture::new(rules(&[("a.example", &[443])]), names, echo());
        let mut stream = fixture.connect();
        stream
            .write_all(b"CONNECT a.example:443 HTTP/1.1\r\n\r\n")
            .unwrap();
        waiting.recv_timeout(Duration::from_secs(5)).unwrap();
        fixture.stop();
        assert_eq!(*lock(&fixture.logged), [allowed("a.example", 443, 0, 0)]);
    }

    #[test]
    fn above_100_lines_of_a_kind_in_a_window_the_rest_is_one_sum() {
        let window = Duration::from_secs(10);
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut groups = Groups::default();
        for _ in 0..LINES {
            assert!(groups.line(at(0), 1, 2));
            assert!(groups.refusal(at(0)), "a budget of their own");
        }
        assert!(!groups.line(at(1), 5, 7));
        assert!(!groups.line(at(9), 1, u64::MAX));
        assert!(!groups.refusal(at(9)));
        assert_eq!(groups.rest(at(9), window), [None, None]);
        let rest = Rest {
            connections: 2,
            sent: 6,
            received: u64::MAX,
        };
        let refused = Report::RefusedRest { refusals: 1 };
        assert_eq!(
            groups.rest(at(10), window),
            [Some(Report::Rest(rest)), Some(refused)]
        );
        assert_eq!(groups.rest(at(30), window), [None, None]);
        assert!(
            groups.line(at(30), 0, 0) && groups.refusal(at(30)),
            "a new window"
        );
    }

    /// The window is set full here, so that the speed of the machine does not matter.
    #[test]
    fn the_rest_is_reported_when_its_window_ends_and_at_a_stop() {
        for stop in [false, true] {
            let allow = rules(&[("a.example", &[443])]);
            let mut fixture = Fixture::new(allow, names(|_| vec![]), echo());
            let shared = Arc::clone(&fixture.proxy.as_ref().unwrap().shared);
            {
                let mut groups = lock(&shared.groups);
                groups.since = Some(Instant::now());
                groups.lines = LINES;
                groups.refusals = LINES;
            }
            fixture.status("a.example:443");
            assert_eq!(fixture.status("b.example:443"), FORBIDDEN);
            assert_eq!(fixture.count(), 1, "also without a line");
            let until = Instant::now() + Duration::from_secs(5);
            while lock(&shared.groups).rest.connections == 0 {
                assert!(Instant::now() < until, "the connection does not end");
                thread::sleep(TICK);
            }
            assert!(lock(&fixture.logged).is_empty());
            if stop {
                fixture.stop();
            } else {
                lock(&shared.groups).since = Instant::now().checked_sub(WINDOW);
            }
            let rest = Rest {
                connections: 1,
                ..Rest::default()
            };
            assert_eq!(
                fixture.logged(2),
                [Report::Rest(rest), Report::RefusedRest { refusals: 1 }]
            );
        }
    }

    #[test]
    fn a_bind_error_that_says_nothing_leaves_it_open() {
        use rustix::io::Errno;

        assert_eq!(own_if(Ok(())), Some(true));
        for (errno, own) in [
            (Errno::ADDRNOTAVAIL, Some(false)),
            (Errno::AFNOSUPPORT, Some(false)),
            (Errno::MFILE, None),
            (Errno::NFILE, None),
            (Errno::NOBUFS, None),
            (Errno::ACCESS, None),
            (Errno::INVAL, None),
        ] {
            assert_eq!(own_if(Err(errno.into())), own, "{errno:?}");
        }
        // This machine: loopback is own, and no public address is by mistake.
        assert_eq!(is_own(ip("127.0.0.1")), Some(true));
        for public in [
            PUBLIC,
            "2606:4700::1111",
            "::ffff:93.184.216.34",
            "64:ff9b::5db8:d822",
        ] {
            assert_eq!(is_own(ip(public)), Some(false), "{public}");
        }
        // Only where the answer matters does its absence show.
        let unknown: &dyn Fn(IpAddr) -> Option<bool> = &|_| None;
        for (address, without, with) in [
            (PUBLIC, None, Some(true)),
            ("10.0.0.1", Some(false), Some(true)),
            ("127.0.0.1", Some(false), Some(false)),
        ] {
            assert_eq!(
                may_connect(ip(address), false, unknown),
                without,
                "{address}"
            );
            assert_eq!(may_connect(ip(address), true, unknown), with, "{address}");
        }
    }

    #[test]
    fn an_address_that_may_be_own_is_not_dialled_and_counts_nothing() {
        let (net, dialled) = Fixture::net(names(|_| vec![PUBLIC]), echo());
        let net = Net {
            own: Box::new(|_| None),
            ..net
        };
        let fixture = Fixture::start(rules(&[("a.example", &[443])]), net, dialled);
        assert_eq!(fixture.status("a.example:443"), "HTTP/1.1 502 Bad Gateway");
        assert_eq!(fixture.count(), 0);
        assert!(lock(&fixture.dialled).is_empty());
        assert_eq!(fixture.logged(1), [allowed("a.example", 443, 0, 0)]);
    }

    #[test]
    fn an_address_that_does_not_answer_leaves_time_for_the_next() {
        let server = echo();
        let (net, dialled) = Fixture::net(names(|_| vec![PUBLIC, "1.1.1.1"]), server);
        let net = Net {
            connect: Box::new(move |to, limit| {
                if to.ip() == ip(PUBLIC) {
                    thread::sleep(limit);
                    return Err(io::ErrorKind::TimedOut.into());
                }
                TcpStream::connect_timeout(&server, limit)
            }),
            limit: Duration::from_secs(2),
            ..net
        };
        let fixture = Fixture::start(rules(&[("a.example", &[443])]), net, dialled);
        let mut stream = fixture.connect();
        stream
            .write_all(b"CONNECT a.example:443 HTTP/1.1\r\n\r\n")
            .unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        let answer = read_all(&stream);
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    }

    /// A model server that does not stream may think for longer than one read limit.
    #[test]
    fn a_slow_server_answers_a_client_that_waits() {
        let slow = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut allow = rules(&[("a.example", &[80])]);
        allow.allow_plain_http = true;
        let server = slow.local_addr().unwrap();
        let (net, dialled) = Fixture::net(names(|_| vec![PUBLIC]), server);
        let net = Net {
            idle: Duration::from_millis(100),
            ..net
        };
        let fixture = Fixture::start(allow, net, dialled);
        let mut stream = fixture.connect();
        stream
            .write_all(b"GET http://a.example/ HTTP/1.1\r\nHost: a.example\r\n\r\n")
            .unwrap();
        let (mut held, _) = slow.accept().unwrap();
        held.read_exact(&mut [0; 4]).unwrap();
        thread::sleep(Duration::from_millis(600));
        held.write_all(b"HTTP/1.1 200 OK\r\n\r\nlate").unwrap();
        drop(held);
        assert_eq!(read_all(&stream), "HTTP/1.1 200 OK\r\n\r\nlate");
    }

    #[test]
    fn a_silent_server_does_not_hold_a_plain_request_whose_client_is_gone() {
        // Nothing comes back from it.
        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut allow = rules(&[("a.example", &[80])]);
        allow.allow_plain_http = true;
        let server = silent.local_addr().unwrap();
        let (net, dialled) = Fixture::net(names(|_| vec![PUBLIC]), server);
        let net = Net {
            idle: Duration::from_millis(200),
            ..net
        };
        let fixture = Fixture::start(allow, net, dialled);
        let mut stream = fixture.connect();
        stream
            .write_all(b"GET http://a.example/ HTTP/1.1\r\nHost: a.example\r\n\r\n")
            .unwrap();
        // The client goes only when the server has the request, and waits.
        let (mut held, _) = silent.accept().unwrap();
        held.read_exact(&mut [0; 4]).unwrap();
        drop(stream);
        let logged = fixture.logged(1);
        assert!(
            matches!(logged[..], [Report::Allowed { received: 0, .. }]),
            "{logged:?}"
        );
    }

    #[test]
    fn the_end_of_a_head_is_found_across_two_reads() {
        let fixture = Fixture::new(rules(&[]), names(|_| vec![]), echo());
        let head = "CONNECT a.example:1 HTTP/1.1\r\n\r\n";
        for cut in 1..=3 {
            let mut stream = fixture.connect();
            let (first, second) = head.split_at(head.len() - cut);
            stream.write_all(first.as_bytes()).unwrap();
            thread::sleep(Duration::from_millis(50));
            stream.write_all(second.as_bytes()).unwrap();
            assert!(read_all(&stream).starts_with(FORBIDDEN), "{cut}");
        }
    }

    #[test]
    fn a_held_refusal_is_reported_when_its_window_ends() {
        let window = Duration::from_millis(200);
        let fixture = Fixture::with(rules(&[]), names(|_| vec![]), echo(), HEAD_LIMIT, window);
        assert_eq!(fixture.status("a.example:1"), FORBIDDEN);
        assert_eq!(fixture.status("b.example:2"), FORBIDDEN);
        let until = Instant::now() + Duration::from_secs(5);
        while lock(&fixture.reports).len() < 2 {
            assert!(Instant::now() < until, "not reported");
            thread::sleep(TICK);
        }
        let last = lock(&fixture.reports).last().cloned().unwrap();
        assert_eq!((last.host.as_str(), last.count), ("b.example", 2));
    }

    #[test]
    fn a_plain_request_passes_once_and_nothing_after_its_body() {
        let (address, got) = server();
        let mut allow = rules(&[("a.example", &[80])]);
        allow.allow_plain_http = true;
        let fixture = Fixture::new(allow, names(|_| vec![PUBLIC]), address);
        let second = "GET http://other.example/ HTTP/1.1\r\nHost: other.example\r\n\r\n";
        let mut stream = fixture.connect();
        let head = "POST http://a.example/p HTTP/1.1\r\nHost: a.example\r\nContent-Length: 6";
        stream
            .write_all(format!("{head}\r\n\r\nabc").as_bytes())
            .unwrap();
        thread::sleep(Duration::from_millis(50));
        stream.write_all(format!("def{second}").as_bytes()).unwrap();
        assert_eq!(read_all(&stream), "HTTP/1.1 200 OK\r\n\r\nseen");
        let forwarded = "POST /p HTTP/1.1\r\nHost: a.example\r\nContent-Length: 6\r\n\
             Connection: close\r\n\r\nabcdef";
        assert_eq!(got.recv_timeout(Duration::from_secs(5)).unwrap(), forwarded);
        assert_eq!(lock(&fixture.dialled).len(), 1);
        let sent = forwarded.len() as u64;
        assert_eq!(fixture.logged(1), [allowed("a.example", 80, sent, 23)]);
    }

    #[test]
    fn a_plain_request_that_is_refused_counts() {
        let mut allow = rules(&[("a.example", &[80])]);
        let get = "GET http://a.example/ HTTP/1.1\r\nHost: a.example\r\n\r\n";
        let flagless = Fixture::new(allow.clone(), names(|_| vec![PUBLIC]), echo());
        assert!(flagless.ask(get).starts_with(FORBIDDEN));
        allow.allow_plain_http = true;
        let fixture = Fixture::new(allow, names(|_| vec![PUBLIC]), echo());
        let chunked = get.replace("\r\n\r\n", "\r\nTransfer-Encoding: chunked\r\n\r\n");
        assert!(fixture.ask(&chunked).starts_with(FORBIDDEN));
        assert_eq!((flagless.count(), fixture.count()), (1, 1));
        assert!(lock(&fixture.dialled).is_empty());
    }

    #[test]
    fn what_is_no_refusal_does_not_count() {
        let names = names(|host| match host {
            "a.example" => vec![PUBLIC],
            _ => vec![],
        });
        let allow = rules(&[("a.example", &[443]), ("gone.example", &[443])]);
        // Nothing listens: the connection fails.
        let closed = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let fixture = Fixture::new(allow, names, closed);
        assert_eq!(
            fixture.status("gone.example:443"),
            "HTTP/1.1 502 Bad Gateway"
        );
        assert_eq!(fixture.status("a.example:443"), "HTTP/1.1 502 Bad Gateway");
        assert!(fixture.ask("nonsense\r\n\r\n").starts_with("HTTP/1.1 400 "));
        let long = format!("CONNECT {}", "a".repeat(HEAD_MAX));
        assert!(fixture.ask(&long).starts_with("HTTP/1.1 431 "));
        let fits = format!(
            "CONNECT b.example:443 HTTP/1.1\r\nX: {}\r\n\r\n",
            "a".repeat(HEAD_MAX - 50)
        );
        assert!(fixture.ask(&fits).starts_with(FORBIDDEN));
        assert_eq!(fixture.count(), 1);
    }

    #[test]
    fn a_slow_head_ends_at_its_limit() {
        let limit = Duration::from_millis(300);
        let fixture = Fixture::with(rules(&[]), names(|_| vec![]), echo(), limit, WINDOW);
        let mut stream = fixture.connect();
        let began = Instant::now();
        // Each part in time for a limit that starts again; not for one over the whole head.
        for part in [
            "CONNECT",
            " a.",
            "exa",
            "mple",
            ":443",
            " HTTP/1.1",
            "\r\n",
            "\r\n",
        ] {
            if stream.write_all(part.as_bytes()).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(read_all(&stream), "");
        assert!(began.elapsed() >= limit);
        assert_eq!(fixture.count(), 0);
    }

    #[test]
    fn the_65th_connection_is_not_served() {
        let fixture = Fixture::new(rules(&[]), names(|_| vec![]), echo());
        let held: Vec<UnixStream> = (0..PLACES).map(|_| fixture.connect()).collect();
        assert!(
            read_all(&fixture.connect()).starts_with("HTTP/1.1 503 "),
            "the 65th"
        );
        drop(held);
        let until = Instant::now() + Duration::from_secs(5);
        while fixture.status("a.example:1") != FORBIDDEN {
            assert!(Instant::now() < until, "no place came free");
            thread::sleep(TICK);
        }
    }

    /// The same with the tunnels open: each has sent its hello and has it back.
    #[test]
    fn the_65th_connection_is_not_served_while_the_others_have_open_tunnels() {
        let allow = rules(&[("a.example", &[443])]);
        let fixture = Fixture::new(allow, names(|_| vec![PUBLIC]), echo());
        let hello = build::hello(Some("a.example"));
        let held: Vec<UnixStream> = (0..PLACES)
            .map(|_| {
                let mut stream = fixture.connect();
                stream
                    .write_all(&[HEAD.as_bytes(), &hello].concat())
                    .unwrap();
                let mut back = vec![0; OPEN.len() + hello.len()];
                stream.read_exact(&mut back).unwrap();
                assert_eq!(back, [OPEN.as_bytes(), &hello].concat());
                stream
            })
            .collect();
        assert!(
            read_all(&fixture.connect()).starts_with("HTTP/1.1 503 "),
            "the 65th"
        );
        drop(held);
        let until = Instant::now() + Duration::from_secs(5);
        while fixture.status("b.example:1") != FORBIDDEN {
            assert!(Instant::now() < until, "no place came free");
            thread::sleep(TICK);
        }
        assert_eq!(fixture.count(), 1, "only the last one was refused");
    }

    /// A connection that has its 200 and waits for its hello keeps its place too.
    #[test]
    fn the_65th_connection_is_not_served_while_the_others_wait_for_their_hello() {
        let allow = rules(&[("a.example", &[443])]);
        let fixture = Fixture::new(allow, names(|_| vec![PUBLIC]), echo());
        let held: Vec<UnixStream> = (0..PLACES)
            .map(|_| {
                let mut stream = fixture.connect();
                stream.write_all(HEAD.as_bytes()).unwrap();
                stream.read_exact(&mut [0; 39]).unwrap();
                stream
            })
            .collect();
        assert!(
            read_all(&fixture.connect()).starts_with("HTTP/1.1 503 "),
            "the 65th"
        );
        drop(held);
        let until = Instant::now() + Duration::from_secs(5);
        while fixture.status("b.example:1") != FORBIDDEN {
            assert!(Instant::now() < until, "no place came free");
            thread::sleep(TICK);
        }
        assert_eq!(fixture.count(), 1, "only the last one was refused");
    }

    #[test]
    fn an_unfinished_resolution_keeps_its_place() {
        let (release, held) = mpsc::channel::<()>();
        let held = Mutex::new(held);
        let names = names(move |_| {
            let _ = lock(&held).recv_timeout(Duration::from_secs(10));
            vec![PUBLIC]
        });
        let allow = rules(&[("a.example", &[443])]);
        let limit = Duration::from_millis(200);
        let fixture = Fixture::with(allow, names, echo(), limit, WINDOW);
        assert_eq!(
            fixture.status("a.example:443"),
            "HTTP/1.1 504 Gateway Timeout"
        );
        let places = || {
            fixture
                .proxy
                .as_ref()
                .unwrap()
                .shared
                .places
                .load(Ordering::SeqCst)
        };
        thread::sleep(Duration::from_millis(100));
        assert_eq!(places(), 1);
        drop(release);
        let until = Instant::now() + Duration::from_secs(5);
        while places() > 0 {
            assert!(Instant::now() < until, "the place stays taken");
            thread::sleep(TICK);
        }
    }

    #[test]
    fn a_stop_ends_the_open_tunnels() {
        let allow = rules(&[("a.example", &[443])]);
        let mut fixture = Fixture::new(allow, names(|_| vec![PUBLIC]), echo());
        let mut stream = fixture.connect();
        stream
            .write_all(b"CONNECT a.example:443 HTTP/1.1\r\n\r\n")
            .unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.starts_with("HTTP/1.1 200"), "{line}");
        let shared = Arc::clone(&fixture.proxy.as_ref().unwrap().shared);
        assert!(fixture.stop().is_empty());
        let mut rest = Vec::new();
        reader.read_to_end(&mut rest).expect("the tunnel ends");
        let until = Instant::now() + Duration::from_secs(5);
        while !lock(&shared.open).streams.is_empty() {
            assert!(Instant::now() < until, "a connection stays");
            thread::sleep(TICK);
        }
    }

    /// A refused tunnel: the answer is the 200 and nothing else, the server got no byte, and the
    /// refusal is counted once.
    fn assert_refused_after_the_200(
        fixture: &Fixture,
        got: &mpsc::Receiver<Vec<u8>>,
        answer: &[u8],
        count: u32,
        what: &str,
    ) {
        assert_eq!(String::from_utf8_lossy(answer), OPEN, "{what}");
        assert_eq!(delivered(got), b"", "{what}: nothing reached the server");
        assert_eq!(fixture.count(), count, "{what}");
    }

    #[test]
    fn t12e01_a_hello_that_names_another_host_is_refused_and_nothing_reaches_the_server() {
        let (server, got) = recorder();
        let allow = rules(&[("a.example", &[443]), ("*.b.example", &[443])]);
        let mut fixture = Fixture::new(allow, names(|_| vec![PUBLIC]), server);
        let cases = [
            ("a.example:443", "b.example"),
            ("a.example:443", "a.example.evil"),
            ("a.example:443", "xa.example"),
            ("a.example:443", "*.example"),
            // The wildcard entry lets a name of its domain pass, and no other name carries it.
            ("x.b.example:443", "y.b.example"),
            ("x.b.example:443", "*.b.example"),
            ("x.b.example:443", "b.example"),
        ];
        for (i, (target, name)) in cases.into_iter().enumerate() {
            let answer = tunnel_answer(&fixture, target, &build::hello(Some(name)));
            let count = u32::try_from(i + 1).unwrap();
            assert_refused_after_the_200(&fixture, &got, &answer, count, name);
        }
        // A real client, and bytes that come behind the head.
        let mut stream = fixture.connect();
        let hello = build::rustls("b.example");
        stream
            .write_all(&[HEAD.as_bytes(), &hello].concat())
            .unwrap();
        assert_eq!(read_all(&stream), OPEN);
        assert_eq!(delivered(&got), b"");
        assert_eq!(fixture.count(), 8);
        // One refusal, one line and no line of an allowed connection; the event is grouped.
        let denied = fixture.stop();
        assert_eq!(denied.len(), 2, "{denied:?}");
        assert_eq!(denied.last().map(|d| d.count), Some(8));
        let logged = lock(&fixture.logged).clone();
        assert_eq!(logged.len(), 8, "{logged:?}");
        assert!(logged.iter().all(|l| matches!(l, Report::Refused { .. })));
        assert_eq!(logged[0], refused_line("a.example", 443));
        assert_eq!(logged[4], refused_line("x.b.example", 443));
        assert!(unanswered(&fixture.socket));
    }

    #[test]
    fn t12e02_a_hello_that_names_the_host_passes_unchanged() {
        let allow = rules(&[("a.example", &[443]), ("*.b.example", &[443])]);
        let fixture = Fixture::new(allow, names(|_| vec![PUBLIC]), echo());
        let a = build::hello(Some("a.example"));
        let cases = [
            ("a.example:443", a.clone()),
            // Case and a dot at the end, on either side.
            ("a.example:443", build::hello(Some("A.Example"))),
            ("a.example:443", build::hello(Some("a.example."))),
            ("A.EXAMPLE:443", a.clone()),
            ("x.b.example:443", build::hello(Some("x.b.example"))),
            // A real client, and the longest hello that is complete within 16 KiB.
            ("a.example:443", build::rustls("a.example")),
            ("a.example:443", build::sized("a.example", HELLO_MAX)),
            // The same hello in records of one byte.
            ("a.example:443", build::records(&a[5..], 1)),
        ];
        let mut sent = 0;
        for (target, hello) in &cases {
            let answer = tunnel_answer(&fixture, target, hello);
            assert_eq!(answer, [OPEN.as_bytes(), hello].concat(), "{target}");
            sent += hello.len() as u64;
        }
        assert_eq!(fixture.count(), 0);
        let logged = fixture.logged(cases.len());
        let total: u64 = logged
            .iter()
            .map(|l| match l {
                Report::Allowed { sent, received, .. } => {
                    assert_eq!(sent, received);
                    *sent
                }
                other => panic!("{other:?}"),
            })
            .sum();
        assert_eq!(total, sent);
    }

    #[test]
    fn t12e02_a_hello_that_comes_in_pieces_passes_unchanged() {
        let fixture = Fixture::new(
            rules(&[("a.example", &[443])]),
            names(|_| vec![PUBLIC]),
            echo(),
        );
        let hello = build::hello(Some("a.example"));
        let mut stream = fixture.connect();
        stream.write_all(HEAD.as_bytes()).unwrap();
        // Pieces, with time between them: the proxy reads more than once.
        for piece in hello.chunks(hello.len() / 5 + 1) {
            stream.write_all(piece).unwrap();
            thread::sleep(Duration::from_millis(30));
        }
        stream.shutdown(Shutdown::Write).unwrap();
        assert_eq!(read_bytes(&stream), [OPEN.as_bytes(), &hello].concat());
        assert_eq!(fixture.count(), 0);
    }

    #[test]
    fn t12e03_bytes_that_are_not_a_hello_are_refused_without_the_flag() {
        let (server, got) = recorder();
        let mut fixture = Fixture::new(
            rules(&[("a.example", &[443])]),
            names(|_| vec![PUBLIC]),
            server,
        );
        let cases: [(&str, &[u8]); 6] = [
            ("plain HTTP", b"GET / HTTP/1.1\r\nHost: a.example\r\n\r\n"),
            ("SSH banner", b"SSH-2.0-OpenSSH_9.6\r\n"),
            ("raw bytes", b"\x00\x01\x02\x03"),
            ("alert record", b"\x15\x03\x03\x00\x02\x02\x28"),
            ("record of data", b"\x17\x03\x03\x00\x01\x00"),
            // One byte is enough, also when the client then ends.
            ("one byte", b"G"),
        ];
        for (i, (what, bytes)) in cases.into_iter().enumerate() {
            let answer = tunnel_answer(&fixture, "a.example:443", bytes);
            let count = u32::try_from(i + 1).unwrap();
            assert_refused_after_the_200(&fixture, &got, &answer, count, what);
        }
        assert_eq!(fixture.stop().last().map(|d| d.count), Some(6));
        assert_eq!(lock(&fixture.logged).len(), 6);
    }

    #[test]
    fn t12e04_a_request_line_passes_with_the_flag() {
        let mut allow = rules(&[("a.example", &[80, 443])]);
        allow.allow_plain_http = true;
        let fixture = Fixture::new(allow, names(|_| vec![PUBLIC]), echo());
        let get = b"GET / HTTP/1.1\r\nHost: a.example\r\n\r\n";
        let old = b"POST /p HTTP/1.0\r\n\r\nbody";
        for (target, bytes) in [
            ("a.example:80", &get[..]),
            ("a.example:80", old),
            ("a.example:443", get),
        ] {
            let answer = tunnel_answer(&fixture, target, bytes);
            assert_eq!(answer, [OPEN.as_bytes(), bytes].concat(), "{target}");
        }
        // The request line alone, then the client ends: the end of the line is the verdict.
        let line = b"GET / HTTP/1.1\r\n";
        let answer = tunnel_answer(&fixture, "a.example:80", line);
        assert_eq!(answer, [OPEN.as_bytes(), line].concat());
        // A hello passes too, with its name compared.
        let hello = build::hello(Some("a.example"));
        let answer = tunnel_answer(&fixture, "a.example:443", &hello);
        assert_eq!(answer, [OPEN.as_bytes(), &hello].concat());
        assert_eq!(fixture.count(), 0);
        // The flag does not open another name in a hello.
        let other = build::hello(Some("b.example"));
        let answer = tunnel_answer(&fixture, "a.example:443", &other);
        assert_eq!(answer, OPEN.as_bytes());
        assert_eq!(fixture.count(), 1);
    }

    #[test]
    fn t12e22_bytes_that_are_neither_http_nor_a_hello_are_refused_with_the_flag() {
        let (server, got) = recorder();
        let mut allow = rules(&[("a.example", &[80, 443])]);
        allow.allow_plain_http = true;
        let mut fixture = Fixture::new(allow, names(|_| vec![PUBLIC]), server);
        let cases: [(&str, &[u8]); 7] = [
            ("SSH banner", b"SSH-2.0-OpenSSH_9.6\r\n"),
            ("raw bytes", b"\x00\x01\x02\x03"),
            ("HTTP/2 preface", b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n"),
            ("a version that is no version", b"GET / HTTP/9.9\r\n"),
            ("a record of data", b"\x17\x03\x03\x00\x01\x00"),
            // Text that never gets an end of line, and then the client ends.
            ("undecided text", b"SSH-2.0-no-end-of-line"),
            ("a line that stops in its version", b"GET / HTTP/1."),
        ];
        for (i, (what, bytes)) in cases.into_iter().enumerate() {
            let port = if i % 2 == 0 { "80" } else { "443" };
            let answer = tunnel_answer(&fixture, &format!("a.example:{port}"), bytes);
            let count = u32::try_from(i + 1).unwrap();
            assert_refused_after_the_200(&fixture, &got, &answer, count, what);
        }
        assert_eq!(fixture.stop().last().map(|d| d.count), Some(7));
    }

    #[test]
    fn t12e22_undecided_text_is_refused_when_the_time_is_over() {
        let (server, got) = recorder();
        let mut allow = rules(&[("a.example", &[443])]);
        allow.allow_plain_http = true;
        let limit = Duration::from_millis(300);
        let fixture = Fixture::with(allow, names(|_| vec![PUBLIC]), server, limit, WINDOW);
        let mut stream = fixture.connect();
        // The client stays and says no more.
        stream
            .write_all(&[HEAD.as_bytes(), b"SSH-2.0-no-end-of-line"].concat())
            .unwrap();
        let began = Instant::now();
        assert_eq!(read_all(&stream), OPEN);
        assert!(began.elapsed() >= limit);
        assert_eq!(delivered(&got), b"");
        assert_eq!(fixture.count(), 1);
        // The same bytes of TLS that stop inside the hello are not a refusal.
        let hello = build::hello(Some("a.example"));
        let mut stream = fixture.connect();
        stream
            .write_all(&[HEAD.as_bytes(), &hello[..20]].concat())
            .unwrap();
        assert_eq!(read_all(&stream), OPEN);
        assert_eq!(delivered(&got), b"");
        assert_eq!(fixture.count(), 1);
    }

    #[test]
    fn t12e05_a_hello_without_a_server_name_is_refused() {
        let (server, got) = recorder();
        let mut allow = rules(&[("a.example", &[443]), (PUBLIC, &[443])]);
        allow.allow_ip_literals = true;
        let mut with_flag = allow.clone();
        with_flag.allow_plain_http = true;
        for rules in [allow, with_flag] {
            let fixture = Fixture::new(rules, names(|_| vec![PUBLIC]), server);
            let cases = [
                (
                    "a.example",
                    "no extension",
                    build::record(&build::message(&build::start())),
                ),
                (
                    "a.example",
                    "an empty block",
                    build::record(&build::message(&build::body(&[]))),
                ),
                ("a.example", "other extensions only", build::hello(None)),
                // A client that connects to an address sends no name; so no TLS passes there.
                (PUBLIC, "a real client, an address", build::rustls(PUBLIC)),
            ];
            for (i, (host, what, hello)) in cases.into_iter().enumerate() {
                let answer = tunnel_answer(&fixture, &format!("{host}:443"), &hello);
                let count = u32::try_from(i + 1).unwrap();
                assert_refused_after_the_200(&fixture, &got, &answer, count, what);
            }
        }
    }

    #[test]
    fn t12e06_a_hello_that_needs_byte_16385_is_refused() {
        let (server, got) = recorder();
        let fixture = Fixture::new(
            rules(&[("a.example", &[443])]),
            names(|_| vec![PUBLIC]),
            server,
        );
        // 16,384 bytes in all, with the record header and what came behind the head, pass; one byte
        // more is refused, also when all of it is written at once.
        let fits = build::sized("a.example", HELLO_MAX);
        let answer = tunnel_answer(&fixture, "a.example:443", &fits);
        // The recorder does not answer; what it got is what passed.
        assert_eq!(answer, OPEN.as_bytes());
        assert_eq!(delivered(&got), fits);
        assert_eq!(fixture.count(), 0);
        let over = build::sized("a.example", HELLO_MAX + 1);
        let answer = tunnel_answer(&fixture, "a.example:443", &over);
        assert_refused_after_the_200(&fixture, &got, &answer, 1, "16,385 bytes");
        // A record that says it is the longest one allowed, with the bytes that come with the head.
        let mut stream = fixture.connect();
        let long = [vec![0x16, 3, 1, 0x40, 0], vec![1; HELLO_MAX]].concat();
        stream
            .write_all(&[HEAD.as_bytes(), &long[..4000]].concat())
            .unwrap();
        let _ = stream.write_all(&long[4000..]);
        assert_eq!(read_all(&stream), OPEN);
        assert_eq!(delivered(&got), b"");
        // The record is the longest that is allowed, and its message never ends in time.
        assert_eq!(fixture.count(), 2);
    }

    /// A client that stops inside a hello, or sends nothing, broke no rule.
    #[test]
    fn t12e06_a_hello_that_is_not_complete_in_time_closes_the_tunnel_and_counts_nothing() {
        let (server, got) = recorder();
        let limit = Duration::from_millis(300);
        let allow = rules(&[("a.example", &[443])]);
        let fixture = Fixture::with(allow, names(|_| vec![PUBLIC]), server, limit, WINDOW);
        let hello = build::hello(Some("a.example"));
        for (what, bytes) in [
            ("no byte", &hello[..0]),
            ("a part", &hello[..hello.len() - 1]),
        ] {
            let mut stream = fixture.connect();
            stream
                .write_all(&[HEAD.as_bytes(), bytes].concat())
                .unwrap();
            let began = Instant::now();
            assert_eq!(read_all(&stream), OPEN, "{what}");
            assert!(began.elapsed() >= limit, "{what}");
            assert_eq!(delivered(&got), b"", "{what}");
            assert_eq!(fixture.count(), 0, "{what}");
            // The client ends instead: the same.
            let answer = tunnel_answer(&fixture, "a.example:443", bytes);
            assert_eq!(answer, OPEN.as_bytes(), "{what}, closed by the client");
            assert_eq!(delivered(&got), b"", "{what}, closed by the client");
            assert_eq!(fixture.count(), 0, "{what}, closed by the client");
        }
        quiet(&fixture);
        let lines = lock(&fixture.logged).clone();
        assert!(
            lines
                .iter()
                .all(|l| matches!(l, Report::Allowed { sent: 0, .. })),
            "{lines:?}"
        );
        assert!(lock(&fixture.reports).is_empty());
    }

    /// One time for the whole wait: a client that sends a byte now and then cannot hold it longer.
    #[test]
    fn t12e06_the_time_limit_is_one_deadline_and_not_one_for_each_read() {
        let limit = Duration::from_millis(400);
        let allow = rules(&[("a.example", &[443])]);
        let fixture = Fixture::with(allow, names(|_| vec![PUBLIC]), echo(), limit, WINDOW);
        let hello = build::hello(Some("a.example"));
        let mut stream = fixture.connect();
        stream.write_all(HEAD.as_bytes()).unwrap();
        let writer = stream.try_clone().unwrap();
        let drip = thread::spawn(move || {
            let mut writer = writer;
            // A byte each 100 ms: each is in time for a limit that starts again, and the hello
            // would be complete after more than 10 s.
            for byte in hello.iter().take(60) {
                if writer.write_all(&[*byte]).is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
        });
        let began = Instant::now();
        assert_eq!(read_all(&stream), OPEN);
        let took = began.elapsed();
        assert!(took >= limit && took < Duration::from_secs(3), "{took:?}");
        assert_eq!(fixture.count(), 0);
        drip.join().unwrap();
    }

    /// The three cases of the stop in the wait: no byte, a part of a hello, and with the flag text
    /// that is undecided. Nothing is counted or reported, and the connection ends at once.
    #[test]
    fn t12e06_a_stop_while_the_hello_is_awaited_closes_and_counts_nothing() {
        let hello = build::hello(Some("a.example"));
        let cases: [(&str, bool, &[u8]); 4] = [
            ("no byte", false, b""),
            ("a part of a hello", false, &hello[..30]),
            (
                "undecided text with the flag",
                true,
                b"SSH-2.0-no-end-of-line",
            ),
            ("a part of a hello with the flag", true, &hello[..30]),
        ];
        for (what, flag, bytes) in cases {
            let mut allow = rules(&[("a.example", &[443])]);
            allow.allow_plain_http = flag;
            let mut fixture = Fixture::new(allow, names(|_| vec![PUBLIC]), echo());
            let mut stream = fixture.connect();
            stream.write_all(HEAD.as_bytes()).unwrap();
            stream.read_exact(&mut [0; 39]).unwrap();
            stream.write_all(bytes).unwrap();
            // The proxy has read them when it has them in its buffer: no way to see that.
            thread::sleep(Duration::from_millis(100));
            let shared = Arc::clone(&fixture.proxy.as_ref().unwrap().shared);
            let began = Instant::now();
            assert!(fixture.stop().is_empty(), "{what}");
            assert_eq!(read_bytes(&stream), b"", "{what}: it closes");
            assert!(began.elapsed() < Duration::from_secs(5), "{what}");
            let until = Instant::now() + Duration::from_secs(5);
            while !lock(&shared.open).streams.is_empty() {
                assert!(Instant::now() < until, "{what}: a connection stays");
                thread::sleep(TICK);
            }
            assert_eq!(shared.count.load(Ordering::SeqCst), 0, "{what}");
            assert!(lock(&fixture.reports).is_empty(), "{what}");
            // The line that the stop reports is the allowed connection that sent nothing.
            assert_eq!(
                *lock(&fixture.logged),
                [allowed("a.example", 443, 0, 0)],
                "{what}"
            );
        }
    }

    /// The stop sets its flag first, and shuts the sockets down after it. A client that seems to end
    /// when the flag is set is ended by the proxy, and counts nothing, whatever it had sent. The flag
    /// is set by hand here, so that the stop has not closed the groups yet, which would hide it.
    #[test]
    fn t12e06_an_end_after_the_flag_of_the_stop_counts_nothing() {
        let mut allow = rules(&[("a.example", &[443])]);
        allow.allow_plain_http = true;
        let fixture = Fixture::new(allow, names(|_| vec![PUBLIC]), echo());
        let shared = Arc::clone(&fixture.proxy.as_ref().unwrap().shared);
        let mut stream = fixture.connect();
        stream.write_all(HEAD.as_bytes()).unwrap();
        stream.read_exact(&mut [0; 39]).unwrap();
        lock(&shared.open).stopped = true;
        stream.write_all(b"SSH-2.0-no-end-of-line").unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        assert_eq!(read_bytes(&stream), b"");
        quiet(&fixture);
        assert_eq!(shared.count.load(Ordering::SeqCst), 0);
        // Without the flag the same bytes and the same end are a refusal.
        let fixture = Fixture::new(
            fixture.proxy.as_ref().unwrap().shared.rules.clone(),
            names(|_| vec![PUBLIC]),
            echo(),
        );
        let answer = tunnel_answer(&fixture, "a.example:443", b"SSH-2.0-no-end-of-line");
        assert_eq!(answer, OPEN.as_bytes());
        assert_eq!(fixture.count(), 1);
    }

    /// A connection that was refused before the stop stays counted, and once.
    #[test]
    fn t12e06_a_refusal_before_the_stop_stays_counted_once() {
        let (server, got) = recorder();
        let mut fixture = Fixture::new(
            rules(&[("a.example", &[443])]),
            names(|_| vec![PUBLIC]),
            server,
        );
        let answer = tunnel_answer(&fixture, "a.example:443", b"GET / HTTP/1.1\r\n\r\n");
        assert_refused_after_the_200(&fixture, &got, &answer, 1, "plain HTTP");
        let denied = fixture.stop();
        assert_eq!(
            denied,
            [Denied {
                host: "a.example".into(),
                port: 443,
                count: 1
            }]
        );
        assert_eq!(*lock(&fixture.logged), [refused_line("a.example", 443)]);
    }

    /// A server that speaks first, as SSH does, gets nothing and is heard by no one until the verdict.
    #[test]
    fn t12e03_nothing_of_the_server_reaches_the_client_before_the_verdict() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = listener.local_addr().unwrap();
        let (seen, ended) = mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let seen = seen.clone();
                thread::spawn(move || {
                    let _ = (&stream).write_all(b"SSH-2.0-banner\r\n");
                    let mut got = Vec::new();
                    let _ = (&stream).read_to_end(&mut got);
                    let _ = seen.send(got);
                });
            }
        });
        let allow = rules(&[("a.example", &[443])]);
        let limit = Duration::from_millis(300);
        let fixture = Fixture::with(
            allow.clone(),
            names(|_| vec![PUBLIC]),
            server,
            limit,
            WINDOW,
        );
        // A refused client, a client that is still undecided when its time is over, and one that
        // ends. None of them reads the banner.
        let hello = build::hello(Some("b.example"));
        let answer = tunnel_answer(&fixture, "a.example:443", &hello);
        assert_eq!(answer, OPEN.as_bytes(), "refused");
        let mut stream = fixture.connect();
        stream.write_all(HEAD.as_bytes()).unwrap();
        assert_eq!(read_all(&stream), OPEN, "undecided, then the time");
        let answer = tunnel_answer(&fixture, "a.example:443", b"");
        assert_eq!(answer, OPEN.as_bytes(), "ended");
        for _ in 0..3 {
            let got = ended.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(got, b"", "nothing of the client reached the server");
        }
        // After the verdict the banner comes: the tunnel is open both ways.
        let fixture = Fixture::new(allow, names(|_| vec![PUBLIC]), server);
        let hello = build::hello(Some("a.example"));
        let answer = tunnel_answer(&fixture, "a.example:443", &hello);
        assert_eq!(answer, [OPEN.as_bytes(), b"SSH-2.0-banner\r\n"].concat());
        assert_eq!(ended.recv_timeout(Duration::from_secs(5)).unwrap(), hello);
    }

    /// The time limit of the wait must not outlive it: an open tunnel that is silent for longer than
    /// the limit stays open.
    #[test]
    fn t12e06_an_open_tunnel_stays_open_when_it_is_silent_for_longer_than_the_limit() {
        let limit = Duration::from_millis(300);
        let allow = rules(&[("a.example", &[443])]);
        let fixture = Fixture::with(allow, names(|_| vec![PUBLIC]), echo(), limit, WINDOW);
        let hello = build::hello(Some("a.example"));
        let mut stream = fixture.connect();
        stream
            .write_all(&[HEAD.as_bytes(), &hello].concat())
            .unwrap();
        let mut back = vec![0; OPEN.len() + hello.len()];
        stream.read_exact(&mut back).unwrap();
        thread::sleep(limit * 2);
        stream.write_all(b"x").unwrap();
        let mut one = [0; 1];
        stream.read_exact(&mut one).unwrap();
        assert_eq!(&one, b"x");
        assert_eq!(fixture.count(), 0);
    }

    /// The stop in the wait for the hello is the test above; this one stops an open tunnel.
    #[test]
    fn a_stop_ends_the_open_tunnels_after_the_hello() {
        let allow = rules(&[("a.example", &[443])]);
        let mut fixture = Fixture::new(allow, names(|_| vec![PUBLIC]), echo());
        let mut stream = fixture.connect();
        let hello = build::hello(Some("a.example"));
        stream
            .write_all(&[HEAD.as_bytes(), &hello].concat())
            .unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.starts_with("HTTP/1.1 200"), "{line}");
        // The tunnel carries the hello back: it is open.
        reader.read_line(&mut String::new()).unwrap();
        let mut back = vec![0; hello.len()];
        reader.read_exact(&mut back).unwrap();
        assert_eq!(back, hello);
        let shared = Arc::clone(&fixture.proxy.as_ref().unwrap().shared);
        assert!(fixture.stop().is_empty());
        let mut rest = Vec::new();
        reader.read_to_end(&mut rest).expect("the tunnel ends");
        let until = Instant::now() + Duration::from_secs(5);
        while !lock(&shared.open).streams.is_empty() {
            assert!(Instant::now() < until, "a connection stays");
            thread::sleep(TICK);
        }
        assert_eq!(shared.count.load(Ordering::SeqCst), 0);
    }

    /// The real resolver, connector and own-address rule, with no network beyond loopback.
    #[test]
    fn the_real_machine_refuses_loopback_by_name() {
        let tmp = TempDir::new();
        let run: OwnedFd = std::fs::File::open(tmp.path()).unwrap().into();
        let mut allow = rules(&[("localhost", &[443])]);
        allow.allow_private_ranges = true;
        let reports: Arc<Mutex<Vec<Report>>> = Arc::default();
        let record = Arc::clone(&reports);
        let report = move |report| lock(&record).push(report);
        let mut proxy = Proxy::start(&run, allow, redactor(), report).unwrap();
        let mut stream = UnixStream::connect(tmp.path().join(SOCKET)).unwrap();
        stream
            .write_all(b"CONNECT localhost:443 HTTP/1.1\r\n\r\n")
            .unwrap();
        assert!(read_all(&stream).starts_with(FORBIDDEN));
        assert_eq!(proxy.count(), 1);
        proxy.stop();
        // Refused by its address: the refusal and its event, and no line of an allowed connection.
        let reports = lock(&reports);
        assert!(
            matches!(reports[..], [Report::Refused { .. }, Report::Denied(_)]),
            "{reports:?}"
        );
    }
}
