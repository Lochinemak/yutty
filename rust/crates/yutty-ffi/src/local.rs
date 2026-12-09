//! A shell on the phone itself, in a pseudo-terminal.
//!
//! The child runs as the app's own user with the app's permissions; no root.
//! A reader thread moves PTY output into a channel that
//! [`crate::SshSession::read`] drains like an SSH shell's, and a writer
//! thread keeps `write` from ever blocking the caller.

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, Stdio};
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc as std_mpsc};

use tokio::sync::{Mutex, mpsc};
use yutty_ssh::session::Chunk;

/// What to start.
pub(crate) struct LocalSpec {
    /// The shell binary, e.g. `/system/bin/sh`.
    pub shell: String,
    /// Starting directory, also `$HOME`.
    pub home: String,
    pub cols: u32,
    pub rows: u32,
    pub env: Vec<(String, String)>,
}

pub(crate) struct LocalShell {
    output: Mutex<mpsc::Receiver<Chunk>>,
    input: StdMutex<Option<std_mpsc::Sender<Vec<u8>>>>,
    master: OwnedFd,
    pid: libc::pid_t,
    exited: Arc<AtomicBool>,
}

fn last_error(what: &str) -> std::io::Error {
    let e = std::io::Error::last_os_error();
    std::io::Error::new(e.kind(), format!("{what}: {e}"))
}

fn winsize(cols: u32, rows: u32) -> libc::winsize {
    libc::winsize {
        ws_row: rows.clamp(1, u16::MAX as u32) as u16,
        ws_col: cols.clamp(1, u16::MAX as u32) as u16,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

impl LocalShell {
    pub(crate) fn start(spec: LocalSpec) -> std::io::Result<LocalShell> {
        let (mut master, mut slave) = (-1, -1);
        let mut ws = winsize(spec.cols, spec.rows);
        // The termios and winsize pointers are `*const` on Linux and Android
        // but `*mut` on macOS; a raw `*mut` fits both.
        let ws_ptr: *mut libc::winsize = &raw mut ws;
        // SAFETY: out-pointers to two ints; no name buffer or termios.
        if unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), ws_ptr) } != 0 {
            return Err(last_error("openpty"));
        }
        // SAFETY: openpty just returned these descriptors; we own them now.
        let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        // The child must not inherit the master side.
        // SAFETY: plain fcntl on a descriptor we own.
        unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };

        let stdio = || slave.try_clone().map(Stdio::from);
        let mut cmd = Command::new(&spec.shell);
        cmd.env_clear()
            .env("HOME", &spec.home)
            .env("TERM", "xterm-256color")
            .env("PATH", std::env::var("PATH").unwrap_or_else(|_| "/system/bin:/system/xbin:/product/bin:/vendor/bin".into()))
            .envs(spec.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .current_dir(&spec.home)
            .stdin(stdio()?)
            .stdout(stdio()?)
            .stderr(stdio()?);
        if let Ok(tmp) = std::env::var("TMPDIR") {
            cmd.env("TMPDIR", tmp);
        }
        // SAFETY: only async-signal-safe calls between fork and exec: a new
        // session, then the PTY (already on fd 0) as its controlling terminal.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", spec.shell)))?;
        drop(slave);
        let pid = child.id() as libc::pid_t;
        let exited = Arc::new(AtomicBool::new(false));
        let reaped = exited.clone();

        let (out_tx, out_rx) = mpsc::channel::<Chunk>(64);
        let mut reader = File::from(master.try_clone()?);
        std::thread::Builder::new().name("yutty-pty-read".into()).spawn(move || {
            let mut buf = vec![0u8; 16 * 1024];
            loop {
                match reader.read(&mut buf) {
                    // EIO once the last process holding the slave is gone.
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if out_tx.blocking_send(Chunk::Data(buf[..n].to_vec())).is_err() {
                            return;
                        }
                    }
                }
            }
            // EOF means the shell (and everything on its terminal) is gone:
            // reap it and report how it ended, as an SSH shell does.
            let status = child.wait();
            reaped.store(true, Ordering::SeqCst);
            if let Ok(status) = status {
                let code = status.code().or(status.signal().map(|s| 128 + s)).unwrap_or(0);
                let _ = out_tx.blocking_send(Chunk::Exit(code as u32));
            }
            let _ = out_tx.blocking_send(Chunk::Closed);
        })?;

        let (in_tx, in_rx) = std_mpsc::channel::<Vec<u8>>();
        let mut writer = File::from(master.try_clone()?);
        std::thread::Builder::new().name("yutty-pty-write".into()).spawn(move || {
            for data in in_rx {
                if writer.write_all(&data).is_err() {
                    return;
                }
            }
        })?;

        Ok(LocalShell {
            output: Mutex::new(out_rx),
            input: StdMutex::new(Some(in_tx)),
            master,
            pid,
            exited,
        })
    }

    /// Next output; after the shell exits, its status once, then `Closed`.
    pub(crate) async fn read(&self) -> Chunk {
        self.output.lock().await.recv().await.unwrap_or(Chunk::Closed)
    }

    pub(crate) fn write(&self, data: Vec<u8>) {
        if let Some(tx) = self.input.lock().unwrap().as_ref() {
            let _ = tx.send(data);
        }
    }

    pub(crate) fn resize(&self, cols: u32, rows: u32) {
        let ws = winsize(cols, rows);
        // SAFETY: TIOCSWINSZ with a valid winsize on our master descriptor;
        // the kernel signals the foreground process group.
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ as _, &ws) };
    }

    /// Hangs up on the shell (as closing a terminal window does).
    pub(crate) fn close(&self) {
        self.input.lock().unwrap().take();
        if !self.exited.load(Ordering::SeqCst) {
            // SAFETY: signalling our own child's process group (it called
            // setsid, so its pid is the group id). The reader thread reaps it.
            unsafe { libc::kill(-self.pid, libc::SIGHUP) };
        }
    }
}

