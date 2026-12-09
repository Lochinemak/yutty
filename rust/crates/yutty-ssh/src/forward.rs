//! Port forwarding over an SSH connection (docs/protocol/forwarding.md §3):
//! local (`-L`), remote (`-R`) and dynamic SOCKS5 (`-D`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use russh::ChannelOpenFailure;
use russh::client::{Msg, Session};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

use crate::session::{Connection, Lease};

/// How long a SOCKS client has to finish its request.
const SOCKS_HANDSHAKE: Duration = Duration::from_secs(15);
/// How long to wait for the target of a remote forward to accept.
const LOCAL_CONNECT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForwardKind {
    /// Listen here, connect to `host:port` from the server.
    Local { host: String, port: u16 },
    /// The server listens, connections reach `host:port` from here.
    Remote { host: String, port: u16 },
    /// A SOCKS5 server here; each request is connected from the server.
    Dynamic,
}

#[derive(Debug, Clone)]
pub struct ForwardSpec {
    pub kind: ForwardKind,
    /// Where the listener binds: on this device for local and dynamic, on
    /// the server for remote.
    pub bind_address: String,
    /// 0 lets the listener pick.
    pub port: u16,
}

#[derive(Debug, thiserror::Error)]
pub enum ForwardError {
    #[error("could not listen on {0}: {1}")]
    Bind(String, std::io::Error),
    #[error("the server refused to listen on {0}")]
    RemoteRefused(String),
    #[error("{0}")]
    Ssh(#[from] russh::Error),
}

/// Why a forward stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    Stopped,
    /// The SSH connection went away under it.
    ConnectionLost,
    Failed(String),
}

#[derive(Default)]
pub struct Stats {
    /// Open connections through the forward right now.
    pub active: AtomicUsize,
    /// Connections handled since it started.
    pub total: AtomicU64,
}

/// A running forward. It holds a lease, so its connection stays up until
/// [`Forward::stop`] even when every shell on it has closed.
pub struct Forward {
    port: u16,
    stats: Arc<Stats>,
    stop: Arc<watch::Sender<bool>>,
    ended: watch::Receiver<Option<Ended>>,
    lease: Lease,
    remote: Option<(String, u32)>,
    /// The accept loop of a local or dynamic forward.
    listener: StdMutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Forward {
    /// The port actually listened on (the assigned one when asked for 0).
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn stats(&self) -> &Stats {
        &self.stats
    }

    /// Waits until the forward stops, and says why.
    pub async fn ended(&self) -> Ended {
        let mut rx = self.ended.clone();
        loop {
            if let Some(e) = rx.borrow_and_update().clone() {
                return e;
            }
            if rx.changed().await.is_err() {
                return Ended::Stopped;
            }
        }
    }

    pub fn connection(&self) -> &Connection {
        self.lease.connection()
    }

    /// Closes the listener and every connection through it, then gives the
    /// connection lease back.
    pub async fn stop(&self) {
        let _ = self.stop.send(true);
        // Once this returns the port is free again.
        let listener = self.listener.lock().unwrap().take();
        if let Some(task) = listener {
            let _ = task.await;
        }
        if let Some((addr, port)) = &self.remote {
            let conn = self.lease.connection();
            conn.remote_forwards().remove(*port);
            let _ = conn.handle().cancel_tcpip_forward(addr.clone(), *port).await;
        }
        self.lease.release().await;
    }
}

/// Remote forwards registered on one connection, by the port the server
/// listens on. The connection's handler routes `forwarded-tcpip` opens here.
#[derive(Default)]
pub(crate) struct RemoteForwards {
    by_port: StdMutex<HashMap<u32, RemoteTarget>>,
}

#[derive(Clone)]
struct RemoteTarget {
    host: String,
    port: u16,
    stats: Arc<Stats>,
    stop: watch::Receiver<bool>,
}

impl RemoteForwards {
    fn insert(&self, port: u32, t: RemoteTarget) {
        self.by_port.lock().unwrap().insert(port, t);
    }

    fn remove(&self, port: u32) {
        self.by_port.lock().unwrap().remove(&port);
    }

