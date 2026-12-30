//! End-to-end tests against an in-process russh server.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use russh::keys::{Algorithm, PrivateKey, ssh_key::LineEnding};
use russh::server::{self, Auth, Msg, Server as _, Session};
use russh::{Channel, ChannelId, MethodKind, MethodSet};
use tokio::net::TcpListener;
use yutty_ssh::known_hosts::KnownHosts;
use yutty_ssh::session::{
    AuthMethod, Chunk, ConnectSpec, Credentials, HostKeyPrompt, KiPrompt, Prompter, SecretKind,
    Shell, ShellSpec, SshError, Stage,
};
use zeroize::Zeroizing;

const FLOOD: usize = 2 * 1024 * 1024;

#[derive(Clone)]
struct TestServer {
    user_key: Option<russh::keys::PublicKey>,
}

impl server::Server for TestServer {
    type Handler = Conn;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Conn {
        Conn {
            user_key: self.user_key.clone(),
            size: (0, 0),
            term: String::new(),
            env: Vec::new(),
            ki_round: 0,
        }
    }
}

struct Conn {
    user_key: Option<russh::keys::PublicKey>,
    size: (u32, u32),
    term: String,
    env: Vec<String>,
    ki_round: u8,
}

impl server::Handler for Conn {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if user == "alice" && password == "pw" {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: server::VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        let ok = user == "carol"
            && self
                .user_key
                .as_ref()
                .is_some_and(|k| k.key_data() == key.public_key.key_data());
        Ok(if ok { Auth::Accept } else { Auth::reject() })
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        user: &str,
        _submethods: &str,
        response: Option<server::Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        if user != "bob" {
            return Ok(Auth::reject());
        }
        match (self.ki_round, response) {
            (0, _) => {
                self.ki_round = 1;
                Ok(Auth::Partial {
                    name: "2FA".into(),
                    instructions: "".into(),
                    prompts: vec![("Verification code: ".into(), false)].into(),
                })
            }
            (_, Some(mut r)) => {
                let answer = r.next().map(|b| b.to_vec()).unwrap_or_default();
                Ok(if answer == b"123456" {
                    Auth::Accept
                } else {
                    Auth::reject()
                })
            }
            _ => Ok(Auth::reject()),
        }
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

    async fn env_request(
        &mut self,
        _channel: ChannelId,
        name: &str,
        value: &str,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.env.push(format!("{name}={value}"));
        Ok(())
    }

    async fn pty_request(
        &mut self,
        _channel: ChannelId,
        term: &str,
        cols: u32,
        rows: u32,
        _pw: u32,
        _ph: u32,
        _modes: &[(russh::Pty, u32)],
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.term = term.to_string();
        self.size = (cols, rows);
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        let hello = format!(
            "hello {} {}x{} [{}]\r\n",
            self.term,
            self.size.0,
            self.size.1,
            self.env.join(",")
        );
        session.data(channel, hello.into_bytes())?;
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        command: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        let out: &[u8] = if command == b"cat /etc/os-release 2>/dev/null || uname -a" {
            b"NAME=\"Debian GNU/Linux\"\nID=debian\n"
        } else {
            b""
        };
        session.data(channel, out.to_vec())?;
        session.exit_status_request(channel, 0)?;
        session.eof(channel)?;
        session.close(channel)?;
        Ok(())
    }

