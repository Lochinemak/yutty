//! Jump hosts, proxies and port forwarding, end to end against in-process
//! russh servers that implement direct-tcpip and tcpip-forward.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use russh::keys::{Algorithm, PrivateKey};
use russh::server::{self, Auth, Msg, Server as _, Session};
use russh::{Channel, ChannelId, MethodKind, MethodSet};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use yutty_ssh::forward::{Ended, ForwardKind, ForwardSpec};
use yutty_ssh::known_hosts::KnownHosts;
use yutty_ssh::proxy::{ProxyKind, ProxySpec};
use yutty_ssh::session::{
    AuthMethod, Chunk, ConnectSpec, Connection, Credentials, HostKeyPrompt, KiPrompt, Prompter,
    SecretKind, ShellSpec, SshError, Stage, connect_route,
};
use zeroize::Zeroizing;

// ---------------------------------------------------------------- server

#[derive(Clone)]
struct Gate {
    name: &'static str,
    password: &'static str,
    /// Live client connections, to check that hops are closed.
    live: Arc<AtomicUsize>,
}

struct GateConn {
    gate: Gate,
}

impl Drop for GateConn {
    fn drop(&mut self) {
        self.gate.live.fetch_sub(1, Ordering::SeqCst);
    }
}

impl server::Server for Gate {
    type Handler = GateConn;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> GateConn {
        self.live.fetch_add(1, Ordering::SeqCst);
        GateConn { gate: self.clone() }
    }
}

impl server::Handler for GateConn {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if user == "alice" && password == self.gate.password { Auth::Accept } else { Auth::reject() })
    }

    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn shell_request(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        session.data(channel, format!("hello from {}\r\n", self.gate.name).into_bytes())?;
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _oa: &str,
        _op: u32,
        reply: server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        let target = (host.to_string(), port as u16);
        tokio::spawn(async move {
            match TcpStream::connect(target).await {
                Ok(mut sock) => {
                    reply.accept().await;
                    let mut s = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut sock, &mut s).await;
                }
                Err(_) => reply.reject(russh::ChannelOpenFailure::ConnectFailed).await,
            }
        });
        Ok(())
    }

    async fn tcpip_forward(&mut self, address: &str, port: &mut u32, session: &mut Session) -> Result<bool, Self::Error> {
        let Ok(listener) = TcpListener::bind((address, *port as u16)).await else { return Ok(false) };
        *port = listener.local_addr().unwrap().port() as u32;
        let (addr, bound) = (address.to_string(), *port);
        let handle = session.handle();
        tokio::spawn(async move {
            while let Ok((mut sock, peer)) = listener.accept().await {
                let handle = handle.clone();
                let addr = addr.clone();
                tokio::spawn(async move {
                    let Ok(ch) = handle
                        .channel_open_forwarded_tcpip(addr, bound, peer.ip().to_string(), peer.port() as u32)
                        .await
                    else {
                        return;
                    };
                    let mut s = ch.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut sock, &mut s).await;
                });
            }
        });
        Ok(true)
    }
}

async fn start(name: &'static str, password: &'static str) -> (u16, Arc<AtomicUsize>) {
    let config = Arc::new(server::Config {
        keys: vec![PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()],
        auth_rejection_time: Duration::from_millis(1),
        auth_rejection_time_initial: Some(Duration::ZERO),
        methods: MethodSet::from(&[MethodKind::Password][..]),
        ..Default::default()
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let live = Arc::new(AtomicUsize::new(0));
    let mut gate = Gate { name, password, live: live.clone() };
    tokio::spawn(async move {
        let _ = gate.run_on_socket(config, &listener).await;
    });
    (port, live)
}

/// Echoes every line back with a prefix: a "service" behind the servers.
async fn echo_service(tag: &'static str) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                while let Ok(n) = sock.read(&mut buf).await {
                    if n == 0 {
                        return;
                    }
                    let mut out = tag.as_bytes().to_vec();
                    out.extend_from_slice(&buf[..n]);
                    if sock.write_all(&out).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    port
}

// ----------------------------------------------------------------- proxies

/// A SOCKS5 or HTTP CONNECT proxy that records the targets it was asked
/// for and requires `user:secret`.
async fn proxy_server(kind: ProxyKind) -> (u16, Arc<StdMutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(StdMutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let log = log.clone();
            tokio::spawn(async move {
                let target = match kind {
                    ProxyKind::Socks5 => socks5_accept(&mut sock).await,
                    ProxyKind::Http => http_accept(&mut sock).await,
                };
                let Some(target) = target else { return };
                log.lock().unwrap().push(target.clone());
                let Ok(mut up) = TcpStream::connect(target).await else { return };
                let _ = tokio::io::copy_bidirectional(&mut sock, &mut up).await;
            });
        }
    });
    (port, seen)
}

