//! Connect, authenticate, open an interactive shell, and move bytes.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use std::future::Future;
use std::time::Duration;
use tokio::time::Instant;

use async_trait::async_trait;
use russh::client::{self, AuthResult, DisconnectReason, KeyboardInteractiveAuthResponse};
use russh::keys::{PrivateKeyWithHashAlg, PublicKeyOrCertificate, decode_secret_key};
use russh::{ChannelMsg, MethodKind, Pty};
use tokio::sync::{Mutex, mpsc, watch};
use zeroize::Zeroizing;

use crate::keyinfo::{is_encrypted_key, normalize_pem, unsupported_legacy_cipher};
use crate::known_hosts::{HostKeyStatus, KnownHosts, PresentedKey};
use crate::forward::RemoteForwards;
use crate::proxy::{self, DialError, ProxySpec};

/// How long to wait for TCP (and the proxy) plus the SSH handshake, per
/// hop. Time spent waiting on the user does not count (see [`PauseClock`]).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// Upper bound for one hop's authentication, again not counting prompts.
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
}

/// What an interactive shell channel asks for.
#[derive(Debug, Clone)]
pub struct ShellSpec {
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
    /// Opening the shell or SFTP channel.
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
    /// A route with jump hosts reports each hop before dialing it:
    /// `index` counts from 0, the target is `total - 1`.
    fn hop(&self, _index: usize, _total: usize, _host: &str) {}
}

/// Pauses the connection timeouts while any prompt waits on the user,
/// so a slow answer to "trust this host key?" is not a timeout.
#[derive(Default)]
pub(crate) struct PauseClock {
    state: StdMutex<PauseState>,
    changed: tokio::sync::Notify,
}

#[derive(Default)]
struct PauseState {
    open: usize,
    paused: Duration,
    since: Option<Instant>,
}

impl PauseClock {
    fn begin(&self) {
        let mut st = self.state.lock().unwrap();
        if st.open == 0 {
            st.since = Some(Instant::now());
        }
        st.open += 1;
        drop(st);
        self.changed.notify_waiters();
    }

    fn end(&self) {
        let mut st = self.state.lock().unwrap();
        st.open -= 1;
        if st.open == 0
            && let Some(since) = st.since.take()
        {
            st.paused += since.elapsed();
        }
        drop(st);
        self.changed.notify_waiters();
    }

    /// Total time paused so far, and whether a prompt is open now.
    fn paused(&self) -> (Duration, bool) {
        let st = self.state.lock().unwrap();
        (st.paused + st.since.map(|s| s.elapsed()).unwrap_or_default(), st.open > 0)
    }

    /// `fut` with a time limit that stands still while a prompt is open.
    pub(crate) async fn timeout<F: Future>(&self, limit: Duration, fut: F) -> Result<F::Output, SshError> {
        let start = Instant::now();
        let (paused_at_start, _) = self.paused();
        tokio::pin!(fut);
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let (paused, open) = self.paused();
            let wake = start + limit + (paused - paused_at_start);
            tokio::select! {
                r = &mut fut => return Ok(r),
                _ = changed => {}
                _ = tokio::time::sleep_until(wake), if !open => {
                    if !self.paused().1 {
                        return Err(SshError::Timeout);
                    }
                }
            }
        }
    }
}

/// A prompter that pauses `clock` while any of its prompts is open.
struct Timed {
    inner: Arc<dyn Prompter>,
    clock: Arc<PauseClock>,
}

/// Ends the pause even when the prompt's future is dropped mid-wait.
struct Open<'a>(&'a PauseClock);

impl<'a> Open<'a> {
    fn new(c: &'a PauseClock) -> Self {
        c.begin();
        Open(c)
    }
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        self.0.end();
    }
}

