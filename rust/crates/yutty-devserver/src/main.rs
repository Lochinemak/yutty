//! Dev-only SSH server for exercising Yutty on an emulator.
//!
//! Listens on 127.0.0.1 only (the Android emulator reaches it as
//! 10.0.2.2). Test account: user `demo`, password `yutty-demo`, or any
//! key listed in the optional authorized-keys file.
//! The "shell" is scripted; nothing runs on the host.
//!
//!   cargo run -p yutty-devserver -- [port] [authorized_keys]   (default 2222)
//!
//! Commands: `help`, `colors`, `flood`, `keys` (alternate screen showing the
//! escape sequences of keys pressed; `q` to leave), `exit`.
//!
//! Port forwarding is allowed to and from loopback only: `direct-tcpip`
//! connects to 127.0.0.1 / ::1 / localhost, and `tcpip-forward` always
//! listens on 127.0.0.1, whatever address the client asked for.
//!
//! SFTP is off unless `YUTTY_SFTP_ROOT` names a directory. Then the `sftp`
//! subsystem runs OpenSSH's `sftp-server` starting in that directory. It is
//! NOT a chroot: the client can reach anything your user can, so only point
//! it at a scratch directory and keep the server on localhost.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;

use russh::keys::{Algorithm, PrivateKey, PublicKey};
use russh::server::{self, Auth, Msg, Server as _, Session};
use russh::{Channel, ChannelId, MethodKind, MethodSet};
use tokio::net::TcpListener;

const USER: &str = "demo";
const PASSWORD: &str = "yutty-demo";

#[tokio::main]
async fn main() {
    let port: u16 = std::env::args().nth(1).and_then(|p| p.parse().ok()).unwrap_or(2222);
    let authorized: Vec<PublicKey> = std::env::args()
        .nth(2)
        .map(|path| std::fs::read_to_string(path).expect("read authorized keys"))
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| PublicKey::from_openssh(l.trim()).expect("authorized key"))
        .collect();
    let config = Arc::new(server::Config {
        keys: vec![PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()],
        methods: MethodSet::from(&[MethodKind::PublicKey, MethodKind::Password, MethodKind::KeyboardInteractive][..]),
        auth_rejection_time: std::time::Duration::from_millis(300),
        ..Default::default()
    });
    let listener = TcpListener::bind(("127.0.0.1", port)).await.expect("bind");
    eprintln!("yutty-devserver on 127.0.0.1:{port} (emulator: 10.0.2.2:{port}), user {USER} / {PASSWORD}, {} authorized keys", authorized.len());
    let sftp_root = std::env::var_os("YUTTY_SFTP_ROOT").map(PathBuf::from);
    match &sftp_root {
        Some(root) => eprintln!("sftp: {} via {}", root.display(), sftp_server().unwrap_or("(no sftp-server found)")),
        None => eprintln!("sftp: off (set YUTTY_SFTP_ROOT to a scratch directory)"),
    }
    Dev { authorized: Arc::new(authorized), sftp_root: sftp_root.map(Arc::new) }.run_on_socket(config, &listener).await.unwrap();
}

fn sftp_server() -> Option<&'static str> {
    ["/usr/libexec/sftp-server", "/usr/lib/openssh/sftp-server", "/usr/lib/ssh/sftp-server"]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
}

#[derive(Clone)]
struct Dev {
    authorized: Arc<Vec<PublicKey>>,
    sftp_root: Option<Arc<PathBuf>>,
}

impl server::Server for Dev {
    type Handler = Conn;
    fn new_client(&mut self, peer: Option<std::net::SocketAddr>) -> Conn {
        eprintln!("connection from {peer:?}");
        let mut c = Conn::default();
        c.authorized = self.authorized.clone();
        c.sftp_root = self.sftp_root.clone();
        c
    }
}

#[derive(Default)]
struct Conn {
    line: HashMap<ChannelId, Vec<u8>>,
    size: (u32, u32),
    keys_mode: bool,
    authorized: Arc<Vec<PublicKey>>,
    sftp_root: Option<Arc<PathBuf>>,
    /// Session channels not yet claimed by a shell or the SFTP subsystem.
    channels: HashMap<ChannelId, Channel<Msg>>,
    /// Channels piped to sftp-server. russh also hands their bytes to
    /// `data()`, which must not treat them as shell input.
    sftp: HashSet<ChannelId>,
    /// Forwarding channels: bytes on them are not shell input either.
    tunnels: Arc<std::sync::Mutex<HashSet<ChannelId>>>,
    /// Remote-forward listeners by port; closed on cancel or disconnect.
    listeners: HashMap<u32, tokio::task::JoinHandle<()>>,
}

impl Drop for Conn {
    fn drop(&mut self) {
        for (_, l) in self.listeners.drain() {
            l.abort();
        }
    }
}

const PROMPT: &str = "\x1b[1;32mdemo@yutty-dev\x1b[0m:\x1b[1;34m~\x1b[0m$ ";

impl server::Handler for Conn {
    type Error = russh::Error;