async fn socks5_accept(s: &mut TcpStream) -> Option<String> {
    let mut h = [0u8; 2];
    s.read_exact(&mut h).await.ok()?;
    let mut m = vec![0u8; h[1] as usize];
    s.read_exact(&mut m).await.ok()?;
    if !m.contains(&2) {
        s.write_all(&[5, 0xff]).await.ok()?;
        return None;
    }
    s.write_all(&[5, 2]).await.ok()?;
    let mut v = [0u8; 2];
    s.read_exact(&mut v).await.ok()?;
    let mut user = vec![0u8; v[1] as usize];
    s.read_exact(&mut user).await.ok()?;
    let mut l = [0u8; 1];
    s.read_exact(&mut l).await.ok()?;
    let mut pw = vec![0u8; l[0] as usize];
    s.read_exact(&mut pw).await.ok()?;
    let ok = user == b"user" && pw == b"secret";
    s.write_all(&[1, if ok { 0 } else { 1 }]).await.ok()?;
    if !ok {
        return None;
    }
    let mut r = [0u8; 4];
    s.read_exact(&mut r).await.ok()?;
    let host = match r[3] {
        1 => {
            let mut a = [0u8; 4];
            s.read_exact(&mut a).await.ok()?;
            std::net::Ipv4Addr::from(a).to_string()
        }
        3 => {
            s.read_exact(&mut l).await.ok()?;
            let mut n = vec![0u8; l[0] as usize];
            s.read_exact(&mut n).await.ok()?;
            String::from_utf8(n).ok()?
        }
        _ => return None,
    };
    let mut p = [0u8; 2];
    s.read_exact(&mut p).await.ok()?;
    s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.ok()?;
    Some(format!("{host}:{}", u16::from_be_bytes(p)))
}

async fn http_accept(s: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        s.read_exact(&mut b).await.ok()?;
        head.push(b[0]);
    }
    let head = String::from_utf8(head).ok()?;
    let target = head.strip_prefix("CONNECT ")?.split(' ').next()?.to_string();
    // "user:secret"
    if !head.contains("Proxy-Authorization: Basic dXNlcjpzZWNyZXQ=\r\n") {
        s.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n").await.ok()?;
        return None;
    }
    s.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await.ok()?;
    Some(target)
}

// ----------------------------------------------------------------- client

#[derive(Default)]
struct Script {
    host_prompts: StdMutex<Vec<u16>>,
    hops: StdMutex<Vec<(usize, usize)>>,
}

#[async_trait]
impl Prompter for Script {
    async fn confirm_host_key(&self, prompt: HostKeyPrompt) -> bool {
        self.host_prompts.lock().unwrap().push(prompt.port);
        true
    }
    async fn secret(&self, _: SecretKind, _: String) -> Option<Zeroizing<String>> {
        None
    }
    async fn keyboard_interactive(&self, _: String, _: String, _: Vec<KiPrompt>) -> Option<Vec<String>> {
        None
    }
    fn stage(&self, _: Stage) {}
    fn hop(&self, index: usize, total: usize, _host: &str) {
        self.hops.lock().unwrap().push((index, total));
    }
}

fn hop(port: u16, password: &str) -> ConnectSpec {
    ConnectSpec {
        host: "127.0.0.1".into(),
        port,
        username: "alice".into(),
        method: AuthMethod::Password,
        credentials: Credentials { password: Some(Zeroizing::new(password.into())), ..Default::default() },
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 10,
    }
}

fn kh() -> Arc<StdMutex<KnownHosts>> {
    Arc::new(StdMutex::new(KnownHosts::default()))
}

async fn greeting(conn: &Connection) -> String {
    let shell = conn
        .open_shell(&ShellSpec { term: "xterm".into(), cols: 80, rows: 24, env: vec![] })
        .await
        .unwrap();
    let mut seen = String::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !seen.contains("\r\n") {
            match shell.read().await {
                Chunk::Data(d) => seen.push_str(&String::from_utf8_lossy(&d)),
                _ => break,
            }
        }
    })
    .await
    .expect("no greeting");
    shell.close().await;
    seen.trim().to_string()
}

async fn wait_for(mut f: impl FnMut() -> bool) {
    for _ in 0..200 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("condition never held");
}

