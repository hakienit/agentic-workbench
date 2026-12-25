//! The one connection that carries the three streams of a container. Our own, because the decoder
//! of `bollard` holds a whole frame in memory, as long as its header says (1.2 step 4).

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::engine::{API_PATH, TIME_LIMIT};

/// The head of the runtime's answer is a few lines.
const HEAD_MAX: usize = 8 * 1024;

fn invalid(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

/// Attaches to the container `id`, which the caller has checked: it goes into the request line.
/// Connection and answer together have the time limit of a call.
pub(super) fn attach(socket: &Path, id: &str) -> io::Result<UnixStream> {
    attach_within(socket, id, TIME_LIMIT)
}

fn attach_within(socket: &Path, id: &str, limit: Duration) -> io::Result<UnixStream> {
    let (socket, id, end) = (socket.to_owned(), id.to_owned(), Instant::now() + limit);
    within(limit, move || {
        upgrade(UnixStream::connect(socket)?, &id, end)
    })
}

/// `UnixStream::connect` has no time limit, and blocks while the runtime's queue is full.
/// ponytail: a connect that never returns leaves its thread behind, one for each such call; a
/// socket with `SO_SNDTIMEO` would end it, and needs the `net` feature of `rustix`.
fn within<T: Send + 'static>(
    limit: Duration,
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let (send, answer) = mpsc::channel();
    std::thread::Builder::new().spawn(move || {
        let _ = send.send(work());
    })?;
    answer
        .recv_timeout(limit)
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}

/// `end`: when the whole head must be there, so that the thread ends then too.
fn upgrade(mut socket: UnixStream, id: &str, end: Instant) -> io::Result<UnixStream> {
    socket.set_write_timeout(Some(TIME_LIMIT))?;
    // A connect that took all the time: the caller has given up, so nothing is asked any more.
    if end <= Instant::now() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    // The request of the measurement (2.2), which both runtimes answered with 101.
    write!(
        socket,
        "POST /{API_PATH}/containers/{id}/attach?stream=1&stdin=1&stdout=1&stderr=1 HTTP/1.1\r\n\
         Host: localhost\r\nUpgrade: tcp\r\nConnection: Upgrade\r\nContent-Length: 0\r\n\r\n"
    )?;
    // One byte at a time, so that nothing of the first frame is read with the head.
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= HEAD_MAX {
            return Err(invalid("the answer to attach is too long"));
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        socket.set_read_timeout(Some(left))?;
        // A read that runs out says `WouldBlock`: the same end as above.
        socket.read_exact(&mut byte).map_err(|e| match e.kind() {
            io::ErrorKind::WouldBlock => io::ErrorKind::TimedOut.into(),
            _ => e,
        })?;
        head.push(byte[0]);
    }
    if !head.starts_with(b"HTTP/1.1 101 ") {
        return Err(invalid("attach was refused"));
    }
    socket.set_read_timeout(None)?;
    socket.set_write_timeout(None)?;
    Ok(socket)
}

