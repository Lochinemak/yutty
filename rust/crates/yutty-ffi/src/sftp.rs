//! SFTP for Kotlin.
//!
//! Remote paths cross the boundary as raw bytes (Kotlin `ByteArray`) so a
//! name that is not UTF-8 can still be opened, renamed or deleted; each
//! entry also carries a lossy `name` for display.
//!
//! Local files are passed as file descriptors that Kotlin detached from a
//! `ParcelFileDescriptor` (what the system file picker hands out). Rust
//! takes ownership and closes them, so bytes never cross the FFI one chunk
//! at a time.

use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::Arc;
use std::time::{Duration, Instant};

use yutty_ssh::sftp::{self, Entry, Sftp, SftpError};

use crate::{FfiError, on_runtime};

/// Progress callbacks are throttled to about this rate.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RemoteKind {
    File,
    Dir,
    Symlink,
    Other,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct RemoteEntry {
    /// For display; invalid UTF-8 is replaced with U+FFFD.
    pub name: String,
    /// The name exactly as the server sent it.
    pub raw_name: Vec<u8>,
    pub kind: RemoteKind,
    /// A directory, or a symlink that leads to one.
    pub is_dir: bool,
    pub size: Option<u64>,
    /// Seconds since the Unix epoch.
    pub mtime: Option<u64>,
    /// Full `st_mode`, file type bits included.
    pub permissions: Option<u32>,
}

impl From<Entry> for RemoteEntry {
    fn from(e: Entry) -> Self {
        RemoteEntry {
            name: String::from_utf8_lossy(&e.name).into_owned(),
            is_dir: e.is_dir(),
            kind: match e.kind {
                sftp::EntryKind::File => RemoteKind::File,
                sftp::EntryKind::Dir => RemoteKind::Dir,
                sftp::EntryKind::Symlink => RemoteKind::Symlink,
                sftp::EntryKind::Other => RemoteKind::Other,
            },
            raw_name: e.name,
            size: e.size,
            mtime: e.mtime.map(u64::from),
            permissions: e.permissions,
        }
    }
}

/// Implemented in Kotlin. Called from a background thread.
#[uniffi::export(with_foreign)]
pub trait TransferListener: Send + Sync {
    /// Return `false` to cancel. `total` is unknown for some sources.
    fn on_progress(&self, done: u64, total: Option<u64>) -> bool;
}

impl From<SftpError> for FfiError {
    fn from(e: SftpError) -> Self {
        match e {
            SftpError::NotFound => FfiError::NotFound,
            SftpError::PermissionDenied => FfiError::PermissionDenied,
            SftpError::Exists => FfiError::Exists,
            SftpError::Cancelled => FfiError::Cancelled,
            SftpError::Timeout => FfiError::Timeout,
            SftpError::Unsupported => FfiError::Remote {
                detail: "not supported by the server".into(),
            },
            SftpError::Connection(d) => FfiError::Network { detail: d },
            SftpError::Local(d) => FfiError::Io { detail: d },
            SftpError::Failure(d) => FfiError::Remote { detail: d },
        }
    }
}

#[derive(uniffi::Object)]
pub struct SftpSession {
    sftp: Arc<Sftp>,
}

impl SftpSession {
    pub(crate) fn new(sftp: Sftp) -> Arc<Self> {
        Arc::new(SftpSession {
            sftp: Arc::new(sftp),
        })
    }
}

/// Calls the listener at most every [`PROGRESS_EVERY`], plus once at the
/// end, and remembers a cancel in between.
struct Throttle {
    listener: Arc<dyn TransferListener>,
    last: Option<Instant>,
}

impl Throttle {
    fn new(listener: Arc<dyn TransferListener>) -> Self {
        Throttle {
            listener,
            last: None,
        }
    }

    fn tick(&mut self, done: u64, total: Option<u64>) -> bool {
        let finished = total == Some(done);
        if !finished && self.last.is_some_and(|t| t.elapsed() < PROGRESS_EVERY) {
            return true;
        }
        self.last = Some(Instant::now());
        self.listener.on_progress(done, total)
    }
}

/// Takes ownership of a descriptor Kotlin detached.
fn owned_file(fd: i32) -> Result<tokio::fs::File, FfiError> {
    if fd < 0 {
        return Err(FfiError::Io {
            detail: "invalid file descriptor".into(),
        });
    }
    // SAFETY: Kotlin detached this descriptor from its ParcelFileDescriptor
    // and hands it over; nothing else closes it.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    Ok(tokio::fs::File::from_std(std::fs::File::from(owned)))
}

