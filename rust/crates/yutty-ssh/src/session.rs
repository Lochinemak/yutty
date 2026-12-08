//! Connect, authenticate, open an interactive shell, and move bytes.

use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use russh::client::{self, AuthResult, KeyboardInteractiveAuthResponse};
use russh::keys::{PrivateKeyWithHashAlg, PublicKeyOrCertificate, decode_secret_key};
use russh::{ChannelMsg, MethodKind, Pty};
use tokio::sync::{Mutex, mpsc};
use zeroize::Zeroizing;

use crate::known_hosts::{HostKeyStatus, KnownHosts, PresentedKey};

/// How long to wait for TCP plus the SSH handshake.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// Upper bound for the whole authentication phase, prompts included.
pub const AUTH_TIMEOUT: Duration = Duration::from_secs(120);
/// Output is coalesced into chunks of at most this many bytes.
pub const MAX_CHUNK: usize = 64 * 1024;
/// Chunks buffered between the pump and the reader. When full, the pump
/// stops draining the channel and SSH flow control pushes back on the server.
const CHUNK_QUEUE: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMethod {
    /// none → publickey → keyboard-interactive → password
    Auto,
    /// password → keyboard-interactive
    Password,
    /// publickey → keyboard-interactive (no password fallback)
    Key,
}

#[derive(Default)]
pub struct Credentials {
    pub password: Option<Zeroizing<String>>,
    /// OpenSSH, PKCS#8 or PuTTY private key text.
    pub private_key: Option<Zeroizing<String>>,
    pub passphrase: Option<Zeroizing<String>>,
}