    async fn window_change_request(
        &mut self,
        channel: ChannelId,
        cols: u32,
        rows: u32,
        _pw: u32,
        _ph: u32,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.data(channel, format!("size {cols}x{rows}\r\n").into_bytes())?;
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        match data {
            b"exit\r" => {
                session.exit_status_request(channel, 3)?;
                session.eof(channel)?;
                session.close(channel)?;
            }
            b"flood\r" => {
                let handle = session.handle();
                tokio::spawn(async move {
                    let block = vec![b'x'; 8192];
                    for _ in 0..FLOOD / block.len() {
                        if handle.data(channel, block.clone()).await.is_err() {
                            return;
                        }
                    }
                    let _ = handle.data(channel, b"END".to_vec()).await;
                });
            }
            other => session.data(channel, other.to_vec())?,
        }
        Ok(())
    }
}

async fn start(user_key: Option<russh::keys::PublicKey>, host_key: PrivateKey) -> u16 {
    let config = Arc::new(server::Config {
        keys: vec![host_key],
        auth_rejection_time: Duration::from_millis(1),
        auth_rejection_time_initial: Some(Duration::ZERO),
        methods: MethodSet::from(
            &[
                MethodKind::Password,
                MethodKind::PublicKey,
                MethodKind::KeyboardInteractive,
            ][..],
        ),
        ..Default::default()
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut srv = TestServer { user_key };
    tokio::spawn(async move {
        let _ = srv.run_on_socket(config, &listener).await;
    });
    port
}

fn host_key() -> PrivateKey {
    PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()
}

#[derive(Default)]
struct Script {
    accept_host: bool,
    password: Option<&'static str>,
    passphrase: Option<&'static str>,
    ki: Option<&'static str>,
    host_prompts: AtomicUsize,
    last_host_prompt: StdMutex<Option<HostKeyPrompt>>,
    stages: StdMutex<Vec<Stage>>,
}

#[async_trait]
impl Prompter for Script {
    async fn confirm_host_key(&self, prompt: HostKeyPrompt) -> bool {
        self.host_prompts.fetch_add(1, Ordering::SeqCst);
        *self.last_host_prompt.lock().unwrap() = Some(prompt);
        self.accept_host
    }
    async fn secret(&self, kind: SecretKind, _label: String) -> Option<Zeroizing<String>> {
        let v = match kind {
            SecretKind::Password => self.password,
            SecretKind::KeyPassphrase => self.passphrase,
        };
        v.map(|s| Zeroizing::new(s.to_string()))
    }
    async fn keyboard_interactive(
        &self,
        _n: String,
        _i: String,
        prompts: Vec<KiPrompt>,
    ) -> Option<Vec<String>> {
        assert_eq!(prompts.len(), 1);
        self.ki.map(|a| vec![a.to_string()])
    }
    fn stage(&self, stage: Stage) {
        self.stages.lock().unwrap().push(stage);
    }
}

fn spec(port: u16, user: &str, method: AuthMethod, credentials: Credentials) -> ConnectSpec {
    ConnectSpec {
        host: "127.0.0.1".into(),
        port,
        username: user.into(),
        method,
        credentials,
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 10,
    }
}

async fn connect_shell(
    spec: ConnectSpec,
    known_hosts: Arc<StdMutex<KnownHosts>>,
    prompter: Arc<dyn Prompter>,
    now_ms: u64,
) -> Result<Shell, SshError> {
    let shell = ShellSpec {
        term: "xterm-256color".into(),
        cols: 80,
        rows: 24,
        env: vec![("LANG".into(), "en_US.UTF-8".into())],
    };
    yutty_ssh::session::connect_shell(spec, shell, known_hosts, prompter, now_ms).await
}

async fn read_until(shell: &Shell, needle: &str) -> String {
    let mut seen = String::new();
    let fut = async {
        loop {
            match shell.read().await {
                Chunk::Data(d) => {
                    seen.push_str(&String::from_utf8_lossy(&d));
                    if seen.contains(needle) {
                        return;
                    }
                }
                Chunk::Exit(_) | Chunk::Closed => return,
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), fut)
        .await
        .expect("read timed out");
    seen
}

fn pw(s: &str) -> Option<Zeroizing<String>> {
    Some(Zeroizing::new(s.to_string()))
}

#[tokio::test(flavor = "multi_thread")]
async fn password_shell_resize_and_exit() {
    let port = start(None, host_key()).await;
    let kh = Arc::new(StdMutex::new(KnownHosts::default()));
    let p = Arc::new(Script {
        accept_host: true,
        ..Default::default()
    });
    let creds = Credentials {
        password: pw("pw"),
        ..Default::default()
    };
    let shell = connect_shell(
        spec(port, "alice", AuthMethod::Auto, creds),
        kh.clone(),
        p.clone(),
        1,
    )
    .await
    .unwrap();

    let hello = read_until(&shell, "\r\n").await;
    assert_eq!(hello, "hello xterm-256color 80x24 [LANG=en_US.UTF-8]\r\n");
    assert_eq!(kh.lock().unwrap().entries.len(), 1);
    assert_eq!(
        *p.stages.lock().unwrap(),
        [
            Stage::Connecting,
            Stage::Handshake,
            Stage::Authenticating,
            Stage::OpeningShell,
            Stage::Ready
        ]
    );

    shell.write(b"hi ".to_vec());
    shell.write("宽 🐱".as_bytes().to_vec());
    assert!(read_until(&shell, "🐱").await.ends_with("hi 宽 🐱"));

    shell.resize(120, 40);
    assert_eq!(read_until(&shell, "\r\n").await, "size 120x40\r\n");

    shell.write(b"exit\r".to_vec());
    let mut exit = None;
    loop {
        match shell.read().await {
            Chunk::Exit(c) => exit = Some(c),
            Chunk::Closed => break,
            Chunk::Data(_) => {}
        }
    }
    assert_eq!(exit, Some(3));
    assert!(matches!(shell.read().await, Chunk::Closed));
}

#[tokio::test(flavor = "multi_thread")]
async fn host_key_unknown_rejected_then_trusted_then_changed() {
    let key = host_key();
    let port = start(None, key.clone()).await;
    let kh = Arc::new(StdMutex::new(KnownHosts::default()));
    let creds = || Credentials {
        password: pw("pw"),
        ..Default::default()
    };

    let reject = Arc::new(Script::default());
    let r = connect_shell(
        spec(port, "alice", AuthMethod::Auto, creds()),
        kh.clone(),
        reject.clone(),
        1,
    )
    .await;
    assert!(matches!(r, Err(SshError::HostKeyRejected)), "{:?}", r.err());
    assert!(kh.lock().unwrap().entries.is_empty());
    assert!(
        reject
            .last_host_prompt
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .previous_fingerprint
            .is_none()
    );

    let accept = Arc::new(Script {
        accept_host: true,
        ..Default::default()
    });
    connect_shell(
        spec(port, "alice", AuthMethod::Auto, creds()),
        kh.clone(),
        accept.clone(),
        1,
    )
    .await
    .unwrap();
    connect_shell(
        spec(port, "alice", AuthMethod::Auto, creds()),
        kh.clone(),
        accept.clone(),
        1,
    )
    .await
    .unwrap();
    assert_eq!(
        accept.host_prompts.load(Ordering::SeqCst),
        1,
        "trusted key must not prompt again"
    );

    // Same host:port, new key: the prompt must carry the old fingerprint.
    let trusted = kh.lock().unwrap().entries[0].clone();
    let other_port = start(None, host_key()).await;
    kh.lock().unwrap().entries[0].port = other_port;
    let wary = Arc::new(Script::default());
    let r = connect_shell(
        spec(other_port, "alice", AuthMethod::Auto, creds()),
        kh.clone(),
        wary.clone(),
        1,
    )
    .await;
    assert!(matches!(r, Err(SshError::HostKeyRejected)));
    let prompt = wary.last_host_prompt.lock().unwrap().clone().unwrap();
    assert_eq!(
        prompt.previous_fingerprint.as_deref(),
        Some(trusted.fingerprint.as_str())
    );
    assert_ne!(prompt.fingerprint, trusted.fingerprint);
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_password_asks_then_fails_or_cancels() {
    let port = start(None, host_key()).await;
    let kh = Arc::new(StdMutex::new(KnownHosts::default()));

    let cancel = Arc::new(Script {
        accept_host: true,
        ..Default::default()
    });
    let creds = Credentials {
        password: pw("nope"),
        ..Default::default()
    };
    let r = connect_shell(
        spec(port, "alice", AuthMethod::Password, creds),
        kh.clone(),
        cancel,
        1,
    )
    .await;
    assert!(matches!(r, Err(SshError::Cancelled)), "{:?}", r.err());

    let retry = Arc::new(Script {
        accept_host: true,
        password: Some("pw"),
        ..Default::default()
    });
    let creds = Credentials {
        password: pw("nope"),
        ..Default::default()
    };
    assert!(
        connect_shell(
            spec(port, "alice", AuthMethod::Password, creds),
            kh,
            retry,
            1
        )
        .await
        .is_ok()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn encrypted_key_prompts_for_passphrase() {
    let user = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let port = start(Some(user.public_key().clone()), host_key()).await;
    let pem = user
        .encrypt(&mut rand::rng(), "s3cret")
        .unwrap()
        .to_openssh(LineEnding::LF)
        .unwrap();
    let kh = Arc::new(StdMutex::new(KnownHosts::default()));
    let p = Arc::new(Script {
        accept_host: true,
        passphrase: Some("s3cret"),
        ..Default::default()
    });
    let creds = Credentials {
        private_key: Some(pem),
        ..Default::default()
    };
    let shell = connect_shell(spec(port, "carol", AuthMethod::Key, creds), kh, p, 1)
        .await
        .unwrap();
    assert!(read_until(&shell, "\r\n").await.starts_with("hello"));
}

#[tokio::test(flavor = "multi_thread")]
async fn keyboard_interactive_second_factor() {
    let port = start(None, host_key()).await;
    let kh = Arc::new(StdMutex::new(KnownHosts::default()));
    let p = Arc::new(Script {
        accept_host: true,
        ki: Some("123456"),
        ..Default::default()
    });
    let shell = connect_shell(
        spec(port, "bob", AuthMethod::Auto, Credentials::default()),
        kh,
        p,
        1,
    )
    .await
    .unwrap();
    assert!(read_until(&shell, "\r\n").await.starts_with("hello"));
}

#[tokio::test(flavor = "multi_thread")]
async fn flood_arrives_whole_in_bounded_chunks() {
    let port = start(None, host_key()).await;
    let kh = Arc::new(StdMutex::new(KnownHosts::default()));
    let p = Arc::new(Script {
        accept_host: true,
        ..Default::default()
    });
    let creds = Credentials {
        password: pw("pw"),
        ..Default::default()
    };
    let shell = connect_shell(spec(port, "alice", AuthMethod::Auto, creds), kh, p, 1)
        .await
        .unwrap();
    read_until(&shell, "\r\n").await;

    shell.write(b"flood\r".to_vec());
    let mut total = 0usize;
    let mut chunks = 0usize;
    let mut tail = Vec::new();
    let fut = async {
        loop {
            match shell.read().await {
                Chunk::Data(d) => {
                    assert!(d.len() <= yutty_ssh::session::MAX_CHUNK + 8192);
                    total += d.len();
                    chunks += 1;
                    tail.extend_from_slice(&d);
                    if tail.len() > 16 {
                        tail.drain(..tail.len() - 16);
                    }
                    if tail.ends_with(b"END") {
                        return;
                    }
                }
                _ => panic!("closed early"),
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(20), fut)
        .await
        .expect("flood timed out");
    assert_eq!(total, FLOOD + 3);
    assert!(
        chunks < FLOOD / 1024,
        "output should be coalesced, got {chunks} chunks"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn server_ident_and_a_command_beside_the_shell() {
    let port = start(None, host_key()).await;
    let kh = Arc::new(StdMutex::new(KnownHosts::default()));
    let p = Arc::new(Script { accept_host: true, ..Default::default() });
    let shell = connect_shell(spec(port, "alice", AuthMethod::Password, Credentials { password: pw("pw"), ..Default::default() }), kh, p, 1)
        .await
        .unwrap();
    read_until(&shell, "hello").await;
    let conn = shell.connection();
    let ident = conn.server_ident().expect("ident recorded once a channel opened");
    assert!(ident.starts_with("SSH-2.0-") && ident.to_lowercase().contains("russh"), "{ident}");
    let out = conn
        .exec_capture(yutty_vault_probe(), 1024, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(out, b"NAME=\"Debian GNU/Linux\"\nID=debian\n");
    // Capped output.
    assert_eq!(conn.exec_capture(yutty_vault_probe(), 4, Duration::from_secs(5)).await.unwrap(), b"NAME");
    // The shell still works.
    shell.write(b"ping\r".to_vec());
    read_until(&shell, "ping").await;
    shell.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_saved_passphrase_and_encrypted_pkcs8_prompt_and_unlock() {
    let user = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let port = start(Some(user.public_key().clone()), host_key()).await;
    let mut buf = Vec::new();
    russh::keys::encode_pkcs8_pem_encrypted(&user, b"s3cret", 1000, &mut buf).unwrap();
    let pkcs8 = Zeroizing::new(String::from_utf8(buf).unwrap().replace('\n', "\r\n"));
    let kh = Arc::new(StdMutex::new(KnownHosts::default()));
    let p = Arc::new(Script {
        accept_host: true,
        passphrase: Some("s3cret"),
        ..Default::default()
    });
    // Saved passphrase is wrong: decode_key must fall back to prompting.
    let creds = Credentials {
        private_key: Some(pkcs8),
        passphrase: pw("stale-wrong"),
        ..Default::default()
    };
    let shell = connect_shell(spec(port, "carol", AuthMethod::Key, creds), kh.clone(), p, 1)
        .await
        .unwrap();
    assert!(read_until(&shell, "\r\n").await.starts_with("hello"));
    shell.close().await;

    // An unencrypted PKCS#8 key still unlocks even if a stale passphrase is stored.
    let mut plain_buf = Vec::new();
    russh::keys::encode_pkcs8_pem(&user, &mut plain_buf).unwrap();
    let plain_pkcs8 = Zeroizing::new(String::from_utf8(plain_buf).unwrap());
    let no_prompt = Arc::new(Script {
        accept_host: true,
        ..Default::default()
    });
    let creds = Credentials {
        private_key: Some(plain_pkcs8),
        passphrase: pw("unused"),
        ..Default::default()
    };
    let shell = connect_shell(spec(port, "carol", AuthMethod::Key, creds), kh, no_prompt, 1)
        .await
        .unwrap();
    assert!(read_until(&shell, "\r\n").await.starts_with("hello"));
    shell.close().await;
}

fn yutty_vault_probe() -> &'static str {
    "cat /etc/os-release 2>/dev/null || uname -a"
}
