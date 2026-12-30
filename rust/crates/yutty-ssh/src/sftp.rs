//! SFTP on an authenticated [`Connection`].
//!
//! Paths are raw bytes: servers are not obliged to use UTF-8, and a name
//! that is not valid UTF-8 must still round-trip so the user can open,
//! rename or delete it.
//!
//! Uploads never write into the destination directly. They go to a hidden
//! temporary file next to it, which replaces the destination only once every
//! byte has been acknowledged. A failed or cancelled upload therefore leaves
//! an existing remote file exactly as it was.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use russh::ChannelMsg;
use russh_sftp::client::error::Error as RawError;
use russh_sftp::client::{Config, SftpSession};
use russh_sftp::protocol::{FileAttributes, FileType, OpenFlags, StatusCode};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::task::JoinSet;

use crate::session::{Connection, Lease, SshError};

/// Bytes moved per read or write call during a transfer. SFTP pipelines
/// requests underneath, so this only sets how often progress is reported.
const TRANSFER_CHUNK: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The last path component, as the server sent it.
    pub name: Vec<u8>,
    pub kind: EntryKind,
    /// For a symlink: whether it points at a directory. Dangling links and
    /// links the user may not follow count as files.
    pub link_to_dir: bool,
    pub size: Option<u64>,
    /// Seconds since the Unix epoch.
    pub mtime: Option<u32>,
    /// Full `st_mode`, file type bits included.
    pub permissions: Option<u32>,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Dir || self.link_to_dir
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SftpError {
    #[error("no such file")]
    NotFound,
    #[error("permission denied")]
    PermissionDenied,
    /// The destination exists and the caller did not ask to replace it.
    #[error("already exists")]
    Exists,
    #[error("cancelled")]
    Cancelled,
    #[error("not supported by the server")]
    Unsupported,
    #[error("timed out")]
    Timeout,
    /// The SSH connection or the SFTP channel is gone.
    #[error("connection lost: {0}")]
    Connection(String),
    /// Reading or writing the local side of a transfer failed.
    #[error("local file: {0}")]
    Local(String),
    /// The server refused the request; the text is the server's.
    #[error("{0}")]
    Failure(String),
}

impl From<RawError> for SftpError {
    fn from(e: RawError) -> Self {
        match e {
            RawError::Status(s) => match s.status_code {
                StatusCode::NoSuchFile => SftpError::NotFound,
                StatusCode::PermissionDenied => SftpError::PermissionDenied,
                StatusCode::OpUnsupported => SftpError::Unsupported,
                StatusCode::NoConnection | StatusCode::ConnectionLost => {
                    SftpError::Connection(s.error_message)
                }
                _ if s.error_message.is_empty() => SftpError::Failure(s.status_code.to_string()),
                _ => SftpError::Failure(s.error_message),
            },
            RawError::Timeout => SftpError::Timeout,
            RawError::IO(m) => SftpError::Connection(m),
            other => SftpError::Failure(other.to_string()),
        }
    }
}

/// Errors from `File`'s tokio I/O impls carry the SFTP error inside.
fn remote_io(e: std::io::Error) -> SftpError {
    if e.kind() == std::io::ErrorKind::TimedOut {
        return SftpError::Timeout;
    }
    match e.get_ref().and_then(|inner| inner.downcast_ref::<RawError>()) {
        Some(raw) => raw.clone().into(),
        None => SftpError::Failure(e.to_string()),
    }
}

fn local_io(e: std::io::Error) -> SftpError {
    SftpError::Local(e.to_string())
}

impl Connection {
    /// Opens the `sftp` subsystem on a new channel of this connection.
    pub async fn open_sftp(&self) -> Result<Sftp, SshError> {
        let lease = self.lease();
        let mut channel = self.handle().channel_open_session().await?;
        channel.request_subsystem(true, "sftp").await?;
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => break,
                Some(ChannelMsg::Failure) => {
                    return Err(SshError::Protocol("the server has no SFTP subsystem".into()));
                }
                Some(ChannelMsg::Close) | Some(ChannelMsg::Eof) | None => {
                    return Err(SshError::Protocol("the SFTP channel closed".into()));
                }
                Some(_) => {}
            }
        }
        let config = Config {
            // 32 requests in flight keeps a 4 MiB window busy on slow links.
            max_concurrent_reads: 32,
            max_concurrent_writes: 32,
            max_write_packet_len: 64 * 1024,
            request_timeout_secs: 30,
            ..Config::default()
        };
        let session = SftpSession::new_with_config(channel.into_stream(), config)
            .await
            .map_err(|e| SshError::Protocol(format!("SFTP: {e}")))?;
        Ok(Sftp {
            session: Arc::new(session),
            lease,
        })
    }
}

