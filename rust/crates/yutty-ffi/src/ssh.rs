//! SSH sessions for Kotlin.
//!
//! Output is pulled: Kotlin loops on [`SshSession::read`], which gives SSH
//! flow control for free when the UI falls behind. Everything that needs a
//! human (host key, password, passphrase, keyboard-interactive) goes through
//! the [`Prompts`] callback.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use yutty_ssh::known_hosts::KnownHosts;
use yutty_ssh::proxy::{ProxyKind, ProxySpec};
use yutty_ssh::session::{self, Chunk, ConnectSpec, Connection, Credentials, Shell, ShellSpec};
use zeroize::Zeroizing;

use crate::{FfiError, SftpSession, Vault, on_runtime};
use yutty_vault::resolve::Method;

const KNOWN_HOSTS_FILE: &str = "known_hosts.json";

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum AuthMethod {
    Auto,
    Password,
    Key,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct EnvVar {
    pub name: String,
    pub value: String,
}

/// A connection request without secrets: those come from the vault or from
/// [`Prompts::secret`].
#[derive(Debug, Clone, uniffi::Record)]
pub struct ConnectRequest {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub method: AuthMethod,
    pub term: String,
    pub cols: u32,
    pub rows: u32,
    /// 0 disables keepalives.
    pub keepalive_secs: u32,
    pub keepalive_max: u32,
    pub env: Vec<EnvVar>,
}

/// Terminal and keepalive settings for [`Core::connect_host`].
#[derive(Debug, Clone, uniffi::Record)]
pub struct SessionOptions {
    pub term: String,
    pub cols: u32,
    pub rows: u32,
    /// 0 disables keepalives.
    pub keepalive_secs: u32,
    pub keepalive_max: u32,
    pub env: Vec<EnvVar>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct HostKeyPrompt {
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    pub fingerprint: String,
    /// Set when this host used to present a different key.
    pub previous_fingerprint: Option<String>,
}

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum SecretKind {
    Password,
    KeyPassphrase,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct KiPrompt {
    pub text: String,
    pub echo: bool,
}

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum ConnectStage {
    Connecting,
    Handshake,
    Authenticating,
    OpeningShell,
    Ready,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct KnownHostRecord {
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    pub fingerprint: String,
    pub added_at: u64,
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum SessionEvent {
    Data { bytes: Vec<u8> },
    Exit { code: u32 },
    Closed,
}

/// Implemented in Kotlin. Methods may suspend for as long as the user takes.
#[uniffi::export(with_foreign)]
#[async_trait::async_trait]
pub trait Prompts: Send + Sync {
    async fn confirm_host_key(&self, prompt: HostKeyPrompt) -> bool;
    /// `None` cancels the connection attempt.
    async fn secret(&self, kind: SecretKind, label: String) -> Option<String>;
    async fn keyboard_interactive(
        &self,
        name: String,
        instructions: String,
        prompts: Vec<KiPrompt>,
    ) -> Option<Vec<String>>;
    fn stage(&self, stage: ConnectStage);
    /// Before each hop of a route with jump hosts: `index` counts from 0,
    /// the target is `total - 1`.
    fn hop(&self, index: u32, total: u32, host: String);
}

/// The process-wide native core: owns on-disk state under `data_dir`.
#[derive(uniffi::Object)]
pub struct Core {
    data_dir: PathBuf,
    known_hosts: Arc<StdMutex<KnownHosts>>,
}

#[uniffi::export]
impl Core {
    /// Loads state from `data_dir` (the app's private files directory).
    /// Does file I/O: call it off the main thread.
    #[uniffi::constructor]
    pub fn new(data_dir: String) -> Result<Arc<Self>, FfiError> {
        let data_dir = PathBuf::from(data_dir);
        std::fs::create_dir_all(&data_dir).map_err(io)?;
        let known_hosts = match std::fs::read(data_dir.join(KNOWN_HOSTS_FILE)) {
            Ok(bytes) => KnownHosts::from_json(&bytes).map_err(|e| FfiError::Io { detail: e.to_string() })?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => KnownHosts::default(),
            Err(e) => return Err(io(e)),
        };
        Ok(Arc::new(Core {
            data_dir,
            known_hosts: Arc::new(StdMutex::new(known_hosts)),
        }))
    }

    /// Connects and opens an interactive shell.
    pub async fn connect(
        &self,
        request: ConnectRequest,
        prompts: Arc<dyn Prompts>,
    ) -> Result<Arc<SshSession>, FfiError> {
        let spec = ConnectSpec {
            host: request.host,
            port: request.port,
            username: request.username,
            method: match request.method {
                AuthMethod::Auto => session::AuthMethod::Auto,
                AuthMethod::Password => session::AuthMethod::Password,
                AuthMethod::Key => session::AuthMethod::Key,
            },
            credentials: Credentials::default(),
            keepalive_interval: (request.keepalive_secs > 0)
                .then(|| Duration::from_secs(request.keepalive_secs.into())),
            keepalive_max: request.keepalive_max as usize,
        };
        let shell = ShellSpec {
            term: request.term,
            cols: request.cols,
            rows: request.rows,
            env: request.env.into_iter().map(|e| (e.name, e.value)).collect(),
        };
        self.open_shell(Route { hops: vec![spec], proxy: None, startup_command: None }, shell, prompts).await
    }

    /// Connects to a saved host. Address, username and saved secrets are
    /// read from the vault inside Rust; they never reach Kotlin.
    pub async fn connect_host(
        &self,
        vault: Arc<Vault>,
        host_id: String,
        options: SessionOptions,
        prompts: Arc<dyn Prompts>,
    ) -> Result<Arc<SshSession>, FfiError> {
        let route = host_route(&vault, &host_id, options.keepalive_secs, options.keepalive_max)?;
        let shell = ShellSpec {
            term: options.term,
            cols: options.cols,
            rows: options.rows,
            env: options.env.into_iter().map(|e| (e.name, e.value)).collect(),
        };
        self.open_shell(route, shell, prompts).await
    }

    /// Connects to a saved host and opens SFTP only, without a shell.
    /// `keepalive_*` are the app's defaults; the vault's settings win.
    pub async fn connect_host_sftp(
        &self,
        vault: Arc<Vault>,
        host_id: String,
        keepalive_secs: u32,
        keepalive_max: u32,
        prompts: Arc<dyn Prompts>,
    ) -> Result<Arc<SftpSession>, FfiError> {
        let route = host_route(&vault, &host_id, keepalive_secs, keepalive_max)?;
        let (conn, prompts) = self.connection(route, prompts).await?;
        prompts.stage(ConnectStage::OpeningShell);
        // On failure the connection is dropped with the future, which
        // disconnects it: nothing else holds it yet.
        let sftp = on_runtime(async move { conn.open_sftp().await }).await?;
        prompts.stage(ConnectStage::Ready);
        Ok(SftpSession::new(sftp))
    }

    /// Starts a shell on the phone itself, in `home` (the app's files
    /// directory), with the app's own permissions.
    pub fn open_local_shell(&self, home: String, options: SessionOptions) -> Result<Arc<SshSession>, FfiError> {
        let shell = crate::local::LocalShell::start(crate::local::LocalSpec {
            shell: crate::local::default_shell(),
            home,
            cols: options.cols,
            rows: options.rows,
            env: options.env.into_iter().map(|e| (e.name, e.value)).collect(),
        })
        .map_err(io)?;
        Ok(Arc::new(SshSession { backend: Backend::Local(shell), startup_command: None }))
    }

    pub fn known_hosts(&self) -> Vec<KnownHostRecord> {
        self.known_hosts
            .lock()
            .unwrap()
            .entries
            .iter()
            .map(|e| KnownHostRecord {
                host: e.host.clone(),
                port: e.port,
                algorithm: e.algorithm.clone(),
                fingerprint: e.fingerprint.clone(),
                added_at: e.added_at,
            })
            .collect()
    }

    pub fn forget_known_host(&self, host: String, port: u16) -> Result<bool, FfiError> {
        let mut kh = self.known_hosts.lock().unwrap();
        let removed = kh.forget(&host, port);
        if removed {
            save_known_hosts(&self.data_dir, &kh)?;
        }
        Ok(removed)
    }
}

/// What [`Core::connection`] dials: hops closest first, the target last.
pub(crate) struct Route {
    pub hops: Vec<ConnectSpec>,
    pub proxy: Option<ProxySpec>,
    pub startup_command: Option<String>,
}

/// Address, user, auth method, saved secrets and keepalive of a saved
/// host and of every jump host before it, and the proxy to dial through.
pub(crate) fn host_route(vault: &Vault, host_id: &str, keepalive_secs: u32, keepalive_max: u32) -> Result<Route, FfiError> {
    let r = vault.route(host_id)?;
    let startup_command = r.hops.last().and_then(|h| h.startup_command.clone());
    Ok(Route {
        hops: r.hops.into_iter().map(|c| hop_spec(c, keepalive_secs, keepalive_max)).collect(),
        proxy: r.proxy.map(|p| ProxySpec {
            kind: match p.kind {
                yutty_vault::resolve::ProxyKind::Http => ProxyKind::Http,
                yutty_vault::resolve::ProxyKind::Socks5 => ProxyKind::Socks5,
            },
            host: p.host,
            port: p.port,
            username: p.username,
            password: p.password.map(Zeroizing::new),
        }),
        startup_command,
    })
}

fn hop_spec(c: crate::vault::HostCredentials, keepalive_secs: u32, keepalive_max: u32) -> ConnectSpec {
    ConnectSpec {
        host: c.host,
        port: c.port,
        username: c.username,
        method: match c.method {
            Method::Password => session::AuthMethod::Password,
            Method::Key | Method::Certificate => session::AuthMethod::Key,
            Method::Auto => session::AuthMethod::Auto,
        },
        credentials: Credentials { password: c.password, private_key: c.private_key, passphrase: c.passphrase },
        // Keepalive synced in the vault (per host or global) wins over the
        // app's local preference.
        keepalive_interval: {
            let secs = c.keepalive.map_or(keepalive_secs, |k| k.0);
            (secs > 0).then(|| Duration::from_secs(secs.into()))
        },
        keepalive_max: c.keepalive.map_or(keepalive_max, |k| k.1) as usize,
    }
}

impl Core {
    /// Connects and authenticates, saving any host key the user trusted.
    pub(crate) async fn connection(
        &self,
        route: Route,
        prompts: Arc<dyn Prompts>,
    ) -> Result<(Connection, Arc<dyn Prompts>), FfiError> {
        let known_hosts = self.known_hosts.clone();
        let before = known_hosts.lock().unwrap().clone();
        let prompter = Arc::new(PromptBridge(prompts.clone()));
        let result =
            on_runtime(session::connect_route(route.hops, route.proxy, known_hosts.clone(), prompter, now_ms())).await;

        let after = known_hosts.lock().unwrap().clone();
        if after != before {
            save_known_hosts(&self.data_dir, &after)?;
        }
        Ok((result?, prompts))
    }

    async fn open_shell(
        &self,
        route: Route,
        shell: ShellSpec,
        prompts: Arc<dyn Prompts>,
    ) -> Result<Arc<SshSession>, FfiError> {
        let startup_command = route.startup_command.clone();
        let (conn, prompts) = self.connection(route, prompts).await?;
        prompts.stage(ConnectStage::OpeningShell);
        let shell = on_runtime(async move { conn.open_shell(&shell).await }).await?;
        prompts.stage(ConnectStage::Ready);
        Ok(Arc::new(SshSession { backend: Backend::Ssh(shell), startup_command }))
    }
}

/// An interactive terminal: an SSH shell, or a shell on the phone itself.
#[derive(uniffi::Object)]
pub struct SshSession {
    backend: Backend,
    startup_command: Option<String>,
}

enum Backend {
    Ssh(Shell),
    Local(crate::local::LocalShell),
}

impl SshSession {
    fn ssh(&self) -> Option<&Shell> {
        match &self.backend {
            Backend::Ssh(s) => Some(s),
            Backend::Local(_) => None,
        }
    }
}

#[uniffi::export]
impl SshSession {
    /// Optional startup command inherited from the host or its group.
    pub fn startup_command(&self) -> Option<String> {
        self.startup_command.clone()
    }

    /// Next output event. Runs on the caller's executor: the underlying
    /// queue is runtime-agnostic, so there is no thread hop per chunk.
    pub async fn read(&self) -> SessionEvent {
        let chunk = match &self.backend {
            Backend::Ssh(s) => s.read().await,
            Backend::Local(l) => l.read().await,
        };
        match chunk {
            Chunk::Data(bytes) => SessionEvent::Data { bytes },
            Chunk::Exit(code) => SessionEvent::Exit { code },
            Chunk::Closed => SessionEvent::Closed,
        }
    }

    /// Queues input; never blocks.
    pub fn write(&self, data: Vec<u8>) {
        match &self.backend {
            Backend::Ssh(s) => s.write(data),
            Backend::Local(l) => l.write(data),
        }
    }

    pub fn resize(&self, cols: u32, rows: u32) {
        match &self.backend {
            Backend::Ssh(s) => s.resize(cols, rows),
            Backend::Local(l) => l.resize(cols, rows),
        }
    }

    /// Sends EOF and disconnects (a local shell is hung up on). Like `read`,
    /// this only touches runtime-agnostic channels, so it runs on the
    /// caller's executor. (Not named `close`: that clashes with Kotlin's
    /// `AutoCloseable`.)
    pub async fn disconnect(&self) {
        match &self.backend {
            Backend::Ssh(s) => s.close().await,
            Backend::Local(l) => l.close(),
        }
    }

    /// Finds out which OS the server runs, the way the desktop does: from
    /// the identification line, else with one short command on this
    /// connection (unless `skip_probe`, or the server allows only one
    /// channel). An OS id, or `None` when nothing was learned (always for
    /// a local shell).
    pub async fn detect_os(&self, skip_probe: bool) -> Option<String> {
        use yutty_vault::host_icon;
        let conn = self.ssh()?.connection().clone();
        let ident = conn.server_ident().unwrap_or_default().to_string();
        match host_icon::detect_plan(&ident, skip_probe) {
            host_icon::Detect::Known(os) => return Some(os.into()),
            host_icon::Detect::Nothing => return None,
            host_icon::Detect::Probe => {}
        }
        let out = on_runtime(async move {
            conn.exec_capture(host_icon::PROBE_COMMAND, 256 * 1024, std::time::Duration::from_secs(8)).await
        })
        .await
        .ok()?;
        host_icon::os_from_probe(&String::from_utf8_lossy(&out)).map(String::from)
    }

    /// Opens SFTP on this session's connection: no second login. The
    /// connection stays up until both the shell and the SFTP session close.
    pub async fn open_sftp(&self) -> Result<Arc<SftpSession>, FfiError> {
        let conn = self
            .ssh()
            .ok_or_else(|| FfiError::Protocol { detail: "a local terminal has no SFTP".into() })?
            .connection()
            .clone();
        let sftp = on_runtime(async move { conn.open_sftp().await }).await?;
        Ok(SftpSession::new(sftp))
    }
}

struct PromptBridge(Arc<dyn Prompts>);

#[async_trait::async_trait]
impl session::Prompter for PromptBridge {
    async fn confirm_host_key(&self, p: session::HostKeyPrompt) -> bool {
        self.0
            .confirm_host_key(HostKeyPrompt {
                host: p.host,
                port: p.port,
                algorithm: p.algorithm,
                fingerprint: p.fingerprint,
                previous_fingerprint: p.previous_fingerprint,
            })
            .await
    }

    async fn secret(&self, kind: session::SecretKind, label: String) -> Option<Zeroizing<String>> {
        let kind = match kind {
            session::SecretKind::Password => SecretKind::Password,
            session::SecretKind::KeyPassphrase => SecretKind::KeyPassphrase,
        };
        self.0.secret(kind, label).await.map(Zeroizing::new)
    }

    async fn keyboard_interactive(
        &self,
        name: String,
        instructions: String,
        prompts: Vec<session::KiPrompt>,
    ) -> Option<Vec<String>> {
        let prompts = prompts
            .into_iter()
            .map(|p| KiPrompt {
                text: p.text,
                echo: p.echo,
            })
            .collect();
        self.0.keyboard_interactive(name, instructions, prompts).await
    }

    fn stage(&self, stage: session::Stage) {
        self.0.stage(match stage {
            session::Stage::Connecting => ConnectStage::Connecting,
            session::Stage::Handshake => ConnectStage::Handshake,
            session::Stage::Authenticating => ConnectStage::Authenticating,
            session::Stage::OpeningShell => ConnectStage::OpeningShell,
            session::Stage::Ready => ConnectStage::Ready,
        });
    }

    fn hop(&self, index: usize, total: usize, host: &str) {
        self.0.hop(index as u32, total as u32, host.to_string());
    }
}

fn save_known_hosts(dir: &Path, kh: &KnownHosts) -> Result<(), FfiError> {
    write_atomic(&dir.join(KNOWN_HOSTS_FILE), &kh.to_json())
}

/// temp file → fsync → rename, so a crash never leaves a torn file.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), FfiError> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp).map_err(io)?;
    f.write_all(bytes).map_err(io)?;
    f.sync_all().map_err(io)?;
    std::fs::rename(&tmp, path).map_err(io)?;
    if let Some(parent) = path.parent()
        && let Ok(d) = std::fs::File::open(parent)
    {
        let _ = d.sync_all();
    }
    Ok(())
}

fn io(e: std::io::Error) -> FfiError {
    FfiError::Io { detail: e.to_string() }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
