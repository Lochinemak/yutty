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

use std::collections::HashMap;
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
    Dev { authorized: Arc::new(authorized) }.run_on_socket(config, &listener).await.unwrap();
}

#[derive(Clone)]
struct Dev {
    authorized: Arc<Vec<PublicKey>>,
}

impl server::Server for Dev {
    type Handler = Conn;
    fn new_client(&mut self, peer: Option<std::net::SocketAddr>) -> Conn {
        eprintln!("connection from {peer:?}");
        Conn { authorized: self.authorized.clone(), ..Conn::default() }
    }
}

#[derive(Default)]
struct Conn {
    line: HashMap<ChannelId, Vec<u8>>,
    size: (u32, u32),
    keys_mode: bool,
    authorized: Arc<Vec<PublicKey>>,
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
        _c: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _s: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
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
        s.channel_success(ch)?;
        let hello = format!(
            "Welcome to the Yutty dev server ({}x{}). Type `help`.\r\n{PROMPT}",
            self.size.0, self.size.1
        );
        s.data(ch, hello.into_bytes())?;
        Ok(())
    }

    async fn data(&mut self, ch: ChannelId, data: &[u8], s: &mut Session) -> Result<(), Self::Error> {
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
                    let cmd = String::from_utf8_lossy(line).trim().to_string();
                    line.clear();
                    s.data(ch, b"\r\n".to_vec())?;
                    let out = match cmd.as_str() {
                        "" => String::new(),
                        "help" => "commands: help, colors, flood, keys, exit\r\n".into(),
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