pub struct Sftp {
    session: Arc<SftpSession>,
    lease: Lease,
}

impl Sftp {
    fn ensure_alive(&self) -> Result<(), SftpError> {
        if self.lease.connection().is_closed() {
            return Err(SftpError::Connection("connection closed".into()));
        }
        Ok(())
    }

    fn map_err(&self, e: SftpError) -> SftpError {
        if matches!(e, SftpError::Timeout) && self.lease.connection().is_closed() {
            SftpError::Connection("connection closed".into())
        } else {
            e
        }
    }

    /// The directory the server starts in, normally the user's home.
    pub async fn home(&self) -> Result<Vec<u8>, SftpError> {
        self.ensure_alive()?;
        self.session
            .canonicalize(".")
            .await
            .map(|p| p.into_bytes())
            .map_err(|e| self.map_err(e.into()))
    }

    /// Resolves `..`, `.` and symlinks into an absolute path.
    pub async fn canonicalize(&self, path: &[u8]) -> Result<Vec<u8>, SftpError> {
        self.ensure_alive()?;
        self.session
            .canonicalize(path)
            .await
            .map(|p| p.into_bytes())
            .map_err(|e| self.map_err(e.into()))
    }

    /// Lists a directory, without `.` and `..`, in the server's order.
    pub async fn list(&self, dir: &[u8]) -> Result<Vec<Entry>, SftpError> {
        self.ensure_alive()?;
        let mut entries = Vec::new();
        let mut links = JoinSet::new();
        let read = self
            .session
            .read_dir(dir)
            .await
            .map_err(|e| self.map_err(e.into()))?;
        for e in read {
            let entry = entry(e.file_name().into_bytes(), &e.metadata());
            if entry.kind == EntryKind::Symlink && !self.lease.connection().is_closed() {
                // Requests are pipelined on the channel, so resolving every
                // link at once costs about one round trip.
                let session = self.session.clone();
                let conn = self.lease.connection().clone();
                let index = entries.len();
                let path = e.path();
                links.spawn(async move {
                    if conn.is_closed() {
                        return (index, false);
                    }
                    let to_dir = session
                        .metadata(path)
                        .await
                        .is_ok_and(|m| m.file_type().is_dir());
                    (index, to_dir)
                });
            }
            entries.push(entry);
        }
        while let Some(done) = links.join_next().await {
            if let Ok((index, to_dir)) = done {
                entries[index].link_to_dir = to_dir;
            }
        }
        Ok(entries)
    }

    /// `lstat` of one path; symlinks are reported as such and resolved.
    pub async fn stat(&self, path: &[u8]) -> Result<Entry, SftpError> {
        self.ensure_alive()?;
        let meta = self
            .session
            .symlink_metadata(path)
            .await
            .map_err(|e| self.map_err(e.into()))?;
        let mut e = entry(base_name(path).to_vec(), &meta);
        if e.kind == EntryKind::Symlink && !self.lease.connection().is_closed() {
            e.link_to_dir = self
                .session
                .metadata(path)
                .await
                .is_ok_and(|m| m.file_type().is_dir());
        }
        Ok(e)
    }

    pub async fn exists(&self, path: &[u8]) -> Result<bool, SftpError> {
        self.ensure_alive()?;
        match self.session.symlink_metadata(path).await {
            Ok(_) => Ok(true),
            Err(e) => match self.map_err(SftpError::from(e)) {
                SftpError::NotFound => Ok(false),
                other => Err(other),
            },
        }
    }

    pub async fn mkdir(&self, path: &[u8]) -> Result<(), SftpError> {
        if self.exists(path).await? {
            return Err(SftpError::Exists);
        }
        self.session
            .create_dir(path)
            .await
            .map_err(|e| self.map_err(e.into()))
    }