    async fn auth_publickey(&mut self, user: &str, key: server::VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
        let ok = user == USER && self.authorized.iter().any(|k| k.key_data() == key.public_key.key_data());
        eprintln!("publickey for {user}: {}", if ok { "accepted" } else { "rejected" });
        Ok(if ok { Auth::Accept } else { Auth::reject() })
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if user == USER && password == PASSWORD { Auth::Accept } else { Auth::reject() })
    }

    async fn channel_open_session(
        &mut self,
        c: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _s: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.insert(c.id(), c);
        reply.accept().await;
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
        _s: &mut Session,
    ) -> Result<(), Self::Error> {
        let loopback = matches!(host, "127.0.0.1" | "::1" | "localhost");
        eprintln!("direct-tcpip to {host}:{port}{}", if loopback { "" } else { " refused (not loopback)" });
        if !loopback {
            reply.reject(russh::ChannelOpenFailure::AdministrativelyProhibited).await;
            return Ok(());
        }
        self.tunnels.lock().unwrap().insert(channel.id());
        let target = (host.to_string(), port as u16);
        tokio::spawn(async move {
            match tokio::net::TcpStream::connect(target).await {
                Ok(mut sock) => {
                    reply.accept().await;
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut sock, &mut stream).await;
                }
                Err(_) => reply.reject(russh::ChannelOpenFailure::ConnectFailed).await,
            }
        });
        Ok(())
    }

    async fn tcpip_forward(&mut self, address: &str, port: &mut u32, s: &mut Session) -> Result<bool, Self::Error> {
        let Ok(listener) = TcpListener::bind(("127.0.0.1", *port as u16)).await else {
            eprintln!("tcpip-forward {address}:{port} refused (port taken)");
            return Ok(false);
        };
        *port = listener.local_addr().unwrap().port() as u32;
        eprintln!("tcpip-forward: listening on 127.0.0.1:{port} (asked for {address})");
        let (asked, bound) = (address.to_string(), *port);
        let handle = s.handle();
        let tunnels = self.tunnels.clone();
        let task = tokio::spawn(async move {
            while let Ok((mut sock, peer)) = listener.accept().await {
                let handle = handle.clone();
                let asked = asked.clone();
                let tunnels = tunnels.clone();
                tokio::spawn(async move {
                    let Ok(ch) = handle
                        .channel_open_forwarded_tcpip(asked, bound, peer.ip().to_string(), peer.port() as u32)
                        .await
                    else {
                        return;
                    };
                    tunnels.lock().unwrap().insert(ch.id());
                    let mut stream = ch.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut sock, &mut stream).await;
                });
            }
        });
        self.listeners.insert(bound, task);
        Ok(true)
    }

    async fn cancel_tcpip_forward(&mut self, _address: &str, port: u32, _s: &mut Session) -> Result<bool, Self::Error> {
        eprintln!("cancel tcpip-forward on port {port}");
        Ok(self.listeners.remove(&port).map(|l| l.abort()).is_some())
    }

    async fn subsystem_request(&mut self, ch: ChannelId, name: &str, s: &mut Session) -> Result<(), Self::Error> {
        let (Some(root), Some(binary)) = (self.sftp_root.clone(), sftp_server()) else {
            s.channel_failure(ch)?;
            return Ok(());
        };
        let Some(channel) = self.channels.remove(&ch).filter(|_| name == "sftp") else {
            s.channel_failure(ch)?;
            return Ok(());
        };
        let spawned = tokio::process::Command::new(binary)
            .arg("-d")
            .arg(root.as_path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn();
        let mut child = match spawned {
            Ok(c) => c,
            Err(e) => {
                eprintln!("sftp-server: {e}");
                s.channel_failure(ch)?;
                return Ok(());
            }
        };
        s.channel_success(ch)?;
        self.sftp.insert(ch);
        eprintln!("sftp session in {}", root.display());
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (mut rx, mut tx) = tokio::io::split(channel.into_stream());
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let up = async move {
                let _ = tokio::io::copy(&mut rx, &mut stdin).await;
            };
            let down = async move {
                let _ = tokio::io::copy(&mut stdout, &mut tx).await;
                let _ = tx.shutdown().await;
            };
            tokio::join!(up, down);
            let _ = child.wait().await;
        });
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn pty_request(
        &mut self,
        _ch: ChannelId,
        _term: &str,
        cols: u32,
        rows: u32,
        _pw: u32,
        _ph: u32,
        _m: &[(russh::Pty, u32)],
        _s: &mut Session,
    ) -> Result<(), Self::Error> {
        self.size = (cols, rows);
        Ok(())
    }

    async fn window_change_request(
        &mut self,
        ch: ChannelId,
        cols: u32,
        rows: u32,
        _pw: u32,
        _ph: u32,
        s: &mut Session,
    ) -> Result<(), Self::Error> {
        self.size = (cols, rows);
        if self.keys_mode {
            s.data(ch, keys_screen(self.size, "resized").into_bytes())?;
        }
        Ok(())
    }

    async fn shell_request(&mut self, ch: ChannelId, s: &mut Session) -> Result<(), Self::Error> {
        // The scripted shell works through `data()`; an unread channel
        // object would only queue up a copy of every keystroke.
        self.channels.remove(&ch);
        s.channel_success(ch)?;
        let hello = format!(
            "Welcome to the Yutty dev server ({}x{}). Type `help`.\r\n{PROMPT}",
            self.size.0, self.size.1
        );
        s.data(ch, hello.into_bytes())?;
        Ok(())
    }

    async fn data(&mut self, ch: ChannelId, data: &[u8], s: &mut Session) -> Result<(), Self::Error> {
        if self.sftp.contains(&ch) || self.tunnels.lock().unwrap().contains(&ch) {
            return Ok(());
        }
        if self.keys_mode {
            if data == b"q" {
                self.keys_mode = false;
                // Leave the alternate screen and application cursor mode.
                s.data(ch, format!("\x1b[?1l\x1b[?1049l{PROMPT}").into_bytes())?;
            } else {
                s.data(ch, keys_screen(self.size, &format!("{data:?}")).into_bytes())?;
            }
            return Ok(());
        }
        let line = self.line.entry(ch).or_default();
        for &b in data {
            match b {
                b'\r' | b'\n' => {
                    let raw = std::mem::take(line);
                    let cmd = String::from_utf8_lossy(&raw).trim().to_string();
                    // What each line arrived as, for checking what a
                    // client typed (dev server only: no real secrets here).
                    eprintln!("yutty-devserver: line {}", raw.escape_ascii());
                    s.data(ch, b"\r\n".to_vec())?;
                    let out = match cmd.as_str() {
                        // "中文 日志 GB18030" in GB18030, for clients that decode it.
                        "gbk" => {
                            let mut b = vec![0xD6, 0xD0, 0xCE, 0xC4, b' ', 0xC8, 0xD5, 0xD6, 0xBE];
                            b.extend_from_slice(b" GB18030\r\n");
                            b.extend_from_slice(PROMPT.as_bytes());
                            s.data(ch, b)?;
                            continue;
                        }
                        "bracket on" => "\x1b[?2004h".into(),
                        "bracket off" => "\x1b[?2004l".into(),
                        _ if !raw.is_ascii() => {
                            // Unknown non-ASCII input: echoed as received.
                            let mut b = raw.clone();
                            b.extend_from_slice(b": command not found\r\n");
                            b.extend_from_slice(PROMPT.as_bytes());
                            s.data(ch, b)?;
                            continue;
                        }
                        "" => String::new(),
                        "help" => "commands: help, colors, flood, keys, gbk, bracket on|off, exit\r\n".into(),
                        "colors" => colors(),
                        "flood" => {
                            let handle = s.handle();
                            tokio::spawn(async move {
                                for i in 0..20_000u32 {
                                    let l = format!("\x1b[3{}m{i:06}\x1b[0m the quick brown fox · 宽字符 · 🐱\r\n", 1 + i % 6);
                                    if handle.data(ch, l.into_bytes()).await.is_err() {
                                        return;
                                    }
                                }
                                let _ = handle.data(ch, PROMPT.as_bytes().to_vec()).await;
                            });
                            continue;
                        }
                        "keys" => {
                            self.keys_mode = true;
                            // Alternate screen + application cursor keys, like vim.
                            s.data(ch, format!("\x1b[?1049h\x1b[?1h{}", keys_screen(self.size, "-")).into_bytes())?;
                            return Ok(());
                        }
                        "exit" => {
                            s.data(ch, b"bye\r\n".to_vec())?;
                            s.exit_status_request(ch, 0)?;
                            s.eof(ch)?;
                            s.close(ch)?;
                            return Ok(());
                        }
                        other => format!("{other}: command not found\r\n"),
                    };
                    s.data(ch, format!("{out}{PROMPT}").into_bytes())?;
                }
                0x7f | 0x08 => {
                    if line.pop().is_some() {
                        s.data(ch, b"\x08 \x08".to_vec())?;
                    }
                }
                0x03 => {
                    line.clear();
                    s.data(ch, format!("^C\r\n{PROMPT}").into_bytes())?;
                }
                _ => {
                    line.push(b);
                    s.data(ch, vec![b])?;
                }
            }
        }
        Ok(())
    }
}

fn keys_screen((cols, rows): (u32, u32), last: &str) -> String {
    let mut out = String::from("\x1b[2J\x1b[H");
    out += &format!("\x1b[7m keys mode — {cols}x{rows} — press q to quit \x1b[0m\r\n\r\n");
    out += &format!("last input: {last}\r\n\r\n");
    out += "Arrows should arrive as ESC O A/B/C/D (application cursor mode).\r\n";
    out
}

fn colors() -> String {
    let mut s = String::new();
    for i in 0..16 {
        s += &format!("\x1b[48;5;{i}m  {i:>2}  \x1b[0m");
        if i == 7 {
            s += "\r\n";
        }
    }
    s += "\r\n";
    for i in 0..48u32 {
        let r = 255 - i * 5;
        s += &format!("\x1b[48;2;{r};{};{}m \x1b[0m", i * 5, 128);
    }
    s + "\r\n\x1b[1mbold\x1b[0m \x1b[3mitalic\x1b[0m \x1b[4munderline\x1b[0m 中文宽字符 😀\r\n"
}