impl Drop for LocalShell {
    fn drop(&mut self) {
        self.close();
    }
}

/// `/system/bin/sh` on Android, `/bin/sh` elsewhere (tests).
pub(crate) fn default_shell() -> String {
    ["/system/bin/sh", "/bin/sh"]
        .into_iter()
        .find(|s| std::path::Path::new(s).exists())
        .unwrap_or("sh")
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn collect_until_closed(sh: &LocalShell) -> (String, Option<u32>) {
        let mut out = String::new();
        let mut exit = None;
        let run = async {
            loop {
                match sh.read().await {
                    Chunk::Data(d) => out.push_str(&String::from_utf8_lossy(&d)),
                    Chunk::Exit(c) => exit = Some(c),
                    Chunk::Closed => break,
                }
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(10), run).await.expect("shell did not end");
        (out, exit)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn runs_a_shell_in_a_pty_and_reports_its_exit() {
        let home = std::env::temp_dir();
        let sh = LocalShell::start(LocalSpec {
            shell: default_shell(),
            home: home.to_string_lossy().into(),
            cols: 100,
            rows: 30,
            env: vec![("YUTTY_T".into(), "marker".into())],
        })
        .unwrap();
        // The size reaches the terminal, and stdin is a tty.
        sh.write(b"stty size; test -t 0 && echo TTY; echo $YUTTY_T; exit 3\n".to_vec());
        let (out, exit) = collect_until_closed(&sh).await;
        assert!(out.contains("30 100"), "{out}");
        assert!(out.contains("TTY"), "{out}");
        assert!(out.contains("marker"), "{out}");
        assert_eq!(exit, Some(3));
        // Closed stays closed.
        assert!(matches!(sh.read().await, Chunk::Closed));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn close_hangs_up_on_a_running_shell() {
        let sh = LocalShell::start(LocalSpec {
            shell: default_shell(),
            home: std::env::temp_dir().to_string_lossy().into(),
            cols: 80,
            rows: 24,
            env: Vec::new(),
        })
        .unwrap();
        sh.resize(120, 40);
        sh.close();
        let (_, exit) = collect_until_closed(&sh).await;
        assert!(exit.is_some(), "the shell was reaped");
    }
}