pub struct ConnectSpec {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub method: AuthMethod,
    pub credentials: Credentials,
    /// `None` disables keepalives.
    pub keepalive_interval: Option<Duration>,
    /// Unanswered keepalives before the connection is declared dead.
    pub keepalive_max: usize,
    pub term: String,
    pub cols: u32,
    pub rows: u32,
    /// Sent as `env` requests before the shell; refusals are ignored.
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Connecting,
    Handshake,
    Authenticating,
    OpeningShell,
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKeyPrompt {
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    pub fingerprint: String,
    /// `None` for a first connection; the previously trusted key otherwise.
    pub previous_fingerprint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretKind {
    Password,
    KeyPassphrase,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KiPrompt {
    pub text: String,
    pub echo: bool,
}

/// The user side of a connection attempt. Every method may wait on a human.
#[async_trait]
pub trait Prompter: Send + Sync {
    async fn confirm_host_key(&self, prompt: HostKeyPrompt) -> bool;
    async fn secret(&self, kind: SecretKind, label: String) -> Option<Zeroizing<String>>;
    async fn keyboard_interactive(
        &self,
        name: String,
        instructions: String,
        prompts: Vec<KiPrompt>,
    ) -> Option<Vec<String>>;
    fn stage(&self, stage: Stage);
}

#[derive(Debug, thiserror::Error)]
pub enum SshError {
    #[error("could not connect: {0}")]
    Connect(String),
    #[error("timed out")]
    Timeout,
    #[error("host key rejected")]
    HostKeyRejected,
    #[error("authentication failed")]
    AuthFailed,
    #[error("cancelled")]
    Cancelled,
    #[error("private key could not be read: {0}")]
    Key(String),
    #[error("{0}")]
    Protocol(String),
}

impl From<russh::Error> for SshError {
    fn from(e: russh::Error) -> Self {
        SshError::Protocol(e.to_string())
    }
}

pub enum Chunk {
    Data(Vec<u8>),
    /// The remote command exited; the channel closes right after.
    Exit(u32),
    Closed,
}

enum Input {
    Data(Vec<u8>),
    Resize(u32, u32),
    Close,
}

/// An interactive shell on a live connection.
pub struct Shell {
    input: mpsc::UnboundedSender<Input>,
    output: Mutex<mpsc::Receiver<Chunk>>,
    handle: Arc<client::Handle<Client>>,
}

impl Shell {
    /// Next output chunk. Returns [`Chunk::Closed`] forever once the
    /// channel is gone.
    pub async fn read(&self) -> Chunk {
        self.output
            .lock()
            .await
            .recv()
            .await
            .unwrap_or(Chunk::Closed)
    }

    /// Queues keyboard input. Never blocks; ordering is preserved.
    pub fn write(&self, data: Vec<u8>) {
        let _ = self.input.send(Input::Data(data));
    }

    pub fn resize(&self, cols: u32, rows: u32) {
        let _ = self.input.send(Input::Resize(cols, rows));
    }

    pub async fn close(&self) {
        let _ = self.input.send(Input::Close);
        let _ = self
            .handle
            .disconnect(russh::Disconnect::ByApplication, "", "en")
            .await;
    }
}

/// Connects, verifies the host key against `known_hosts` (asking the
/// prompter when it is unknown or changed), authenticates and opens a shell.
/// `known_hosts` is updated in place when the user trusts a key.
pub async fn connect_shell(
    spec: ConnectSpec,
    known_hosts: Arc<StdMutex<KnownHosts>>,
    prompter: Arc<dyn Prompter>,
    now_ms: u64,
) -> Result<Shell, SshError> {
    let mut config = client::Config {
        keepalive_interval: spec.keepalive_interval,
        keepalive_max: spec.keepalive_max,
        inactivity_timeout: None,
        nodelay: true,
        ..Default::default()
    };
    // A bigger window keeps bulk output (logs, `cat`) flowing on high-latency links.
    config.window_size = 4 * 1024 * 1024;
    let config = Arc::new(config);

    let verdict = Arc::new(StdMutex::new(None));
    let client = Client {
        host: spec.host.clone(),
        port: spec.port,
        known_hosts,
        prompter: prompter.clone(),
        now_ms,
        verdict: verdict.clone(),
    };

    prompter.stage(Stage::Connecting);
    let addr = (spec.host.clone(), spec.port);
    let connected =
        tokio::time::timeout(CONNECT_TIMEOUT, client::connect(config, addr, client)).await;
    let mut handle = match connected {
        Err(_) => return Err(SshError::Timeout),
        Ok(Ok(h)) => h,
        Ok(Err(e)) => {
            return Err(match verdict.lock().unwrap().take() {
                Some(false) => SshError::HostKeyRejected,
                _ => SshError::Connect(e.to_string()),
            });
        }
    };

    prompter.stage(Stage::Authenticating);
    match tokio::time::timeout(
        AUTH_TIMEOUT,
        authenticate(&mut handle, &spec, prompter.as_ref()),
    )
    .await
    {
        Err(_) => return Err(SshError::Timeout),
        Ok(r) => r?,
    }

    prompter.stage(Stage::OpeningShell);
    let channel = handle.channel_open_session().await?;
    for (k, v) in &spec.env {
        let _ = channel.set_env(false, k.as_str(), v.as_str()).await;
    }
    let modes = [
        (Pty::ECHO, 1),
        (Pty::TTY_OP_ISPEED, 38400),
        (Pty::TTY_OP_OSPEED, 38400),
    ];
    channel
        .request_pty(false, &spec.term, spec.cols, spec.rows, 0, 0, &modes)
        .await?;
    channel.request_shell(true).await?;

    let (mut read_half, write_half) = channel.split();
    let (out_tx, out_rx) = mpsc::channel(CHUNK_QUEUE);
    tokio::spawn(async move {
        loop {
            let first = match read_half.wait().await {
                None => break,
                Some(m) => m,
            };
            let mut buf = Vec::new();
            let mut pending = Some(first);
            // Coalesce whatever is already queued, up to MAX_CHUNK.
            while let Some(msg) = pending.take() {
                match msg {
                    ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                        buf.extend_from_slice(&data);
                    }
                    ChannelMsg::ExitStatus { exit_status } => {
                        if !buf.is_empty()
                            && out_tx
                                .send(Chunk::Data(std::mem::take(&mut buf)))
                                .await
                                .is_err()
                        {
                            return;
                        }
                        let _ = out_tx.send(Chunk::Exit(exit_status)).await;
                    }
                    ChannelMsg::Eof | ChannelMsg::Close => {
                        if !buf.is_empty() {
                            let _ = out_tx.send(Chunk::Data(std::mem::take(&mut buf))).await;
                        }
                        let _ = out_tx.send(Chunk::Closed).await;
                        return;
                    }
                    _ => {}
                }
                if buf.len() >= MAX_CHUNK {
                    break;
                }
                // `wait` on an already-filled queue returns without yielding
                // to the network, so this only drains what has arrived.
                pending = tokio::select! {
                    biased;
                    m = read_half.wait() => m,
                    _ = std::future::ready(()) => None,
                };
            }
            if !buf.is_empty() && out_tx.send(Chunk::Data(buf)).await.is_err() {
                return;
            }
        }
        let _ = out_tx.send(Chunk::Closed).await;
    });

    let (in_tx, mut in_rx) = mpsc::unbounded_channel::<Input>();
    tokio::spawn(async move {
        while let Some(input) = in_rx.recv().await {
            let r = match input {
                Input::Data(d) => write_half.data(&d[..]).await,
                Input::Resize(c, r) => write_half.window_change(c, r, 0, 0).await,
                Input::Close => {
                    let _ = write_half.eof().await;
                    let _ = write_half.close().await;
                    break;
                }
            };
            if r.is_err() {
                break;
            }
        }
    });

    prompter.stage(Stage::Ready);
    Ok(Shell {
        input: in_tx,
        output: Mutex::new(out_rx),
        handle: Arc::new(handle),
    })
}

async fn authenticate(
    handle: &mut client::Handle<Client>,
    spec: &ConnectSpec,
    prompter: &dyn Prompter,
) -> Result<(), SshError> {
    let user = spec.username.as_str();
    let order: &[MethodKind] = match spec.method {
        AuthMethod::Auto => &[
            MethodKind::None,
            MethodKind::PublicKey,
            MethodKind::KeyboardInteractive,
            MethodKind::Password,
        ],
        AuthMethod::Password => &[MethodKind::Password, MethodKind::KeyboardInteractive],
        AuthMethod::Key => &[MethodKind::PublicKey, MethodKind::KeyboardInteractive],
    };

    // Methods the server still accepts; unknown until the first reply.
    let mut allowed: Option<Vec<MethodKind>> = None;
    let mut password_used = false;

    for &method in order {
        if let Some(a) = &allowed
            && method != MethodKind::None
            && !a.contains(&method)
        {
            continue;
        }
        let result = match method {
            MethodKind::None => handle.authenticate_none(user).await?,
            MethodKind::PublicKey => {
                let Some(pem) = &spec.credentials.private_key else {
                    continue;
                };
                let key = decode_key(
                    pem,
                    spec.credentials.passphrase.as_ref().map(|p| p.as_str()),
                    prompter,
                )
                .await?;
                let hash = handle.best_supported_rsa_hash().await?.flatten();
                handle
                    .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                    .await?
            }
            MethodKind::Password => {
                // The saved password first (if any), then ask the user up to
                // three times, like OpenSSH's NumberOfPasswordPrompts.
                let label = format!("{user}@{}", spec.host);
                let mut asked = 0;
                loop {
                    let pw = match &spec.credentials.password {
                        Some(p) if !password_used => p.clone(),
                        _ => {
                            asked += 1;
                            match prompter.secret(SecretKind::Password, label.clone()).await {
                                Some(p) => p,
                                None => return Err(SshError::Cancelled),
                            }
                        }
                    };
                    password_used = true;
                    let r = handle.authenticate_password(user, pw.as_str()).await?;
                    let partial = matches!(
                        r,
                        AuthResult::Failure {
                            partial_success: true,
                            ..
                        }
                    );
                    if r.success() || partial || asked >= 3 {
                        break r;
                    }
                }
            }
            MethodKind::KeyboardInteractive => {
                keyboard_interactive(handle, user, spec, prompter, &mut password_used).await?
            }
            _ => continue,
        };
        match result {
            AuthResult::Success => return Ok(()),
            AuthResult::Failure {
                remaining_methods, ..
            } => {
                allowed = Some(remaining_methods.iter().copied().collect());
            }
        }
    }
    Err(SshError::AuthFailed)
}

async fn keyboard_interactive(
    handle: &mut client::Handle<Client>,
    user: &str,
    spec: &ConnectSpec,
    prompter: &dyn Prompter,
    password_used: &mut bool,
) -> Result<AuthResult, SshError> {
    let mut reply = handle
        .authenticate_keyboard_interactive_start(user, None::<String>)
        .await?;
    for _round in 0..16 {
        match reply {
            KeyboardInteractiveAuthResponse::Success => return Ok(AuthResult::Success),
            KeyboardInteractiveAuthResponse::Failure {
                remaining_methods,
                partial_success,
            } => {
                return Ok(AuthResult::Failure {
                    remaining_methods,
                    partial_success,
                });
            }
            KeyboardInteractiveAuthResponse::InfoRequest {
                name,
                instructions,
                prompts,
            } => {
                let answers = if prompts.is_empty() {
                    Vec::new()
                } else if prompts.len() == 1
                    && !prompts[0].echo
                    && !*password_used
                    && spec.credentials.password.is_some()
                    && prompts[0].prompt.to_ascii_lowercase().contains("password")
                {
                    // The common PAM case: one hidden "Password:" prompt.
                    *password_used = true;
                    vec![spec.credentials.password.as_ref().unwrap().to_string()]
                } else {
                    let asked = prompts
                        .iter()
                        .map(|p| KiPrompt {
                            text: p.prompt.clone(),
                            echo: p.echo,
                        })
                        .collect();
                    match prompter
                        .keyboard_interactive(name, instructions, asked)
                        .await
                    {
                        Some(a) => a,
                        None => return Err(SshError::Cancelled),
                    }
                };
                reply = handle
                    .authenticate_keyboard_interactive_respond(answers)
                    .await?;
            }
        }
    }
    Err(SshError::AuthFailed)
}

async fn decode_key(
    pem: &str,
    passphrase: Option<&str>,
    prompter: &dyn Prompter,
) -> Result<russh::keys::PrivateKey, SshError> {
    match decode_secret_key(pem, passphrase) {
        Ok(k) => return Ok(k),
        Err(e) if passphrase.is_some() => return Err(SshError::Key(e.to_string())),
        Err(_) => {}
    }
    // Probably encrypted and we have no passphrase: ask, a few times.
    for _ in 0..3 {
        let Some(p) = prompter
            .secret(SecretKind::KeyPassphrase, String::new())
            .await
        else {
            return Err(SshError::Cancelled);
        };
        if let Ok(k) = decode_secret_key(pem, Some(p.as_str())) {
            return Ok(k);
        }
    }
    Err(SshError::Key("wrong passphrase".into()))
}

pub(crate) struct Client {
    host: String,
    port: u16,
    known_hosts: Arc<StdMutex<KnownHosts>>,
    prompter: Arc<dyn Prompter>,
    now_ms: u64,
    /// `Some(false)` once the user rejected the key.
    verdict: Arc<StdMutex<Option<bool>>>,
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        self.prompter.stage(Stage::Handshake);
        let key = match server_public_key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(cert) => {
                russh::keys::PublicKey::from(cert.public_key().clone())
            }
        };
        let presented = PresentedKey::from_public_key(&key);
        let status = self
            .known_hosts
            .lock()
            .unwrap()
            .check(&self.host, self.port, &presented);
        let previous_fingerprint = match status {
            HostKeyStatus::Trusted => return Ok(true),
            HostKeyStatus::Unknown => None,
            HostKeyStatus::Changed {
                previous_fingerprint,
                ..
            } => Some(previous_fingerprint),
        };
        let accepted = self
            .prompter
            .confirm_host_key(HostKeyPrompt {
                host: self.host.clone(),
                port: self.port,
                algorithm: presented.algorithm.clone(),
                fingerprint: presented.fingerprint.clone(),
                previous_fingerprint,
            })
            .await;
        *self.verdict.lock().unwrap() = Some(accepted);
        if accepted {
            self.known_hosts
                .lock()
                .unwrap()
                .trust(&self.host, self.port, &presented, self.now_ms);
        }
        Ok(accepted)
    }
}