#[async_trait]
impl Prompter for Timed {
    async fn confirm_host_key(&self, prompt: HostKeyPrompt) -> bool {
        let _open = Open::new(&self.clock);
        self.inner.confirm_host_key(prompt).await
    }
    async fn secret(&self, kind: SecretKind, label: String) -> Option<Zeroizing<String>> {
        let _open = Open::new(&self.clock);
        self.inner.secret(kind, label).await
    }
    async fn keyboard_interactive(&self, name: String, instructions: String, prompts: Vec<KiPrompt>) -> Option<Vec<String>> {
        let _open = Open::new(&self.clock);
        self.inner.keyboard_interactive(name, instructions, prompts).await
    }
    fn stage(&self, stage: Stage) {
        self.inner.stage(stage)
    }
    fn hop(&self, index: usize, total: usize, host: &str) {
        self.inner.hop(index, total, host)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SshError {
    #[error("could not connect: {0}")]
    Connect(String),
    #[error("proxy: {0}")]
    Proxy(String),
    /// A jump host failed; `hop` counts from 0. The inner error says how.
    #[error("jump host {host}: {source}")]
    Hop {
        hop: usize,
        host: String,
        #[source]
        source: Box<SshError>,
    },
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

/// An authenticated SSH connection. Shells and SFTP sessions each hold a
/// [`Lease`] on it; the connection is closed when the last lease is
/// released (or dropped).
#[derive(Clone)]
pub struct Connection {
    inner: Arc<ConnInner>,
}

struct ConnInner {
    handle: client::Handle<Client>,
    /// The jump hosts the target is reached through, closest first. They
    /// live at most as long as the target connection; shared with the target's
    /// handler so a remote EOF tears them down too.
    jumps: Arc<StdMutex<Vec<client::Handle<Client>>>>,
    remote: Arc<RemoteForwards>,
    leases: AtomicUsize,
    /// The target's identification line (`SSH-2.0-…`).
    ident: Arc<OnceLock<String>>,
}

/// One user of a [`Connection`].
pub(crate) struct Lease {
    conn: Connection,
    released: AtomicBool,
}

impl Lease {
    fn new(conn: &Connection) -> Lease {
        conn.inner.leases.fetch_add(1, Ordering::SeqCst);
        Lease {
            conn: conn.clone(),
            released: AtomicBool::new(false),
        }
    }

    pub(crate) fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Gives the lease back; the last one disconnects.
    pub(crate) async fn release(&self) {
        if self.released.swap(true, Ordering::SeqCst) {
            return;
        }
        if self.conn.inner.leases.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.conn.disconnect().await;
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        // Without a release the count only matters for other leases: the
        // russh handle disconnects on its own once the last clone is gone.
        if !self.released.swap(true, Ordering::SeqCst) {
            self.conn.inner.leases.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl Connection {
    pub fn is_closed(&self) -> bool {
        self.inner.handle.is_closed()
    }

    pub(crate) fn handle(&self) -> &client::Handle<Client> {
        &self.inner.handle
    }

    pub(crate) fn lease(&self) -> Lease {
        Lease::new(self)
    }

    /// Closes the connection and its jump hosts now, whoever holds leases.
    pub async fn disconnect(&self) {
        let _ = self.inner.handle.disconnect(russh::Disconnect::ByApplication, "", "en").await;
        disconnect_jumps(&self.inner.jumps).await;
    }

    /// The server's identification line, e.g. `SSH-2.0-OpenSSH_9.6`.
    pub fn server_ident(&self) -> Option<&str> {
        self.inner.ident.get().map(String::as_str)
    }

    /// Runs `command` on a new exec channel and returns its standard
    /// output, at most `limit` bytes. Gives up after `timeout`.
    pub async fn exec_capture(&self, command: &str, limit: usize, timeout: Duration) -> Result<Vec<u8>, SshError> {
        let run = async {
            let mut channel = self.inner.handle.channel_open_session().await?;
            channel.exec(true, command).await?;
            let mut out = Vec::new();
            while let Some(msg) = channel.wait().await {
                match msg {
                    ChannelMsg::Data { data } => {
                        out.extend_from_slice(&data);
                        if out.len() >= limit {
                            out.truncate(limit);
                            break;
                        }
                    }
                    ChannelMsg::Failure => return Err(SshError::Protocol("exec refused".into())),
                    ChannelMsg::Eof | ChannelMsg::Close => break,
                    _ => {}
                }
            }
            let _ = channel.close().await;
            Ok(out)
        };
        tokio::time::timeout(timeout, run).await.map_err(|_| SshError::Timeout)?
    }

    pub(crate) fn remote_forwards(&self) -> &RemoteForwards {
        &self.inner.remote
    }

    /// Opens an interactive shell with a PTY on this connection.
    pub async fn open_shell(&self, spec: &ShellSpec) -> Result<Shell, SshError> {
        let lease = self.lease();
        let channel = self.inner.handle.channel_open_session().await?;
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
        Ok(Shell::start(channel, lease))
    }
}

/// An interactive shell on a live connection.
pub struct Shell {
    input: mpsc::UnboundedSender<Input>,
    stop: watch::Sender<bool>,
    output: Mutex<mpsc::Receiver<Chunk>>,
    lease: Lease,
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

    /// Closes the shell channel, interrupting any stalled write. The
    /// connection goes too, unless an SFTP session opened on it is still in use.
    pub async fn close(&self) {
        let _ = self.stop.send(true);
        let _ = self.input.send(Input::Close);
        self.lease.release().await;
    }

    /// The connection this shell runs on, for opening SFTP next to it.
    pub fn connection(&self) -> &Connection {
        self.lease.connection()
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
    }
}

/// Connects, verifies the host key against `known_hosts` (asking the
/// prompter when it is unknown or changed) and authenticates.
/// `known_hosts` is updated in place when the user trusts a key.
pub async fn connect(
    spec: ConnectSpec,
    known_hosts: Arc<StdMutex<KnownHosts>>,
    prompter: Arc<dyn Prompter>,
    now_ms: u64,
) -> Result<Connection, SshError> {
    connect_route(vec![spec], None, known_hosts, prompter, now_ms).await
}

/// Connects to the last of `hops` through the ones before it (jump
/// hosts, closest first), dialing the first through `proxy` if given.
/// Every hop checks its own host key and authenticates on its own.
pub async fn connect_route(
    hops: Vec<ConnectSpec>,
    proxy: Option<ProxySpec>,
    known_hosts: Arc<StdMutex<KnownHosts>>,
    prompter: Arc<dyn Prompter>,
    now_ms: u64,
) -> Result<Connection, SshError> {
    assert!(!hops.is_empty(), "a route needs its target");
    let clock = Arc::new(PauseClock::default());
    let prompter: Arc<dyn Prompter> = Arc::new(Timed { inner: prompter, clock: clock.clone() });
    let total = hops.len();
    let mut jumps: Vec<client::Handle<Client>> = Vec::new();
    let target_jumps = Arc::new(StdMutex::new(Vec::new()));
    let mut remote = None;
    let mut ident = None;
    for (i, spec) in hops.into_iter().enumerate() {
        if total > 1 {
            prompter.hop(i, total, &spec.host);
        }
        let host = spec.host.clone();
        let on_disconnect = if i + 1 == total { Some(target_jumps.clone()) } else { None };
        let r = connect_hop(spec, i, proxy.as_ref(), jumps.last(), on_disconnect, &known_hosts, &prompter, &clock, now_ms).await;
        match r {
            Ok((h, r, id)) => {
                jumps.push(h);
                remote = Some(r);
                ident = Some(id);
            }
            Err(e) => {
                for j in jumps.iter().rev() {
                    let _ = j.disconnect(russh::Disconnect::ByApplication, "", "en").await;
                }
                return Err(if i + 1 < total {
                    SshError::Hop { hop: i, host, source: Box::new(e) }
                } else {
                    e
                });
            }
        }
    }
    let handle = jumps.pop().expect("the target was connected");
    *target_jumps.lock().unwrap() = jumps;
    if handle.is_closed() {
        disconnect_jumps(&target_jumps).await;
    }
    Ok(Connection {
        inner: Arc::new(ConnInner {
            handle,
            jumps: target_jumps,
            remote: remote.expect("the target was connected"),
            leases: AtomicUsize::new(0),
            ident: ident.expect("the target was connected"),
        }),
    })
}

async fn disconnect_jumps(jumps: &Arc<StdMutex<Vec<client::Handle<Client>>>>) {
    let list = std::mem::take(&mut *jumps.lock().unwrap());
    for jump in list.into_iter().rev() {
        let _ = jump.disconnect(russh::Disconnect::ByApplication, "", "en").await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn connect_hop(
    spec: ConnectSpec,
    index: usize,
    proxy: Option<&ProxySpec>,
    through: Option<&client::Handle<Client>>,
    on_disconnect: Option<Arc<StdMutex<Vec<client::Handle<Client>>>>>,
    known_hosts: &Arc<StdMutex<KnownHosts>>,
    prompter: &Arc<dyn Prompter>,
    clock: &PauseClock,
    now_ms: u64,
) -> Result<(client::Handle<Client>, Arc<RemoteForwards>, Arc<OnceLock<String>>), SshError> {
    let mut config = client::Config {
        keepalive_interval: spec.keepalive_interval,
        keepalive_max: spec.keepalive_max,
        inactivity_timeout: None,
        nodelay: true,
        ..Default::default()
    };
    // A bigger window keeps bulk output (logs, `cat`, SFTP downloads)
    // flowing on high-latency links.
    config.window_size = 4 * 1024 * 1024;
    let config = Arc::new(config);

    let verdict = Arc::new(StdMutex::new(None));
    let remote = Arc::new(RemoteForwards::default());
    let ident = Arc::new(OnceLock::new());
    let client = Client {
        ident: ident.clone(),
        host: spec.host.clone(),
        port: spec.port,
        known_hosts: known_hosts.clone(),
        prompter: prompter.clone(),
        now_ms,
        verdict: verdict.clone(),
        remote: remote.clone(),
        jumps_on_disconnect: on_disconnect,
    };

    prompter.stage(Stage::Connecting);
    let connected = clock
        .timeout(CONNECT_TIMEOUT, async {
            let stream: Box<dyn Io> = match through {
                // Later hops: a direct-tcpip channel through the previous one.
                Some(prev) => Box::new(
                    prev.channel_open_direct_tcpip(spec.host.as_str(), spec.port as u32, "127.0.0.1", 0)
                        .await
                        .map_err(|e| SshError::Connect(e.to_string()))?
                        .into_stream(),
                ),
                None => Box::new(
                    proxy::dial(&spec.host, spec.port, if index == 0 { proxy } else { None })
                        .await
                        .map_err(|e| match e {
                            DialError::Io(e) if proxy.is_none() => SshError::Connect(e.to_string()),
                            e => SshError::Proxy(e.to_string()),
                        })?,
                ),
            };
            client::connect_stream(config, stream, client).await.map_err(|e| match verdict.lock().unwrap().take() {
                Some(false) => SshError::HostKeyRejected,
                _ => SshError::Connect(e.to_string()),
            })
        })
        .await?;
    let mut handle = connected?;

    prompter.stage(Stage::Authenticating);
    clock.timeout(AUTH_TIMEOUT, authenticate(&mut handle, &spec, prompter.as_ref())).await??;
    Ok((handle, remote, ident))
}

trait Io: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Io for T {}

/// [`connect`], then [`Connection::open_shell`].
pub async fn connect_shell(
    spec: ConnectSpec,
    shell: ShellSpec,
    known_hosts: Arc<StdMutex<KnownHosts>>,
    prompter: Arc<dyn Prompter>,
    now_ms: u64,
) -> Result<Shell, SshError> {
    let conn = connect(spec, known_hosts, prompter.clone(), now_ms).await?;
    prompter.stage(Stage::OpeningShell);
    let shell = conn.open_shell(&shell).await?;
    prompter.stage(Stage::Ready);
    Ok(shell)
}

impl Shell {
    fn start(channel: russh::Channel<client::Msg>, lease: Lease) -> Shell {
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
    let (stop_tx, mut stop_rx) = watch::channel(false);
    tokio::spawn(async move {
        loop {
            let input = tokio::select! {
                biased;
                _ = stop_rx.changed(), if !*stop_rx.borrow() => {
                    let _ = tokio::time::timeout(Duration::from_millis(250), async {
                        let _ = write_half.eof().await;
                        let _ = write_half.close().await;
                    })
                    .await;
                    break;
                }
                msg = in_rx.recv() => match msg {
                    Some(m) => m,
                    None => break,
                },
            };
            if *stop_rx.borrow() {
                break;
            }
            let write_fut = async {
                match input {
                    Input::Data(d) => write_half.data(&d[..]).await,
                    Input::Resize(c, r) => write_half.window_change(c, r, 0, 0).await,
                    Input::Close => {
                        let _ = write_half.eof().await;
                        let _ = write_half.close().await;
                        Err(russh::Error::Disconnect)
                    }
                }
            };
            let done = tokio::select! {
                biased;
                _ = stop_rx.changed() => true,
                r = write_fut => r.is_err(),
            };
            if done {
                break;
            }
        }
    });

        Shell {
            input: in_tx,
            stop: stop_tx,
            output: Mutex::new(out_rx),
            lease,
        }
    }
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
    let norm = normalize_pem(pem);
    let passphrase = passphrase.filter(|p| !p.is_empty());
    if let Some(p) = passphrase
        && let Ok(k) = decode_secret_key(&norm, Some(p))
    {
        return Ok(k);
    }
    match decode_secret_key(&norm, None) {
        Ok(k) => return Ok(k),
        Err(e) if !is_encrypted_key(&norm, &e) => return Err(SshError::Key(e.to_string())),
        Err(_) => {}
    }
    if let Some(cipher) = unsupported_legacy_cipher(&norm) {
        return Err(SshError::Key(format!("unsupported encrypted PEM ({cipher})")));
    }
    // Encrypted (and either no passphrase was saved or the saved one did not
    // unlock it): ask the user up to three times.
    for _ in 0..3 {
        let Some(p) = prompter
            .secret(SecretKind::KeyPassphrase, String::new())
            .await
        else {
            return Err(SshError::Cancelled);
        };
        if let Ok(k) = decode_secret_key(&norm, Some(p.as_str())) {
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
    remote: Arc<RemoteForwards>,
    ident: Arc<OnceLock<String>>,
    jumps_on_disconnect: Option<Arc<StdMutex<Vec<client::Handle<Client>>>>>,
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn disconnected(
        &mut self,
        _reason: DisconnectReason<Self::Error>,
    ) -> Result<(), Self::Error> {
        if let Some(jumps) = &self.jumps_on_disconnect {
            let jumps = jumps.clone();
            tokio::spawn(async move {
                disconnect_jumps(&jumps).await;
            });
        }
        Ok(())
    }

    // The first channel (the shell, SFTP or a forward) records the
    // server's identification line; kex_done's types are not public.
    async fn channel_open_confirmation(
        &mut self,
        _id: russh::ChannelId,
        _max_packet_size: u32,
        _window_size: u32,
        session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let _ = self.ident.set(String::from_utf8_lossy(session.remote_sshid()).trim().to_string());
        Ok(())
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<client::Msg>,
        _connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        self.remote.open(channel, connected_port, reply, session);
        Ok(())
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn open_prompts_stop_the_clock() {
        let clock = PauseClock::default();
        // 60 s waiting on the user, then 5 s of work: within 20 s.
        let r = clock
            .timeout(Duration::from_secs(20), async {
                let open = Open::new(&clock);
                tokio::time::sleep(Duration::from_secs(60)).await;
                drop(open);
                tokio::time::sleep(Duration::from_secs(5)).await;
                42
            })
            .await;
        assert_eq!(r.unwrap(), 42);

        // Work before and after a prompt adds up: 15 s + 15 s is over.
        let r = clock
            .timeout(Duration::from_secs(20), async {
                tokio::time::sleep(Duration::from_secs(15)).await;
                let open = Open::new(&clock);
                tokio::time::sleep(Duration::from_secs(60)).await;
                drop(open);
                tokio::time::sleep(Duration::from_secs(15)).await;
            })
            .await;
        assert!(matches!(r, Err(SshError::Timeout)));

        // Nothing open: an ordinary timeout.
        let r = clock.timeout(Duration::from_secs(20), tokio::time::sleep(Duration::from_secs(21))).await;
        assert!(matches!(r, Err(SshError::Timeout)));
    }
}