    /// The server opened a channel for a connection to one of our remote
    /// listeners: connect to its target here, off the session loop.
    pub(crate) fn open(
        &self,
        channel: russh::Channel<Msg>,
        connected_port: u32,
        reply: russh::client::ChannelOpenHandle,
        _session: &mut Session,
    ) {
        let target = self.by_port.lock().unwrap().get(&connected_port).cloned();
        tokio::spawn(async move {
            let Some(t) = target.filter(|t| !*t.stop.borrow()) else {
                reply.reject(ChannelOpenFailure::AdministrativelyProhibited).await;
                return;
            };
            let sock = tokio::time::timeout(LOCAL_CONNECT, TcpStream::connect((t.host.as_str(), t.port))).await;
            let Ok(Ok(sock)) = sock else {
                reply.reject(ChannelOpenFailure::ConnectFailed).await;
                return;
            };
            let _ = sock.set_nodelay(true);
            reply.accept().await;
            pipe(sock, channel.into_stream(), t.stats, t.stop).await;
        });
    }
}

impl Connection {
    /// Starts a forward on this connection.
    pub async fn start_forward(&self, spec: &ForwardSpec) -> Result<Forward, ForwardError> {
        let bind = if spec.bind_address.trim().is_empty() { "127.0.0.1" } else { spec.bind_address.trim() };
        let stats = Arc::new(Stats::default());
        let (stop_tx, stop_rx) = watch::channel(false);
        let (ended_tx, ended_rx) = watch::channel(None);
        let lease = self.lease();

        let mut task = None;
        let (port, remote) = match &spec.kind {
            ForwardKind::Remote { host, port } => {
                let asked = spec.port as u32;
                let bound = self
                    .handle()
                    .tcpip_forward(bind, asked)
                    .await
                    .map_err(|_| ForwardError::RemoteRefused(format!("{bind}:{}", spec.port)))?;
                // The server reports the port only when it chose one.
                let bound = if asked == 0 { bound } else { asked };
                self.remote_forwards().insert(
                    bound,
                    RemoteTarget {
                        host: if host.trim().is_empty() { "127.0.0.1".into() } else { host.trim().into() },
                        port: *port,
                        stats: stats.clone(),
                        stop: stop_rx.clone(),
                    },
                );
                (bound as u16, Some((bind.to_string(), bound)))
            }
            kind => {
                let listener = TcpListener::bind((bind, spec.port))
                    .await
                    .map_err(|e| ForwardError::Bind(format!("{bind}:{}", spec.port), e))?;
                let port = listener.local_addr().map(|a| a.port()).unwrap_or(spec.port);
                task = Some(tokio::spawn(serve(listener, kind.clone(), self.clone(), stats.clone(), stop_rx.clone(), ended_tx.clone())));
                (port, None)
            }
        };

        // When the connection dies under the forward, say so and close the
        // listener: nothing through it can work any more.
        let stop_tx = Arc::new(stop_tx);
        let conn = self.clone();
        let mut stop = stop_rx;
        let stopper = stop_tx.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop.changed() => {
                        end(&ended_tx, Ended::Stopped);
                        return;
                    }
                    _ = tokio::time::sleep(Duration::from_millis(500)) => {
                        if conn.is_closed() {
                            end(&ended_tx, Ended::ConnectionLost);
                            let _ = stopper.send(true);
                            return;
                        }
                    }
                }
            }
        });

        Ok(Forward { port, stats, stop: stop_tx, ended: ended_rx, lease, remote, listener: StdMutex::new(task) })
    }
}

