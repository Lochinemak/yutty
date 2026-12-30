//! SFTP against OpenSSH's own `sftp-server`, run behind an in-process
//! russh server. Skipped when no `sftp-server` binary is installed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use russh::keys::{Algorithm, PrivateKey};
use russh::server::{self, Auth, Msg, Server as _, Session};
use russh::{Channel, ChannelId, MethodKind, MethodSet};
use tokio::net::TcpListener;
use yutty_ssh::known_hosts::KnownHosts;
use yutty_ssh::session::{
    AuthMethod, ConnectSpec, Connection, Credentials, HostKeyPrompt, KiPrompt, Prompter,
    SecretKind, ShellSpec, Stage, connect,
};
use yutty_ssh::sftp::{EntryKind, SftpError};
use zeroize::Zeroizing;

const SFTP_SERVERS: &[&str] = &[
    "/usr/libexec/sftp-server",
    "/usr/lib/openssh/sftp-server",
    "/usr/lib/ssh/sftp-server",
    "/usr/libexec/openssh/sftp-server",
];

fn sftp_server() -> Option<&'static str> {
    SFTP_SERVERS.iter().copied().find(|p| Path::new(p).exists())
}

#[derive(Clone)]
struct TestServer {
    root: PathBuf,
    binary: &'static str,
}

impl server::Server for TestServer {
    type Handler = Conn;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Conn {
        Conn {
            root: self.root.clone(),
            binary: self.binary,
            channels: HashMap::new(),
        }
    }
}

struct Conn {
    root: PathBuf,
    binary: &'static str,
    channels: HashMap<ChannelId, Channel<Msg>>,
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

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        _channel: ChannelId,
        _term: &str,
        _cols: u32,
        _rows: u32,
        _pw: u32,
        _ph: u32,
        _modes: &[(russh::Pty, u32)],
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        session.data(channel, b"shell\r\n".to_vec())?;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let Some(channel) = self.channels.remove(&id).filter(|_| name == "sftp") else {
            session.channel_failure(id)?;
            return Ok(());
        };
        session.channel_success(id)?;
        let mut child = tokio::process::Command::new(self.binary)
            .arg("-d")
            .arg(&self.root)
            .arg("-e")
            .arg("-l")
            .arg("QUIET")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("spawn sftp-server");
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
}

