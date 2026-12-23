//! A TCP relay between a daemon and the node listener (WB-008 contract 2.15), to lose, stall or
//! half close the connections between them. It listens on `127.0.0.1`; a test puts that port in
//! `WB_NODE_GATEWAY_URL`, so the token names it. It copies bytes and never reads them: TLS runs
//! from end to end.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinHandle;

#[derive(Clone, Copy, PartialEq)]
pub enum Direction {
    ToServer,
    ToClient,
}

#[derive(Clone, Copy, Default)]
struct State {
    /// Every open connection is closed, and a new one at once.
    cut: bool,
    /// Connections stay open and nothing goes through.
    silent: bool,
    /// The half closed directions, by `Direction`.
    closed: [bool; 2],
}

pub struct Relay {
    port: u16,
    state: Arc<watch::Sender<State>>,
    accepted: Arc<Mutex<Vec<Instant>>>,
    listener: JoinHandle<()>,
}

impl Relay {
    /// A relay to `127.0.0.1:<upstream>`.
    pub async fn start(upstream: u16) -> Relay {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("a relay port");
        let port = listener.local_addr().expect("an address").port();
        let state = Arc::new(watch::Sender::new(State::default()));
        let accepted: Arc<Mutex<Vec<Instant>>> = Arc::default();
        let (states, seen) = (state.clone(), accepted.clone());
        let listener = tokio::spawn(async move {
            loop {
                let Ok((client, _)) = listener.accept().await else {
                    return;
                };
                seen.lock().unwrap().push(Instant::now());
                let states = states.subscribe();
                if !states.borrow().cut {
                    tokio::spawn(serve(client, upstream, states));
                }
            }
        });
        Relay {
            port,
            state,
            accepted,
            listener,
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The time of every connection made to the relay, those during a `cut` included.
    pub fn connections(&self) -> Vec<Instant> {
        self.accepted.lock().unwrap().clone()
    }

    pub fn cut(&self) {
        self.state.send_modify(|s| s.cut = true);
    }

    pub fn silence(&self) {
        self.state.send_modify(|s| s.silent = true);
    }

    /// The receiver of `direction` sees the end of its stream, on every connection open now or made
    /// before `restore`. A half closed connection stays so.
    pub fn half_close(&self, direction: Direction) {
        self.state
            .send_modify(|s| s.closed[direction as usize] = true);
    }

    /// New connections go through again, and a silent one delivers what it holds. A connection that
    /// was cut or half closed stays as it is.
    pub fn restore(&self) {
        self.state.send_replace(State::default());
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.listener.abort();
        self.state.send_modify(|s| s.cut = true);
    }
}

async fn serve(client: TcpStream, upstream: u16, state: watch::Receiver<State>) {
    let Ok(server) = TcpStream::connect(SocketAddr::from((Ipv4Addr::LOCALHOST, upstream))).await
    else {
        return;
    };
    let (client_read, client_write) = client.into_split();
    let (server_read, server_write) = server.into_split();
    let mut cut = state.clone();
    // `cut` drops all four halves, which closes both sockets.
    tokio::select! {
        _ = cut.wait_for(|s| s.cut) => {}
        _ = async {
            tokio::join!(
                copy(client_read, server_write, Direction::ToServer, state.clone()),
                copy(server_read, client_write, Direction::ToClient, state.clone()),
            )
        } => {}
    }
}

async fn copy(
    mut from: OwnedReadHalf,
    mut to: OwnedWriteHalf,
    direction: Direction,
    mut state: watch::Receiver<State>,
) {
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let read = tokio::select! {
            read = from.read(&mut buf) => read,
            _ = state.wait_for(|s| s.closed[direction as usize]) => break,
        };
        let Ok(n @ 1..) = read else {
            break;
        };
        let now = match state
            .wait_for(|s| !s.silent || s.closed[direction as usize])
            .await
        {
            Ok(s) => *s,
            Err(_) => break,
        };
        if now.closed[direction as usize] || to.write_all(&buf[..n]).await.is_err() {
            break;
        }
    }
    // The end of this direction only: each socket closes when both directions have let it go.
    let _ = to.shutdown().await;
}
