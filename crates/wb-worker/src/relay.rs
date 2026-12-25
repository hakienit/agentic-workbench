//! The relay from the loopback of the sandbox to the proxy of the daemon
//! (docs/specs/WB-010-tasks-c.md section 5). It passes bytes on and decides nothing: an agent that
//! talks to the socket itself meets the same rules.

use std::io;
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

/// The bound of the proxy (section 5). More connections than that are closed at once.
const MAX_CONNECTIONS: usize = 64;

/// Listens at `url`, which is `http://127.0.0.1:<port>`, and passes each connection on to `socket`
/// until the process ends.
pub fn start(url: &str, socket: PathBuf) -> io::Result<()> {
    let port = port(url).ok_or(io::ErrorKind::InvalidInput)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
    thread::Builder::new().spawn(move || serve(&listener, socket))?;
    Ok(())
}

fn port(url: &str) -> Option<u16> {
    let text = url.strip_prefix("http://127.0.0.1:")?;
    let digits = text.bytes().all(|b| b.is_ascii_digit());
    text.parse().ok().filter(|port| digits && *port != 0)
}

fn serve(listener: &TcpListener, socket: PathBuf) {
    let socket = Arc::new(socket);
    let open = Arc::new(AtomicUsize::new(0));
    for client in listener.incoming() {
        let Ok(client) = client else {
            // Out of descriptors, for one: do not spin.
            thread::sleep(Duration::from_millis(10));
            continue;
        };
        if open.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            open.fetch_sub(1, Ordering::SeqCst);
            continue;
        }
        let (socket, done) = (socket.clone(), open.clone());
        let started = thread::Builder::new().spawn(move || {
            // An error ends this connection and nothing else.
            let _ = UnixStream::connect(socket.as_path()).and_then(|proxy| pass(&client, &proxy));
            done.fetch_sub(1, Ordering::SeqCst);
        });
        if started.is_err() {
            open.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// Both directions, until each side has ended what it sends.
fn pass(client: &TcpStream, proxy: &UnixStream) -> io::Result<()> {
    let (mut from, mut to) = (client.try_clone()?, proxy.try_clone()?);
    let up = thread::Builder::new().spawn(move || {
        let _ = io::copy(&mut from, &mut to);
        let _ = to.shutdown(Shutdown::Write);
    })?;
    let (mut from, mut to) = (proxy, client);
    let _ = io::copy(&mut from, &mut to);
    let _ = client.shutdown(Shutdown::Write);
    let _ = up.join();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};
    use std::os::unix::net::UnixListener;

    #[test]
    fn only_a_port_of_the_loopback_is_taken() {
        assert_eq!(port("http://127.0.0.1:3128"), Some(3128));
        for url in [
            "",
            "http://127.0.0.1",
            "http://127.0.0.1:",
            "http://127.0.0.1:0",
            "http://127.0.0.1:+80",
            "http://127.0.0.1:65536",
            "http://127.0.0.1:80/",
            "http://0.0.0.0:80",
            "http://localhost:80",
            "https://127.0.0.1:80",
        ] {
            assert_eq!(port(url), None, "{url}");
        }
        assert!(start("http://0.0.0.0:80", PathBuf::new()).is_err());
    }

    #[test]
    fn bytes_go_both_ways_and_the_end_of_one_side_reaches_the_other() {
        // A socket path is at most about 100 bytes; the temporary folder of macOS is long.
        let path = PathBuf::from(format!("/tmp/wbr-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let proxy = UnixListener::bind(&path).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let socket = path.clone();
        thread::spawn(move || serve(&listener, socket));

        // So that an end that does not arrive fails the test and does not hang it.
        let limit = Some(Duration::from_secs(5));
        let mut client = TcpStream::connect(address).unwrap();
        client.set_read_timeout(limit).unwrap();
        client.write_all(b"ask").unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        let (mut peer, _) = proxy.accept().unwrap();
        peer.set_read_timeout(limit).unwrap();
        let mut got = Vec::new();
        peer.read_to_end(&mut got).unwrap();
        assert_eq!(got, b"ask");
        // The answer still comes back after the question has ended.
        peer.write_all(b"answer").unwrap();
        drop(peer);
        let mut back = Vec::new();
        client.read_to_end(&mut back).unwrap();
        assert_eq!(back, b"answer");
        let _ = std::fs::remove_file(&path);
    }
}