    /// Renames without replacing: fails with [`SftpError::Exists`] when
    /// `to` is taken.
    pub async fn rename(&self, from: &[u8], to: &[u8]) -> Result<(), SftpError> {
        if self.exists(to).await? {
            return Err(SftpError::Exists);
        }
        self.session
            .rename(from, to)
            .await
            .map_err(|e| self.map_err(e.into()))
    }

    /// Removes a file, a symlink (never what it points at) or a directory.
    /// A non-empty directory needs `recursive`; its contents are removed
    /// depth-first without following symlinks.
    pub async fn remove(&self, path: &[u8], recursive: bool) -> Result<(), SftpError> {
        self.ensure_alive()?;
        let meta = self
            .session
            .symlink_metadata(path)
            .await
            .map_err(|e| self.map_err(e.into()))?;
        if !meta.file_type().is_dir() {
            return self
                .session
                .remove_file(path)
                .await
                .map_err(|e| self.map_err(e.into()));
        }
        if !recursive {
            return self
                .session
                .remove_dir(path)
                .await
                .map_err(|e| self.map_err(e.into()));
        }
        // (path, children already queued)
        let mut stack = vec![(path.to_vec(), false)];
        while let Some((dir, expanded)) = stack.pop() {
            self.ensure_alive()?;
            if expanded {
                self.session
                    .remove_dir(dir)
                    .await
                    .map_err(|e| self.map_err(e.into()))?;
                continue;
            }
            stack.push((dir.clone(), true));
            for e in self
                .session
                .read_dir(dir.as_slice())
                .await
                .map_err(|e| self.map_err(e.into()))?
            {
                let child = e.path().into_bytes();
                if e.file_type().is_dir() {
                    stack.push((child, false));
                } else {
                    self.session
                        .remove_file(child)
                        .await
                        .map_err(|e| self.map_err(e.into()))?;
                }
            }
        }
        Ok(())
    }

    /// Streams a remote file into `out`. `progress(done, total)` is called
    /// after every chunk; returning `false` cancels. `total` is the size the
    /// server reported when the file was opened, if any.
    pub async fn download<W, P>(
        &self,
        path: &[u8],
        out: &mut W,
        mut progress: P,
    ) -> Result<u64, SftpError>
    where
        W: AsyncWrite + Unpin,
        P: FnMut(u64, Option<u64>) -> bool,
    {
        self.ensure_alive()?;
        let mut file = self
            .session
            .open(path)
            .await
            .map_err(|e| self.map_err(e.into()))?;
        let meta = file
            .metadata()
            .await
            .map_err(|e| self.map_err(e.into()))?;
        if meta.file_type().is_dir() {
            return Err(SftpError::Failure("is a directory".into()));
        }
        let total = meta.size;
        let mut buf = vec![0u8; TRANSFER_CHUNK];
        let mut done = 0u64;
        loop {
            let n = file
                .read(&mut buf)
                .await
                .map_err(|e| self.map_err(remote_io(e)))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).await.map_err(local_io)?;
            done += n as u64;
            if !progress(done, total) {
                return Err(SftpError::Cancelled);
            }
        }
        out.flush().await.map_err(local_io)?;
        Ok(done)
    }

    /// Streams `input` to `path`. An existing file is only replaced when
    /// `replace` is set, keeps its permission bits (and best-effort owner/group),
    /// and stays untouched if the upload fails or is cancelled. `progress(done)`
    /// is called after every chunk; returning `false` cancels.
    pub async fn upload<R, P>(
        &self,
        path: &[u8],
        input: &mut R,
        replace: bool,
        mut progress: P,
    ) -> Result<u64, SftpError>
    where
        R: AsyncRead + Unpin,
        P: FnMut(u64) -> bool,
    {
        self.ensure_alive()?;
        let existing = match self.session.metadata(path).await {
            Ok(m) => Some(m),
            Err(e) => match self.map_err(SftpError::from(e)) {
                SftpError::NotFound => None,
                other => return Err(other),
            },
        };
        if let Some(m) = &existing {
            if m.file_type().is_dir() {
                return Err(SftpError::Failure("a folder with that name exists".into()));
            }
            if !replace {
                return Err(SftpError::Exists);
            }
        }

        let tmp = temp_path(path);
        let result = async {
            let mut attrs = FileAttributes::empty();
            // Keep the permission bits of the file being replaced; a new
            // file gets the server's defaults.
            attrs.permissions = existing.as_ref().and_then(|m| m.permissions).map(|p| p & 0o7777);
            let mut file = self
                .session
                .open_with_flags_and_attributes(
                    tmp.as_slice(),
                    OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
                    attrs,
                )
                .await
                .map_err(|e| self.map_err(e.into()))?;
            let mut buf = vec![0u8; TRANSFER_CHUNK];
            let mut done = 0u64;
            loop {
                let n = input.read(&mut buf).await.map_err(local_io)?;
                if n == 0 {
                    break;
                }
                file.write_all(&buf[..n])
                    .await
                    .map_err(|e| self.map_err(remote_io(e)))?;
                done += n as u64;
                if !progress(done) {
                    return Err(SftpError::Cancelled);
                }
            }
            // Waits for every write to be acknowledged, then closes.
            file.shutdown()
                .await
                .map_err(|e| self.map_err(remote_io(e)))?;
            // Preserve owner/group when replacing an existing file (best-effort:
            // non-root accounts cannot chown to another uid).
            if let Some(m) = &existing
                && (m.uid.is_some() || m.gid.is_some())
            {
                let mut owner = FileAttributes::empty();
                owner.uid = m.uid;
                owner.gid = m.gid;
                let _ = self.session.set_metadata(tmp.as_slice(), owner).await;
            }
            self.replace_with(&tmp, path, existing.is_some()).await?;
            Ok(done)
        }
        .await;
        if result.is_err() && !self.lease.connection().is_closed() {
            let _ = self.session.remove_file(tmp.as_slice()).await;
        }
        result
    }

    async fn replace_with(&self, tmp: &[u8], path: &[u8], exists: bool) -> Result<(), SftpError> {
        if self.session.posix_rename(tmp, path).await? {
            return Ok(());
        }
        // Without posix-rename, SFTP v3 rename refuses an existing target.
        if exists {
            self.session.remove_file(path).await?;
        }
        Ok(self.session.rename(tmp, path).await?)
    }

    /// Closes the SFTP channel, and the connection when nothing else uses it.
    pub async fn close(&self) {
        let _ = self.session.close().await;
        self.lease.release().await;
    }

    pub fn connection(&self) -> &Connection {
        self.lease.connection()
    }
}