async fn round_trip(port: u16, msg: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(msg.as_bytes()).await.unwrap();
    let mut buf = vec![0u8; 256];
    let n = tokio::time::timeout(Duration::from_secs(10), s.read(&mut buf)).await.unwrap().unwrap();
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

// ------------------------------------------------------------------ tests

#[tokio::test(flavor = "multi_thread")]
async fn two_jump_hosts_reach_the_target_and_close_with_it() {
    let (a, live_a) = start("A", "pa").await;
    let (b, live_b) = start("B", "pb").await;
    let (c, live_c) = start("C", "pc").await;
    let p = Arc::new(Script::default());
    let conn = connect_route(vec![hop(a, "pa"), hop(b, "pb"), hop(c, "pc")], None, kh(), p.clone(), 0)
        .await
        .unwrap();

    assert_eq!(greeting(&conn).await, "hello from C");
    // Every hop checked its own host key, in order, and was announced.
    assert_eq!(*p.host_prompts.lock().unwrap(), vec![a, b, c]);
    assert_eq!(*p.hops.lock().unwrap(), vec![(0, 3), (1, 3), (2, 3)]);
    assert_eq!(
        (live_a.load(Ordering::SeqCst), live_b.load(Ordering::SeqCst), live_c.load(Ordering::SeqCst)),
        (1, 1, 1)
    );

    // `greeting` closed the only shell, which released the last lease.
    wait_for(|| live_a.load(Ordering::SeqCst) + live_b.load(Ordering::SeqCst) + live_c.load(Ordering::SeqCst) == 0).await;
    assert!(conn.is_closed());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_hop_is_named_and_earlier_hops_are_closed() {
    let (a, live_a) = start("A", "pa").await;
    let (b, _) = start("B", "pb").await;
    let (c, _) = start("C", "pc").await;
    let err = connect_route(
        vec![hop(a, "pa"), hop(b, "wrong"), hop(c, "pc")],
        None,
        kh(),
        Arc::new(Script::default()),
        0,
    )
    .await
    .err()
    .unwrap();
    match err {
        // The saved password failed, so the user was asked; the script
        // declines.
        SshError::Hop { hop: 1, source, .. } => assert!(matches!(*source, SshError::Cancelled), "{source}"),
        e => panic!("unexpected {e}"),
    }
    wait_for(|| live_a.load(Ordering::SeqCst) == 0).await;

    // A target that cannot be reached is the target's error, not a hop's.
    let err = connect_route(vec![hop(a, "pa"), hop(1, "x")], None, kh(), Arc::new(Script::default()), 0)
        .await
        .err()
        .unwrap();
    assert!(matches!(err, SshError::Connect(_)), "{err}");
}

#[tokio::test(flavor = "multi_thread")]
async fn first_hop_through_socks5_and_http_proxies() {
    let (a, _) = start("A", "pa").await;
    let (b, _) = start("B", "pb").await;
    for kind in [ProxyKind::Socks5, ProxyKind::Http] {
        let (pp, seen) = proxy_server(kind).await;
        let proxy = ProxySpec {
            kind,
            host: "127.0.0.1".into(),
            port: pp,
            username: Some("user".into()),
            password: Some(Zeroizing::new("secret".into())),
        };
        let conn = connect_route(vec![hop(a, "pa"), hop(b, "pb")], Some(proxy.clone()), kh(), Arc::new(Script::default()), 0)
            .await
            .unwrap();
        assert_eq!(greeting(&conn).await, "hello from B");
        // Only the first hop went through the proxy.
        assert_eq!(*seen.lock().unwrap(), vec![format!("127.0.0.1:{a}")], "{kind:?}");

        let bad = ProxySpec { password: Some(Zeroizing::new("nope".into())), ..proxy };
        let err = connect_route(vec![hop(a, "pa")], Some(bad), kh(), Arc::new(Script::default()), 0)
            .await
            .err()
            .unwrap();
        assert!(matches!(err, SshError::Proxy(_)), "{kind:?}: {err}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn local_dynamic_and_remote_forwards() {
    let (a, _) = start("A", "pa").await;
    let (b, live_b) = start("B", "pb").await;
    let behind = echo_service("svc:").await;
    let conn = connect_route(vec![hop(a, "pa"), hop(b, "pb")], None, kh(), Arc::new(Script::default()), 0)
        .await
        .unwrap();

    // Local: a port here reaches the service from the target.
    let local = conn
        .start_forward(&ForwardSpec {
            kind: ForwardKind::Local { host: "127.0.0.1".into(), port: behind },
            bind_address: "127.0.0.1".into(),
            port: 0,
        })
        .await
        .unwrap();
    assert_eq!(round_trip(local.port(), "hi").await, "svc:hi");
    assert_eq!(local.stats().total.load(Ordering::Relaxed), 1);

    // Dynamic: a SOCKS5 server here, CONNECT by name.
    let dynamic = conn
        .start_forward(&ForwardSpec { kind: ForwardKind::Dynamic, bind_address: "".into(), port: 0 })
        .await
        .unwrap();
    let mut s = TcpStream::connect(("127.0.0.1", dynamic.port())).await.unwrap();
    s.write_all(&[5, 1, 0]).await.unwrap();
    let mut r = [0u8; 2];
    s.read_exact(&mut r).await.unwrap();
    assert_eq!(r, [5, 0]);
    let mut req = vec![5, 1, 0, 3, 9];
    req.extend_from_slice(b"localhost");
    req.extend_from_slice(&behind.to_be_bytes());
    s.write_all(&req).await.unwrap();
    let mut rep = [0u8; 10];
    s.read_exact(&mut rep).await.unwrap();
    assert_eq!(rep[1], 0, "SOCKS reply {rep:?}");
    s.write_all(b"via socks").await.unwrap();
    let mut buf = [0u8; 64];
    let n = s.read(&mut buf).await.unwrap();
    assert_eq!(&buf[..n], b"svc:via socks");
    drop(s);

    // A refused SOCKS target gets "connection refused", not a hang.
    let mut s = TcpStream::connect(("127.0.0.1", dynamic.port())).await.unwrap();
    s.write_all(&[5, 1, 0, 5, 1, 0, 1, 127, 0, 0, 1, 0, 1]).await.unwrap();
    let mut rep = [0u8; 12];
    s.read_exact(&mut rep).await.unwrap();
    assert_eq!(rep[3], 5, "{rep:?}");

    // Remote: the target listens, connections come back to a service here.
    let here = echo_service("here:").await;
    let remote = conn
        .start_forward(&ForwardSpec {
            kind: ForwardKind::Remote { host: "127.0.0.1".into(), port: here },
            bind_address: "127.0.0.1".into(),
            port: 0,
        })
        .await
        .unwrap();
    assert_ne!(remote.port(), 0);
    assert_eq!(round_trip(remote.port(), "back").await, "here:back");

    // Forwards keep the connection up after the last shell closes...
    assert_eq!(greeting(&conn).await, "hello from B");
    assert!(!conn.is_closed());
    assert_eq!(live_b.load(Ordering::SeqCst), 1);

    // ...and stopping them all closes it.
    remote.stop().await;
    assert_eq!(remote.ended().await, Ended::Stopped);
    assert!(TcpStream::connect(("127.0.0.1", remote.port())).await.is_err() || round_trip_fails(remote.port()).await);
    dynamic.stop().await;
    local.stop().await;
    assert!(TcpStream::connect(("127.0.0.1", local.port())).await.is_err());
    wait_for(|| live_b.load(Ordering::SeqCst) == 0).await;
}

/// After a remote forward is cancelled, a connection may still be accepted
/// by a server that keeps its listener, but nothing comes back.
async fn round_trip_fails(port: u16) -> bool {
    let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)).await else { return true };
    let _ = s.write_all(b"x").await;
    let mut buf = [0u8; 8];
    !matches!(tokio::time::timeout(Duration::from_secs(2), s.read(&mut buf)).await, Ok(Ok(n)) if n > 0)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forward_reports_a_lost_connection() {
    let (a, _) = start("A", "pa").await;
    let conn = connect_route(vec![hop(a, "pa")], None, kh(), Arc::new(Script::default()), 0)
        .await
        .unwrap();
    let fwd = conn
        .start_forward(&ForwardSpec { kind: ForwardKind::Dynamic, bind_address: "127.0.0.1".into(), port: 0 })
        .await
        .unwrap();
    // Taking the bound port fails cleanly.
    let err = conn
        .start_forward(&ForwardSpec { kind: ForwardKind::Dynamic, bind_address: "127.0.0.1".into(), port: fwd.port() })
        .await
        .err()
        .unwrap();
    assert!(err.to_string().contains("could not listen"), "{err}");

    conn.disconnect().await;
    let ended = tokio::time::timeout(Duration::from_secs(5), fwd.ended()).await.unwrap();
    assert_eq!(ended, Ended::ConnectionLost);
}
