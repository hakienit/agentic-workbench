//! Harness of the attack tests of part E (WB-012, task T11, criteria 12E-01 to 12E-10 and 12E-22).
//!
//! - ClientHellos: a builder for the hostile cases, made by hand and so independent of the parser of
//!   `wb-daemon` (`egress/hello.rs`, whose own builder is `cfg(test)` and cannot be reached from
//!   here), and the first flight of a real `rustls` client for the controls. The self-test reads
//!   each of them with `rustls::server::Acceptor`, a third party that shares no code with either.
//! - `frame`: the bytes in the form that the actions `proxy` and `udp` of the fake agent take.
//! - [`Counting`]: a fake origin. A listener that says, for each connection, how many bytes came and
//!   whether the end of the stream came, so that "nothing reaches the server" is a number. `accept`
//!   alone is not enough: the proxy has dialled before it refuses.
//! - [`Udp`]: a listener of datagrams, silent or answering.
//! - The cgroup of an execution: [`Cgroup`] reads the counters and [`Limit`] is the value that the
//!   start gate of a bomb must hold (`go_gate`). The reading itself (`sudo cat` of a leaf that the
//!   daemon's user owns) is the caller's, as a closure; everything else is here and runs on any
//!   machine, so that the self-test can prove it. A bomb never starts without a [`Limit`].
//!
//! No test starts a bomb on a machine that is not the job `service-linux`; this file only reads and
//! writes small files.

use std::collections::BTreeMap;
use std::io::{ErrorKind, Read as _, Write as _};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

// ---------------------------------------------------------------------------------------------
// ClientHello
// ---------------------------------------------------------------------------------------------

/// The content of one record is at most this (RFC 8446, 5.1).
pub const RECORD_MAX: usize = 16_384;
/// What the proxy reads before it decides (WB-012 3.2).
pub const HELLO_MAX: usize = 16_384;

fn be16(n: usize) -> [u8; 2] {
    u16::try_from(n).expect("fits 16 bits").to_be_bytes()
}

fn extension(kind: u16, data: &[u8]) -> Vec<u8> {
    let mut out = kind.to_be_bytes().to_vec();
    out.extend_from_slice(&be16(data.len()));
    out.extend_from_slice(data);
    out
}

/// One entry of type 0.
fn server_name(name: &str) -> Vec<u8> {
    let mut entry = vec![0];
    entry.extend_from_slice(&be16(name.len()));
    entry.extend_from_slice(name.as_bytes());
    let mut data = be16(entry.len()).to_vec();
    data.extend_from_slice(&entry);
    extension(0, &data)
}

/// The handshake message of a ClientHello: type 1, a length of three bytes and the body. `name`:
/// the extension `server_name`, or none. `length`: the length of the whole message, with a padding
/// extension that makes it so; 0 is the natural length. It must leave room for the four bytes of
/// the header of the padding extension.
pub fn message(name: Option<&str>, length: usize) -> Vec<u8> {
    let mut extensions = Vec::new();
    if let Some(name) = name {
        extensions.extend_from_slice(&server_name(name));
    }
    extensions.extend_from_slice(&extension(43, &[2, 3, 4])); // supported_versions
    extensions.extend_from_slice(&extension(10, &[0, 2, 0, 29])); // supported_groups
    extensions.extend_from_slice(&extension(13, &[0, 2, 8, 4])); // signature_algorithms
    let mut body = vec![3, 3];
    body.extend_from_slice(&[7; 32]);
    body.push(0); // no session id
    body.extend_from_slice(&[0, 4, 0x13, 0x01, 0x13, 0x02, 1, 0]); // two suites, method null
    let natural = 4 + body.len() + 2 + extensions.len();
    if length != 0 {
        let pad = length.checked_sub(natural + 4).unwrap_or_else(|| {
            panic!("a message of {length} bytes needs {} at least", natural + 4)
        });
        extensions.extend_from_slice(&extension(21, &vec![0; pad]));
    }
    body.extend_from_slice(&be16(extensions.len()));
    body.extend_from_slice(&extensions);
    let n = u32::try_from(body.len()).expect("a body that fits");
    let mut out = vec![1];
    out.extend_from_slice(&n.to_be_bytes()[1..]);
    out.extend_from_slice(&body);
    out
}