async fn serve(
    listener: TcpListener,
    kind: ForwardKind,
    conn: Connection,
    stats: Arc<Stats>,
    mut stop: watch::Receiver<bool>,
    ended: watch::Sender<Option<Ended>>,
) {
    loop {
        let accepted = tokio::select! {
            _ = stop.changed() => return,
            a = listener.accept() => a,
        };
        let (sock, peer) = match accepted {
            Ok(a) => a,
            Err(e) => {
                // Out of descriptors and the like: report and give up.
                end(&ended, Ended::Failed(e.to_string()));
                return;
            }
        };
        let _ = sock.set_nodelay(true);
        let conn = conn.clone();
        let stats = stats.clone();
        let stop = stop.clone();
        let kind = kind.clone();
        tokio::spawn(async move {
            let origin = (peer.ip().to_string(), peer.port() as u32);
            match kind {
                ForwardKind::Local { host, port } => {
                    if let Ok(ch) = conn.handle().channel_open_direct_tcpip(host, port as u32, origin.0, origin.1).await {
                        pipe(sock, ch.into_stream(), stats, stop).await;
                    }
                }
                ForwardKind::Dynamic => {
                    let mut sock = sock;
                    let req = tokio::time::timeout(SOCKS_HANDSHAKE, socks5_request(&mut sock)).await;
                    let Ok(Ok((host, port))) = req else { return };
                    match conn.handle().channel_open_direct_tcpip(host, port as u32, origin.0, origin.1).await {
                        Ok(ch) => {
                            if sock.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.is_ok() {
                                pipe(sock, ch.into_stream(), stats, stop).await;
                            }
                        }
                        Err(_) => {
                            let _ = sock.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                        }
                    }
                }
                ForwardKind::Remote { .. } => unreachable!("remote forwards have no local listener"),
            }
        });
    }
}

/// Records the first reason only.
fn end(tx: &watch::Sender<Option<Ended>>, why: Ended) {
    tx.send_if_modified(|e| {
        if e.is_none() {
            *e = Some(why);
            true
        } else {
            false
        }
    });
}

/// Copies both ways until either side closes or the forward stops.
async fn pipe<A, B>(mut a: A, mut b: B, stats: Arc<Stats>, mut stop: watch::Receiver<bool>)
where
    A: AsyncRead + AsyncWrite + Unpin,
    B: AsyncRead + AsyncWrite + Unpin,
{
    stats.active.fetch_add(1, Ordering::Relaxed);
    stats.total.fetch_add(1, Ordering::Relaxed);
    if !*stop.borrow() {
        tokio::select! {
            _ = tokio::io::copy_bidirectional(&mut a, &mut b) => {}
            _ = stop.changed() => {}
        }
    }
    let _ = a.shutdown().await;
    let _ = b.shutdown().await;
    stats.active.fetch_sub(1, Ordering::Relaxed);
}

/// Reads a SOCKS5 greeting and CONNECT request (no authentication), and
/// answers the greeting. Anything else gets the matching error reply.
pub(crate) async fn socks5_request<S: AsyncRead + AsyncWrite + Unpin>(s: &mut S) -> std::io::Result<(String, u16)> {
    let bad = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, m.to_string());
    let mut head = [0u8; 2];
    s.read_exact(&mut head).await?;
    if head[0] != 5 {
        return Err(bad("not SOCKS5"));
    }
    let mut methods = vec![0u8; head[1] as usize];
    s.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        s.write_all(&[5, 0xff]).await?;
        return Err(bad("no acceptable method"));
    }
    s.write_all(&[5, 0]).await?;

    let mut req = [0u8; 4];
    s.read_exact(&mut req).await?;
    let fail = |code: u8| [5, code, 0, 1, 0, 0, 0, 0, 0, 0];
    if req[0] != 5 {
        return Err(bad("not SOCKS5"));
    }
    let host = match req[3] {
        1 => {
            let mut a = [0u8; 4];
            s.read_exact(&mut a).await?;
            std::net::Ipv4Addr::from(a).to_string()
        }
        4 => {
            let mut a = [0u8; 16];
            s.read_exact(&mut a).await?;
            std::net::Ipv6Addr::from(a).to_string()
        }
        3 => {
            let mut l = [0u8; 1];
            s.read_exact(&mut l).await?;
            let mut n = vec![0u8; l[0] as usize];
            s.read_exact(&mut n).await?;
            String::from_utf8(n).map_err(|_| bad("bad host name"))?
        }
        _ => {
            s.write_all(&fail(8)).await?;
            return Err(bad("address type not supported"));
        }
    };
    let mut p = [0u8; 2];
    s.read_exact(&mut p).await?;
    if req[1] != 1 {
        s.write_all(&fail(7)).await?;
        return Err(bad("command not supported"));
    }
    Ok((host, u16::from_be_bytes(p)))
}