async fn start(root: PathBuf, binary: &'static str) -> u16 {
    let config = Arc::new(server::Config {
        keys: vec![PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()],
        auth_rejection_time: Duration::from_millis(1),
        auth_rejection_time_initial: Some(Duration::ZERO),
        methods: MethodSet::from(&[MethodKind::Password][..]),
        ..Default::default()
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut srv = TestServer { root, binary };
    tokio::spawn(async move {
        let _ = srv.run_on_socket(config, &listener).await;
    });
    port
}

#[derive(Default)]
struct Accept {
    stages: StdMutex<Vec<Stage>>,
}

#[async_trait]
impl Prompter for Accept {
    async fn confirm_host_key(&self, _p: HostKeyPrompt) -> bool {
        true
    }
    async fn secret(&self, _k: SecretKind, _l: String) -> Option<Zeroizing<String>> {
        None
    }
    async fn keyboard_interactive(
        &self,
        _n: String,
        _i: String,
        _p: Vec<KiPrompt>,
    ) -> Option<Vec<String>> {
        None
    }
    fn stage(&self, stage: Stage) {
        self.stages.lock().unwrap().push(stage);
    }
}

async fn connected(port: u16) -> Connection {
    let spec = ConnectSpec {
        host: "127.0.0.1".into(),
        port,
        username: "alice".into(),
        method: AuthMethod::Password,
        credentials: Credentials {
            password: Some(Zeroizing::new("pw".into())),
            ..Default::default()
        },
        keepalive_interval: None,
        keepalive_max: 3,
    };
    let kh = Arc::new(StdMutex::new(KnownHosts::default()));
    connect(spec, kh, Arc::new(Accept::default()), 1)
        .await
        .unwrap()
}

/// A temp dir with its canonical path (macOS puts temp under a symlink).
fn root() -> (tempfile::TempDir, PathBuf, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(dir.path()).unwrap();
    let bytes = real.as_os_str().as_encoded_bytes().to_vec();
    (dir, real, bytes)
}

fn join(dir: &[u8], name: &[u8]) -> Vec<u8> {
    let mut p = dir.to_vec();
    p.push(b'/');
    p.extend_from_slice(name);
    p
}

macro_rules! require_sftp_server {
    () => {
        match sftp_server() {
            Some(b) => b,
            None => {
                eprintln!("skipped: no sftp-server binary");
                return;
            }
        }
    };
}

#[tokio::test(flavor = "multi_thread")]
async fn browse_create_rename_and_delete() {
    let bin = require_sftp_server!();
    let (_keep, real, root) = root();
    std::fs::create_dir(real.join("docs")).unwrap();
    std::fs::write(real.join("docs/a.txt"), b"hello").unwrap();
    std::fs::write(real.join("中文.md"), b"x").unwrap();
    std::os::unix::fs::symlink(real.join("docs"), real.join("to-docs")).unwrap();
    std::os::unix::fs::symlink(real.join("missing"), real.join("dangling")).unwrap();
    // A name that is not UTF-8 must survive listing and rename. APFS
    // refuses such names, so there the test uses a plain one instead.
    use std::os::unix::ffi::OsStrExt;
    let odd: &[u8] = if std::fs::write(real.join(std::ffi::OsStr::from_bytes(b"caf\xe9.txt")), b"latin-1").is_ok() {
        b"caf\xe9.txt"
    } else {
        std::fs::write(real.join("cafe.txt"), b"latin-1").unwrap();
        b"cafe.txt"
    };

    let port = start(real.clone(), bin).await;
    let conn = connected(port).await;
    let sftp = conn.open_sftp().await.unwrap();
    assert_eq!(sftp.home().await.unwrap(), root);

    let mut list = sftp.list(&root).await.unwrap();
    list.sort_by(|a, b| a.name.cmp(&b.name));
    let names: Vec<&[u8]> = list.iter().map(|e| e.name.as_slice()).collect();
    assert_eq!(
        names,
        [
            odd,
            b"dangling",
            b"docs",
            b"to-docs",
            "中文.md".as_bytes()
        ]
    );
    let by = |n: &[u8]| list.iter().find(|e| e.name == n).unwrap().clone();
    assert_eq!(by(b"docs").kind, EntryKind::Dir);
    assert!(by(b"to-docs").kind == EntryKind::Symlink && by(b"to-docs").is_dir());
    assert!(by(b"dangling").kind == EntryKind::Symlink && !by(b"dangling").is_dir());
    assert_eq!(by("中文.md".as_bytes()).size, Some(1));

    let docs = join(&root, b"docs");
    // Following the link lists the target.
    let through = sftp.list(&join(&root, b"to-docs")).await.unwrap();
    assert_eq!(through.len(), 1);
    assert_eq!(sftp.canonicalize(&join(&docs, b"..")).await.unwrap(), root);

    // mkdir and rename refuse to clobber.
    assert_eq!(sftp.mkdir(&docs).await, Err(SftpError::Exists));
    sftp.mkdir(&join(&root, b"new")).await.unwrap();
    assert!(real.join("new").is_dir());
    let renamed = join(&root, b"renamed.txt");
    sftp.rename(&join(&root, odd), &renamed).await.unwrap();
    assert_eq!(std::fs::read(real.join("renamed.txt")).unwrap(), b"latin-1");
    assert_eq!(
        sftp.rename(&renamed, &join(&root, "中文.md".as_bytes())).await,
        Err(SftpError::Exists)
    );
    assert_eq!(
        sftp.stat(&join(&root, b"nope")).await,
        Err(SftpError::NotFound)
    );

    // Deleting a link never touches its target; a non-empty folder needs
    // `recursive`.
    sftp.remove(&join(&root, b"to-docs"), false).await.unwrap();
    assert!(real.join("docs/a.txt").exists());
    assert!(matches!(
        sftp.remove(&docs, false).await,
        Err(SftpError::Failure(_))
    ));
    std::fs::create_dir(real.join("docs/sub")).unwrap();
    std::fs::write(real.join("docs/sub/b"), b"b").unwrap();
    sftp.remove(&docs, true).await.unwrap();
    assert!(!real.join("docs").exists());

    sftp.close().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(conn.is_closed(), "the last lease closes the connection");
}

#[tokio::test(flavor = "multi_thread")]
async fn transfers_stream_and_never_leave_a_torn_file() {
    let bin = require_sftp_server!();
    let (_keep, real, root) = root();
    let big: Vec<u8> = (0..3 * 1024 * 1024 + 17).map(|i| (i * 31 % 251) as u8).collect();
    std::fs::write(real.join("big.bin"), &big).unwrap();

    let port = start(real.clone(), bin).await;
    let conn = connected(port).await;
    let sftp = conn.open_sftp().await.unwrap();

    // Download with progress.
    let mut out = Vec::new();
    let mut calls = 0;
    let mut last_total = None;
    let n = sftp
        .download(&join(&root, b"big.bin"), &mut out, |_, t| {
            calls += 1;
            last_total = t;
            true
        })
        .await
        .unwrap();
    assert_eq!(n, big.len() as u64);
    assert_eq!(out, big);
    assert!(calls > 1);
    assert_eq!(last_total, Some(big.len() as u64));

    // Cancelled download.
    let mut out = Vec::new();
    let r = sftp
        .download(&join(&root, b"big.bin"), &mut out, |done, _| done < 512 * 1024)
        .await;
    assert_eq!(r, Err(SftpError::Cancelled));

    // Upload a new file.
    let target = join(&root, b"up.bin");
    let mut src = &big[..];
    let n = sftp.upload(&target, &mut src, false, |_| true).await.unwrap();
    assert_eq!(n, big.len() as u64);
    assert_eq!(std::fs::read(real.join("up.bin")).unwrap(), big);

    // Replacing needs consent, keeps the mode, and is all-or-nothing.
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(real.join("up.bin"), std::fs::Permissions::from_mode(0o751)).unwrap();
    let mut src = &b"new"[..];
    assert_eq!(
        sftp.upload(&target, &mut src, false, |_| true).await,
        Err(SftpError::Exists)
    );
    let mut src = &big[..];
    let r = sftp
        .upload(&target, &mut src, true, |done| done < 1024 * 1024)
        .await;
    assert_eq!(r, Err(SftpError::Cancelled));
    assert_eq!(std::fs::read(real.join("up.bin")).unwrap(), big, "untouched after cancel");

    let mut src = &b"replaced"[..];
    sftp.upload(&target, &mut src, true, |_| true).await.unwrap();
    assert_eq!(std::fs::read(real.join("up.bin")).unwrap(), b"replaced");
    let mode = std::fs::metadata(real.join("up.bin")).unwrap().permissions().mode();
    assert_eq!(mode & 0o7777, 0o751);

    // No temp files left behind by the cancelled or finished uploads.
    let leftovers: Vec<_> = std::fs::read_dir(&real)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .filter(|n| n.to_string_lossy().contains(".yutty-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");

    // A local read error aborts and cleans up as well.
    struct Broken;
    impl tokio::io::AsyncRead for Broken {
        fn poll_read(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            _: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Err(std::io::Error::other("unreadable")))
        }
    }
    let r = sftp.upload(&join(&root, b"x"), &mut Broken, false, |_| true).await;
    assert!(matches!(r, Err(SftpError::Local(_))));
    assert!(!real.join("x").exists());
    assert_eq!(std::fs::read_dir(&real).unwrap().count(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shell_and_sftp_share_one_connection() {
    let bin = require_sftp_server!();
    let (_keep, real, root) = root();
    let port = start(real, bin).await;
    let conn = connected(port).await;
    let shell = conn
        .open_shell(&ShellSpec {
            term: "xterm".into(),
            cols: 80,
            rows: 24,
            env: vec![],
        })
        .await
        .unwrap();
    let sftp = shell.connection().open_sftp().await.unwrap();

    // Closing the shell keeps the connection for the file browser.
    shell.close().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!conn.is_closed());
    assert!(sftp.list(&root).await.unwrap().is_empty());

    sftp.close().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(conn.is_closed());
}

#[tokio::test(flavor = "multi_thread")]
async fn dead_connection_fails_fast_without_waiting_for_timeout() {
    let bin = require_sftp_server!();
    let (_keep, real, root) = root();
    let port = start(real, bin).await;
    let conn = connected(port).await;
    let sftp = conn.open_sftp().await.unwrap();

    conn.disconnect().await;
    // Wait briefly for the handle to observe the closed state.
    let mut closed = false;
    for _ in 0..20 {
        if conn.is_closed() {
            closed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(closed);

    let start_at = std::time::Instant::now();
    assert!(matches!(sftp.stat(&root).await, Err(SftpError::Connection(_))));
    assert!(matches!(sftp.list(&root).await, Err(SftpError::Connection(_))));
    assert!(matches!(sftp.exists(&root).await, Err(SftpError::Connection(_))));
    assert!(
        start_at.elapsed() < Duration::from_secs(2),
        "dead channel should fail fast, took {:?}",
        start_at.elapsed()
    );
}