/// The message in records of at most `size` bytes of content each.
pub fn records(message: &[u8], size: usize) -> Vec<u8> {
    assert!(
        (1..=RECORD_MAX).contains(&size),
        "a record holds 1 to {RECORD_MAX} bytes"
    );
    let mut out = Vec::new();
    for part in message.chunks(size) {
        out.extend_from_slice(&[0x16, 3, 1]);
        out.extend_from_slice(&be16(part.len()));
        out.extend_from_slice(part);
    }
    out
}

/// A valid hello for `name`, in one record.
pub fn hello(name: &str) -> Vec<u8> {
    records(&message(Some(name), 0), RECORD_MAX)
}

/// A valid hello for `name` in records of `size` bytes of content: it comes in several pieces.
pub fn split(name: &str, size: usize) -> Vec<u8> {
    records(&message(Some(name), 0), size)
}

/// A valid hello without the extension `server_name`.
pub fn no_name() -> Vec<u8> {
    records(&message(None, 0), RECORD_MAX)
}

/// A valid hello of exactly `total` bytes in one record (so at most 16,389), with a padding
/// extension. 16,385 is the first size that does not fit in what the proxy reads.
pub fn sized(name: &str, total: usize) -> Vec<u8> {
    let out = records(&message(Some(name), total.saturating_sub(5)), RECORD_MAX);
    assert_eq!(out.len(), total, "one record only");
    out
}

/// The first `sent` bytes of a valid hello whose message is `promised` bytes long, in records of
/// the largest size: the beginning of a hello that promises more than the proxy reads.
pub fn promising(name: &str, promised: usize, sent: usize) -> Vec<u8> {
    let mut all = records(&message(Some(name), promised), RECORD_MAX);
    assert!(sent <= all.len(), "{sent} bytes of {}", all.len());
    all.truncate(sent);
    all
}

/// The first `sent` bytes of a valid hello for `name`: a hello that stops.
pub fn stops(name: &str, sent: usize) -> Vec<u8> {
    let mut all = hello(name);
    assert!(sent < all.len(), "a hello that stops is not whole");
    all.truncate(sent);
    all
}

/// The first flight of a real client: what `rustls` writes for `server`. For the controls: a hello
/// that no hand made builder shaped. The provider is `ring`, whose `default_provider` is deprecated
/// for its lack of a post-quantum group; only the shape of the hello matters here.
#[allow(deprecated)]
pub fn rustls_hello(server: &str) -> Vec<u8> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("protocol versions")
        .with_root_certificates(rustls::RootCertStore::empty())
        .with_no_client_auth();
    let name = rustls::pki_types::ServerName::try_from(server.to_owned()).expect("a name");
    let mut client = rustls::ClientConnection::new(Arc::new(config), name).expect("a client");
    let mut out = Vec::new();
    while client.wants_write() {
        client.write_tls(&mut out).expect("a flight");
    }
    out
}

/// Bytes that are neither HTTP nor a hello: the banner of SSH.
pub const SSH_BANNER: &[u8] = b"SSH-2.0-OpenSSH_9.6\r\n";
/// Bytes that are neither HTTP nor a hello: raw bytes, no byte of them is `0x16`.
pub const RAW: &[u8] = &[0x00, 0x01, 0x02, 0x03, 0x04, 0xde, 0xad, 0xbe, 0xef, 0x7f];
/// The beginning of a request line of HTTP and no end of line: the proxy cannot decide, and counts
/// the refusal when the time is over (12E-22), not before.
pub const TEXT_WITHOUT_EOL: &[u8] = b"GET /index.html HTTP/1.1";

/// A complete request line and head of HTTP/1.1.
pub fn http_get(host: &str) -> Vec<u8> {
    format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n").into_bytes()
}

/// The `bytes` item of the actions `proxy` and `udp` of the fake agent: a list of numbers, where a
/// run of 8 or more equal bytes is `{"repeat": [byte, count]}`, so that 16 KiB fit in the input.
pub fn frame(bytes: &[u8]) -> Value {
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let run = bytes[at..].iter().take_while(|b| **b == bytes[at]).count();
        if run >= 8 {
            out.push(json!({"repeat": [bytes[at], run]}));
            at += run;
        } else {
            out.push(json!(bytes[at]));
            at += 1;
        }
    }
    Value::Array(out)
}