#[uniffi::export]
impl SftpSession {
    /// The directory the server starts in, normally the user's home.
    pub async fn home(self: Arc<Self>) -> Result<Vec<u8>, FfiError> {
        let s = self.sftp.clone();
        Ok(on_runtime(async move { s.home().await }).await?)
    }

    /// An absolute path with `.`, `..` and symlinks resolved.
    pub async fn canonicalize(self: Arc<Self>, path: Vec<u8>) -> Result<Vec<u8>, FfiError> {
        let s = self.sftp.clone();
        Ok(on_runtime(async move { s.canonicalize(&path).await }).await?)
    }

    pub async fn list(self: Arc<Self>, dir: Vec<u8>) -> Result<Vec<RemoteEntry>, FfiError> {
        let s = self.sftp.clone();
        let entries = on_runtime(async move { s.list(&dir).await }).await?;
        Ok(entries.into_iter().map(RemoteEntry::from).collect())
    }

    pub async fn stat(self: Arc<Self>, path: Vec<u8>) -> Result<RemoteEntry, FfiError> {
        let s = self.sftp.clone();
        Ok(on_runtime(async move { s.stat(&path).await }).await?.into())
    }

    pub async fn exists(self: Arc<Self>, path: Vec<u8>) -> Result<bool, FfiError> {
        let s = self.sftp.clone();
        Ok(on_runtime(async move { s.exists(&path).await }).await?)
    }

    /// Fails with `Exists` when the name is taken.
    pub async fn mkdir(self: Arc<Self>, path: Vec<u8>) -> Result<(), FfiError> {
        let s = self.sftp.clone();
        Ok(on_runtime(async move { s.mkdir(&path).await }).await?)
    }

    /// Never replaces: fails with `Exists` when `to` is taken.
    pub async fn rename(self: Arc<Self>, from: Vec<u8>, to: Vec<u8>) -> Result<(), FfiError> {
        let s = self.sftp.clone();
        Ok(on_runtime(async move { s.rename(&from, &to).await }).await?)
    }

    /// Symlinks are removed, never followed. A non-empty folder needs
    /// `recursive`.
    pub async fn remove(self: Arc<Self>, path: Vec<u8>, recursive: bool) -> Result<(), FfiError> {
        let s = self.sftp.clone();
        Ok(on_runtime(async move { s.remove(&path, recursive).await }).await?)
    }

    /// Streams `path` into the descriptor `fd`, which this call owns and
    /// closes. Returns the byte count. On failure the destination holds a
    /// partial copy: the caller deletes it.
    pub async fn download(
        self: Arc<Self>,
        path: Vec<u8>,
        fd: i32,
        listener: Arc<dyn TransferListener>,
    ) -> Result<u64, FfiError> {
        let mut out = owned_file(fd)?;
        let s = self.sftp.clone();
        on_runtime(async move {
            let mut throttle = Throttle::new(listener);
            let n = s
                .download(&path, &mut out, |done, total| throttle.tick(done, total))
                .await?;
            throttle.listener.on_progress(n, Some(n));
            Ok(n)
        })
        .await
    }

    /// Streams the descriptor `fd` (owned and closed by this call) to
    /// `path`. An existing file is replaced only with `replace`, and only
    /// once the whole upload has landed; until then it stays as it was.
    /// `size` is the source length when known, for progress.
    pub async fn upload(
        self: Arc<Self>,
        path: Vec<u8>,
        fd: i32,
        size: Option<u64>,
        replace: bool,
        listener: Arc<dyn TransferListener>,
    ) -> Result<u64, FfiError> {
        let mut input = owned_file(fd)?;
        let s = self.sftp.clone();
        on_runtime(async move {
            let mut throttle = Throttle::new(listener);
            let n = s
                .upload(&path, &mut input, replace, |done| throttle.tick(done, size))
                .await?;
            throttle.listener.on_progress(n, Some(n));
            Ok(n)
        })
        .await
    }

    pub fn is_connected(&self) -> bool {
        !self.sftp.connection().is_closed()
    }

    /// Closes the SFTP channel; the connection too, unless a terminal
    /// still uses it. (Not named `close`: that clashes with `AutoCloseable`.)
    pub async fn disconnect(self: Arc<Self>) {
        let s = self.sftp.clone();
        on_runtime(async move { s.close().await }).await;
    }
}