fn entry(name: Vec<u8>, meta: &FileAttributes) -> Entry {
    let kind = match meta.file_type() {
        FileType::Dir => EntryKind::Dir,
        FileType::File => EntryKind::File,
        FileType::Symlink => EntryKind::Symlink,
        FileType::Other => EntryKind::Other,
    };
    Entry {
        name,
        kind,
        link_to_dir: false,
        size: meta.size,
        mtime: meta.mtime,
        permissions: meta.permissions,
    }
}

/// The last component of a `/`-separated path.
pub fn base_name(path: &[u8]) -> &[u8] {
    let trimmed = match path {
        [rest @ .., b'/'] if !rest.is_empty() => rest,
        p => p,
    };
    match trimmed.iter().rposition(|&b| b == b'/') {
        Some(i) if i + 1 < trimmed.len() => &trimmed[i + 1..],
        Some(_) => trimmed,
        None => trimmed,
    }
}

/// `dir/.name.yutty-<unique>` next to `path`.
fn temp_path(path: &[u8]) -> Vec<u8> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let unique = nanos ^ COUNTER.fetch_add(1, Ordering::Relaxed).rotate_left(48);
    let name = base_name(path);
    let dir = &path[..path.len() - name.len()];
    let mut tmp = dir.to_vec();
    tmp.push(b'.');
    tmp.extend_from_slice(name);
    tmp.extend_from_slice(format!(".yutty-{unique:016x}").as_bytes());
    tmp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_names() {
        assert_eq!(base_name(b"/a/b/c"), b"c");
        assert_eq!(base_name(b"/a/b/"), b"b");
        assert_eq!(base_name(b"c"), b"c");
        assert_eq!(base_name(b"/"), b"/");
        assert_eq!(base_name(b"/x\xff"), b"x\xff");
    }

    #[test]
    fn temp_files_sit_next_to_the_target_and_are_hidden() {
        let t = temp_path(b"/srv/www/index.html");
        assert!(t.starts_with(b"/srv/www/.index.html.yutty-"));
        assert_ne!(temp_path(b"a"), temp_path(b"a"));
        assert!(temp_path(b"a").starts_with(b".a.yutty-"));
    }
}