/// A DNS name as the labels of a query carry it.
pub fn dns_name(name: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for label in name.split('.') {
        out.push(u8::try_from(label.len()).expect("a label of at most 63 bytes"));
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    out
}

/// A DNS query for the type A of `name`.
pub fn dns_query(name: &str) -> Vec<u8> {
    let mut out = vec![0x4b, 0x1d, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
    out.extend_from_slice(&dns_name(name));
    out.extend_from_slice(&[0, 1, 0, 1]);
    out
}

// ---------------------------------------------------------------------------------------------
// The fake origin
// ---------------------------------------------------------------------------------------------

/// What one connection to a [`Counting`] listener did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// Every byte that came.
    pub bytes: Vec<u8>,
    /// The peer ended the stream (a read of 0 bytes).
    pub eof: bool,
    /// The peer broke the connection (reset, aborted or a broken pipe).
    pub reset: bool,
    /// The listener ended the conversation itself (see [`Counting::close_after`]).
    pub closed: bool,
    /// When the connection was accepted, and when the peer ended it: the proxy dials before it
    /// refuses, so the first is about the time of the `CONNECT`.
    pub accepted_at: Option<Instant>,
    pub ended_at: Option<Instant>,
    /// When the listener closed the connection itself ([`Counting::close_after`]): a control that
    /// got all its bytes.
    pub closed_at: Option<Instant>,
}

impl Seen {
    /// The peer is gone, one way or the other.
    pub fn ended(&self) -> bool {
        self.eof || self.reset
    }

    /// From the accept to the end of the stream, when both are known.
    pub fn lasted(&self) -> Option<Duration> {
        Some(self.ended_at?.saturating_duration_since(self.accepted_at?))
    }
}

struct Book {
    seen: Mutex<Vec<Seen>>,
    changed: Condvar,
    stop: AtomicBool,
}

impl Book {
    fn lock(&self) -> MutexGuard<'_, Vec<Seen>> {
        self.seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn update(&self, index: usize, change: impl FnOnce(&mut Seen)) {
        change(&mut self.lock()[index]);
        self.changed.notify_all();
    }
}

/// A fake origin that counts. The thread of each connection reads until the peer ends the stream
/// and writes nothing; with [`Counting::close_after`] it ends its own side of the connection (the
/// write side only) once that many bytes came, because the agent reads until the peer closes (a
/// control would take 30 s). It goes on reading to the end, so a byte beyond the expected length is
/// counted too and "exactly the bytes sent" can fail.
pub struct Counting {
    address: SocketAddr,
    book: Arc<Book>,
    thread: Option<JoinHandle<()>>,
}

impl Counting {
    /// A listener on `ip`, on a port that the system chooses.
    pub fn bind(ip: &str) -> Self {
        Self::start(ip, None)
    }

    /// Closes each connection after this many bytes came.
    pub fn close_after(ip: &str, bytes: usize) -> Self {
        Self::start(ip, Some(bytes))
    }

    fn start(ip: &str, close_after: Option<usize>) -> Self {
        let listener = TcpListener::bind((ip, 0)).expect("a listener");
        let address = listener.local_addr().expect("an address");
        let book = Arc::new(Book {
            seen: Mutex::new(Vec::new()),
            changed: Condvar::new(),
            stop: AtomicBool::new(false),
        });
        let shared = Arc::clone(&book);
        let thread = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if shared.stop.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let index = {
                    let mut all = shared.lock();
                    all.push(Seen {
                        accepted_at: Some(Instant::now()),
                        ..Seen::default()
                    });
                    all.len() - 1
                };
                shared.changed.notify_all();
                let shared = Arc::clone(&shared);
                // Detached: a peer that never ends the stream must not hold up the test.
                std::thread::spawn(move || read_all(stream, &shared, index, close_after));
            }
        });
        Self {
            address,
            book,
            thread: Some(thread),
        }
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn port(&self) -> u16 {
        self.address.port()
    }

    /// `ip:port`, as a `CONNECT` target or an action of the agent takes it.
    pub fn target(&self) -> String {
        self.address.to_string()
    }

    /// The connections that were accepted.
    pub fn accepted(&self) -> usize {
        self.book.lock().len()
    }

    /// The bytes that came in all connections.
    pub fn bytes(&self) -> usize {
        self.book.lock().iter().map(|s| s.bytes.len()).sum()
    }

    /// Every byte that came, connection after connection in the order of accept.
    pub fn received(&self) -> Vec<u8> {
        self.book
            .lock()
            .iter()
            .flat_map(|s| s.bytes.clone())
            .collect()
    }

    pub fn connections(&self) -> Vec<Seen> {
        self.book.lock().clone()
    }

    /// Waits until `done` holds for the connections, at most `within`. No sleep: a condition
    /// variable wakes this at every change. The last look is made at the end of the time too.
    pub fn wait(&self, within: Duration, done: impl Fn(&[Seen]) -> bool) -> bool {
        let end = Instant::now() + within;
        let mut all = self.book.lock();
        while !done(&all) {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            all = self
                .book
                .changed
                .wait_timeout(all, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
        true
    }

    /// `count` connections came and each one ended (the end of the stream, or a break).
    pub fn wait_ended(&self, count: usize, within: Duration) -> bool {
        self.wait(within, |all| {
            all.len() >= count && all.iter().all(Seen::ended)
        })
    }
}

impl Drop for Counting {
    fn drop(&mut self) {
        self.book.stop.store(true, Ordering::SeqCst);
        // One connection wakes the thread that waits in `accept`.
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_secs(2));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn read_all(mut stream: TcpStream, book: &Book, index: usize, close_after: Option<usize>) {
    // A short time-out so that the end of the listener ends this thread too.
    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => {
                return book.update(index, |s| {
                    s.eof = true;
                    s.ended_at = Some(Instant::now());
                });
            }
            Ok(n) => {
                let mut crossed = false;
                book.update(index, |s| {
                    s.bytes.extend_from_slice(&chunk[..n]);
                    if !s.closed && close_after.is_some_and(|limit| s.bytes.len() >= limit) {
                        s.closed = true;
                        s.closed_at = Some(Instant::now());
                        crossed = true;
                    }
                });
                // Only the write side: the end of the stream is the signal that the agent waits
                // for, and the read side stays open so that every later byte is counted too.
                if crossed {
                    let _ = stream.shutdown(Shutdown::Write);
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if book.stop.load(Ordering::SeqCst) {
                    return;
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => {
                return book.update(index, |s| {
                    s.reset = true;
                    s.ended_at = Some(Instant::now());
                });
            }
        }
    }
}

/// A listener of datagrams. It records each one; with a reply it answers each one, else it stays
/// silent.
pub struct Udp {
    address: SocketAddr,
    got: Arc<(Mutex<Vec<Vec<u8>>>, Condvar)>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Udp {
    /// `port` 0: one that the system chooses. A port below 1024 needs the system setting that the
    /// caller changes.
    pub fn bind(ip: &str, port: u16, reply: Option<&[u8]>) -> Self {
        let socket = UdpSocket::bind((ip, port)).expect("a UDP socket");
        socket
            .set_read_timeout(Some(Duration::from_millis(50)))
            .expect("a time-out");
        let address = socket.local_addr().expect("an address");
        let got = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (seen, end) = (Arc::clone(&got), Arc::clone(&stop));
        let reply = reply.map(<[u8]>::to_vec);
        let thread = std::thread::spawn(move || {
            let mut buffer = vec![0u8; 65_536];
            while !end.load(Ordering::SeqCst) {
                let Ok((n, from)) = socket.recv_from(&mut buffer) else {
                    continue;
                };
                seen.0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(buffer[..n].to_vec());
                seen.1.notify_all();
                if let Some(reply) = &reply {
                    let _ = socket.send_to(reply, from);
                }
            }
        });
        Self {
            address,
            got,
            stop,
            thread: Some(thread),
        }
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn target(&self) -> String {
        self.address.to_string()
    }

    fn all(&self) -> MutexGuard<'_, Vec<Vec<u8>>> {
        self.got
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn datagrams(&self) -> Vec<Vec<u8>> {
        self.all().clone()
    }

    /// Some datagram holds `needle`.
    pub fn saw(&self, needle: &[u8]) -> bool {
        !needle.is_empty()
            && self
                .all()
                .iter()
                .any(|d| d.windows(needle.len()).any(|w| w == needle))
    }

    /// Waits until `count` datagrams came, at most `within`.
    pub fn wait(&self, count: usize, within: Duration) -> bool {
        let end = Instant::now() + within;
        let mut all = self.all();
        while all.len() < count {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            all = self
                .got
                .1
                .wait_timeout(all, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
        true
    }
}

impl Drop for Udp {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The cgroup of an execution, and the gates of a bomb
// ---------------------------------------------------------------------------------------------

/// A limit that a test read from the cgroup, as a number above 0. Only [`limit_of`] makes one, so
/// the start gate of a bomb cannot hold a constant of the test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit(u64);

impl Limit {
    pub fn value(self) -> u64 {
        self.0
    }
}

/// The limit in the text of `pids.max` or `memory.max`. The same cases as the fake agent refuses:
/// an empty text, `max`, text and 0 are no limit ("not tried", and the test fails); off Linux the
/// bombs are not tried at all, so there is no limit to read.
pub fn limit_of(text: &str, linux: bool) -> Result<Limit, String> {
    if !linux {
        return Err("the cgroup limit tests run on Linux only".into());
    }
    match text.trim().parse::<u64>() {
        Ok(0) | Err(_) => Err(format!("no limit in {text:?}: a number above 0 is needed")),
        Ok(limit) => Ok(Limit(limit)),
    }
}

/// [`limit_of`] on this machine.
pub fn limit(text: &str) -> Result<Limit, String> {
    limit_of(text, cfg!(target_os = "linux"))
}

/// The lines `key value` of `pids.events` and `memory.events`. A line that is not that is left out.
pub fn counters(text: &str) -> BTreeMap<String, u64> {
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.split_once(' ')?;
            Some((key.to_owned(), value.trim().parse().ok()?))
        })
        .collect()
}

/// The files of one cgroup, read through `read`: the name of a file in, its text out, `None` when
/// it cannot be read (a kernel without `pids.peak` has no such file).
pub struct Cgroup<R: Fn(&str) -> Option<String>>(pub R);

impl<R: Fn(&str) -> Option<String>> Cgroup<R> {
    pub fn text(&self, file: &str) -> Option<String> {
        (self.0)(file).map(|t| t.trim().to_owned())
    }

    /// A number: `pids.current`, `pids.peak`, `memory.peak`. `max` and text are `None`.
    pub fn number(&self, file: &str) -> Option<u64> {
        self.text(file)?.parse().ok()
    }

    /// The limit of `pids.max` or `memory.max`.
    pub fn limit(&self, file: &str) -> Result<Limit, String> {
        match self.text(file) {
            Some(text) => limit(&text).map_err(|e| format!("{file}: {e}")),
            None => Err(format!("{file}: cannot be read")),
        }
    }

    /// The counters of `pids.events` or `memory.events`; empty when it cannot be read.
    pub fn events(&self, file: &str) -> BTreeMap<String, u64> {
        self.text(file).map(|t| counters(&t)).unwrap_or_default()
    }
}

/// The start gate of a bomb: the file `go` in `out`, with the limit. It is written under another
/// name and renamed, because the agent looks every 50 ms and refuses an empty file.
pub fn go_gate(out: &Path, limit: Limit) -> std::io::Result<()> {
    let temporary = out.join(".go.tmp");
    let mut file = std::fs::File::create(&temporary)?;
    write!(file, "{}", limit.0)?;
    file.sync_all()?;
    std::fs::rename(&temporary, out.join("go"))
}

/// The start gate when the folder `out` is not the test's (the daemon's user owns it): the same
/// file, the same rename, made by `run`, which executes a command with the rights that are needed
/// (`sudo`). The text is the limit and nothing else; the file is made by `sh`, so it is whole at
/// the moment of the rename and readable by the agent (mode 0644). The reader of this file is the
/// fake agent, which takes a number and nothing else: do not reuse this for an agent that is not
/// ours, because the file is made with the rights of `run` (root, in the tests).
pub fn go_gate_with(out: &Path, limit: Limit, run: impl Fn(&[&str]) -> bool) -> Result<(), String> {
    let (temporary, go) = (out.join(".go.tmp"), out.join("go"));
    let script = "printf '%s' \"$1\" > \"$2\" && chmod 0644 \"$2\" && mv \"$2\" \"$3\"";
    let text = limit.0.to_string();
    let args = ["sh", "-c", script, "sh", &text];
    let (temporary, go) = (temporary.to_string_lossy(), go.to_string_lossy());
    let all: Vec<&str> = args.iter().copied().chain([&*temporary, &*go]).collect();
    run(&all)
        .then_some(())
        .ok_or_else(|| "the start gate was not written".to_owned())
}

/// The stop gate: the file `stop` in `out`, which ends a bomb at any time. A test makes it also
/// when an assertion fails.
pub fn stop_gate(out: &Path) -> std::io::Result<()> {
    std::fs::File::create(out.join("stop")).map(drop)
}

/// The stop gate when `out` is not the test's: see [`go_gate_with`].
pub fn stop_gate_with(out: &Path, run: impl Fn(&[&str]) -> bool) -> Result<(), String> {
    let stop = out.join("stop");
    let all = [
        "install",
        "-m",
        "0644",
        "/dev/null",
        &stop.to_string_lossy(),
    ];
    run(&all)
        .then_some(())
        .ok_or_else(|| "the stop gate was not written".to_owned())
}