/// Copies the frames of the stream to `stdout` and `stderr` until it ends. The length in a header
/// never sets the size of a buffer: `io::copy` moves it in pieces. `Ok`: the stream ended between
/// two frames.
pub(super) fn pump(
    mut from: impl Read,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> io::Result<()> {
    loop {
        let mut header = [0; 8];
        let mut have = 0;
        while have < header.len() {
            match from.read(&mut header[have..]) {
                Ok(0) if have == 0 => return Ok(()),
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(read) => have += read,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                // The runtime closed with our input unread: the same as an end.
                Err(e) if e.kind() == io::ErrorKind::ConnectionReset && have == 0 => return Ok(()),
                Err(e) => return Err(e),
            }
        }
        let [kind, 0, 0, 0, a, b, c, d] = header else {
            return Err(invalid("a frame header that is not known"));
        };
        let to: &mut dyn Write = match kind {
            1 => &mut *stdout,
            2 => &mut *stderr,
            _ => return Err(invalid("a stream that is not known")),
        };
        let length = u64::from(u32::from_be_bytes([a, b, c, d]));
        if io::copy(&mut (&mut from).take(length), to)? != length {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        to.flush()?;
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::os::unix::net::UnixListener;

    use super::*;

    pub(in super::super) fn frame(kind: u8, data: &[u8]) -> Vec<u8> {
        let mut frame = vec![kind, 0, 0, 0];
        frame.extend((data.len() as u32).to_be_bytes());
        frame.extend(data);
        frame
    }

    fn pumped(input: &[u8]) -> (io::Result<()>, Vec<u8>, Vec<u8>) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let end = pump(input, &mut out, &mut err);
        (end, out, err)
    }

    /// Gives one byte at each read.
    struct Slowly<'a>(&'a [u8]);

    impl Read for Slowly<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let n = self.0.len().min(1).min(buffer.len());
            buffer[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }

    /// A connect that returned after its time sends nothing: the caller has given up by then.
    #[test]
    fn a_late_attach_writes_no_request() {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let end = upgrade(ours, "c", Instant::now()).map(drop);
        assert_eq!(end.map_err(|e| e.kind()), Err(io::ErrorKind::TimedOut));
        let mut sent = Vec::new();
        theirs.read_to_end(&mut sent).unwrap();
        assert_eq!(sent, b"");
    }

    /// Each byte of the head comes in time, the whole head does not.
    #[test]
    fn connect_request_and_head_have_one_time_limit() {
        let path = std::env::temp_dir().join(format!("wb-attach-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let (closed, sent) = mpsc::channel();
        std::thread::spawn(move || {
            for (at, stream) in listener.incoming().take(2).enumerate() {
                let mut stream = stream.unwrap();
                let mut request = [0; 1024];
                let _ = stream.read(&mut request);
                if at == 0 {
                    // How much it took until the client's side was closed.
                    let taken = (0..100).take_while(|_| {
                        std::thread::sleep(Duration::from_millis(20));
                        stream.write_all(b"x").is_ok()
                    });
                    let _ = closed.send(taken.count());
                    continue;
                }
                let _ = stream.write_all(b"HTTP/1.1 101 UPGRADED\r\n\r\n");
                // Open until the client is done: see `answered`.
                let _ = io::copy(&mut stream, &mut io::sink());
            }
        });
        let slow = attach_within(&path, "abc", Duration::from_millis(200));
        assert_eq!(slow.unwrap_err().kind(), io::ErrorKind::TimedOut);
        let taken = sent.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(taken < 100, "the connection stayed after the time limit");
        attach_within(&path, "abc", Duration::from_secs(10)).unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn frames_go_to_their_streams() {
        let big = vec![b'x'; 100_000];
        let mut input = frame(1, b"out ");
        input.extend(frame(2, b"err"));
        input.extend(frame(1, b""));
        input.extend(frame(1, &big));
        let (end, out, err) = pumped(&input);
        end.unwrap();
        assert_eq!((out.len(), err.as_slice()), (4 + big.len(), &b"err"[..]));
        let (mut out, mut err) = (Vec::new(), Vec::new());
        pump(Slowly(&input), &mut out, &mut err).unwrap();
        assert_eq!(out.len(), 4 + big.len());
    }

    #[test]
    fn a_cut_or_unknown_frame_is_an_error() {
        let whole = frame(1, b"data");
        for end in 1..whole.len() {
            assert!(pumped(&whole[..end]).0.is_err(), "cut at {end}");
        }
        // A length that nothing sends: an error at the end of the input, and no buffer of that size.
        let mut huge = vec![1, 0, 0, 0, 255, 255, 255, 255];
        huge.extend(b"abc");
        let (end, out, _) = pumped(&huge);
        assert!(end.is_err());
        assert_eq!(out, b"abc");
        for header in [
            [0, 0, 0, 0, 0, 0, 0, 0],
            [3, 0, 0, 0, 0, 0, 0, 0],
            [1, 1, 0, 0, 0, 0, 0, 0],
        ] {
            assert!(pumped(&header).0.is_err(), "{header:?}");
        }
    }

    /// The runtime of the test: reads the request and answers with `head`.
    fn answered(head: &'static str) -> (io::Result<UnixStream>, String) {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let runtime = std::thread::spawn(move || {
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") {
                theirs.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let _ = theirs.write_all(head.as_bytes());
            let _ = theirs.write_all(&frame(1, b"first"));
            // The end of its output, with the socket still open: macOS refuses to change a
            // socket whose peer is gone.
            let _ = theirs.shutdown(std::net::Shutdown::Write);
            (String::from_utf8(request).unwrap(), theirs)
        });
        let upgraded = upgrade(ours, "abc", Instant::now() + TIME_LIMIT);
        let (request, _open_until_here) = runtime.join().unwrap();
        (upgraded, request)
    }

    #[test]
    fn only_101_attaches_and_nothing_of_the_stream_is_lost() {
        let (socket, request) =
            answered("HTTP/1.1 101 UPGRADED\r\nContent-Type: application/x\r\n\r\n");
        assert!(request.starts_with(
            "POST /v1.41/containers/abc/attach?stream=1&stdin=1&stdout=1&stderr=1 HTTP/1.1\r\n"
        ));
        let (mut out, mut err) = (Vec::new(), Vec::new());
        pump(&socket.unwrap(), &mut out, &mut err).unwrap();
        assert_eq!(out, b"first");
        for head in [
            "HTTP/1.1 200 OK\r\n\r\n",
            "HTTP/1.1 404 Not Found\r\n\r\n",
            "HTTP/1.1 101",
        ] {
            assert!(answered(head).0.is_err(), "{head}");
        }
    }
}
