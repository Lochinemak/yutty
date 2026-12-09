//! The UniFFI surface Kotlin sees.
//!
//! Every async export runs its body on [`runtime`] and awaits the join
//! handle, so the future Kotlin polls never needs a Tokio context of its own.

use std::future::Future;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use tokio::runtime::Runtime;

mod forward;
mod groups;
mod library;
mod local;
mod sftp;
mod ssh;
mod sync;
mod vault;
pub use forward::*;
pub use sftp::*;
pub use ssh::*;
pub use vault::*;

uniffi::setup_scaffolding!();

static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("yutty-rt")
        .enable_all()
        .build()
        .expect("tokio runtime")
});

fn runtime() -> &'static Runtime {
    &RUNTIME
}

async fn on_runtime<F>(fut: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    match runtime().spawn(fut).await {
        Ok(v) => v,
        Err(e) => std::panic::resume_unwind(e.into_panic()),
    }
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum FfiError {
    // Fields must not be called `message`: that clashes with
    // `Throwable.message` in the generated Kotlin.
    #[error("network: {detail}")]
    Network { detail: String },
    #[error("protocol: {detail}")]
    Protocol { detail: String },
    #[error("timed out")]
    Timeout,
    /// The proxy could not be reached, or refused.
    #[error("proxy: {detail}")]
    Proxy { detail: String },
    /// A jump host failed for a reason other than cancel or host key.
    #[error("jump host {host}: {detail}")]
    JumpHost { host: String, detail: String },
    #[error("host key rejected")]
    HostKeyRejected,
    #[error("authentication failed")]
    AuthFailed,
    #[error("cancelled")]
    Cancelled,
    /// A remote file or folder does not exist.
    #[error("not found")]
    NotFound,
    #[error("permission denied")]
    PermissionDenied,
    /// The destination name is taken and replacing it was not requested.
    #[error("already exists")]
    Exists,
    /// The remote side refused; `detail` is the server's message.
    #[error("remote: {detail}")]
    Remote { detail: String },
    #[error("private key: {detail}")]
    Key { detail: String },
    #[error("storage: {detail}")]
    Io { detail: String },
    /// The local vault refused the operation (invalid edit, damaged replica).
    #[error("vault: {detail}")]
    Vault { detail: String },
    /// Sync could not finish. `reason` is one of `config`, `credentials`,
    /// `network`, `password`, `invalid`, `lineage`, `rollback`.
    #[error("sync ({reason}): {detail}")]
    Sync { reason: String, detail: String },
}

impl From<yutty_ssh::session::SshError> for FfiError {
    fn from(e: yutty_ssh::session::SshError) -> Self {
        use yutty_ssh::session::SshError as E;
        match e {
            E::Connect(d) => FfiError::Network { detail: d },
            E::Proxy(d) => FfiError::Proxy { detail: d },
            E::Hop { host, source, .. } => match *source {
                // The user's own answers keep their meaning.
                E::Cancelled => FfiError::Cancelled,
                E::HostKeyRejected => FfiError::HostKeyRejected,
                E::Proxy(d) => FfiError::Proxy { detail: d },
                other => FfiError::JumpHost { host, detail: other.to_string() },
            },
            E::Timeout => FfiError::Timeout,
            E::HostKeyRejected => FfiError::HostKeyRejected,
            E::AuthFailed => FfiError::AuthFailed,
            E::Cancelled => FfiError::Cancelled,
            E::Key(d) => FfiError::Key { detail: d },
            E::Protocol(d) => FfiError::Protocol { detail: d },
        }
    }
}

impl From<yutty_ssh::ProbeError> for FfiError {
    fn from(e: yutty_ssh::ProbeError) -> Self {
        match e {
            yutty_ssh::ProbeError::Timeout => FfiError::Timeout,
            yutty_ssh::ProbeError::Network(m) => FfiError::Network { detail: m },
            other => FfiError::Protocol {
                detail: other.to_string(),
            },
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct HostKeyInfo {
    pub algorithm: String,
    pub fingerprint_sha256: String,
}

/// Version string of the native core, for the about screen and smoke tests.
#[uniffi::export]
pub fn core_version() -> String {
    format!("yutty-core {}", env!("CARGO_PKG_VERSION"))
}

/// M0 spike: proves `suspend` exports work and run on the Tokio runtime.
#[uniffi::export]
pub async fn delayed_echo(delay_ms: u64, text: String) -> String {
    on_runtime(async move {
        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        text
    })
    .await
}

/// M0 spike: a Kotlin-implemented async trait called from a Tokio worker.
#[uniffi::export(with_foreign)]
#[async_trait::async_trait]
pub trait ProgressListener: Send + Sync {
    /// Return `false` to stop early.
    async fn on_progress(&self, step: u32) -> bool;
}

/// Calls `listener` once per step from a Tokio worker thread and returns how
/// many steps it got through.
#[uniffi::export]
pub async fn run_with_listener(steps: u32, listener: Arc<dyn ProgressListener>) -> u32 {
    on_runtime(async move {
        let mut done = 0;
        for step in 1..=steps {
            if !listener.on_progress(step).await {
                break;
            }
            done = step;
        }
        done
    })
    .await
}

/// Runs the SSH handshake against `host:port` and returns the server's host
/// key without authenticating.
#[uniffi::export]
pub async fn probe_host_key(host: String, port: u16) -> Result<HostKeyInfo, FfiError> {
    on_runtime(async move {
        let info = yutty_ssh::probe_host_key(&host, port, Duration::from_secs(10)).await?;
        Ok(HostKeyInfo {
            algorithm: info.algorithm,
            fingerprint_sha256: info.fingerprint_sha256,
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echo_runs_without_an_ambient_runtime() {
        let out = futures_lite_block_on(delayed_echo(5, "hi".into()));
        assert_eq!(out, "hi");
    }

    struct Counter;
    #[async_trait::async_trait]
    impl ProgressListener for Counter {
        async fn on_progress(&self, step: u32) -> bool {
            step < 3
        }
    }

    #[test]
    fn listener_can_stop_early() {
        let done = futures_lite_block_on(run_with_listener(10, Arc::new(Counter)));
        assert_eq!(done, 2);
    }

    /// Polls a future on the current thread with no Tokio context, the way
    /// UniFFI's foreign executor does.
    fn futures_lite_block_on<F: Future>(fut: F) -> F::Output {
        use std::pin::pin;
        use std::sync::mpsc;
        use std::task::{Context, Poll, Wake, Waker};

        struct Signal(mpsc::SyncSender<()>);
        impl Wake for Signal {
            fn wake(self: Arc<Self>) {
                let _ = self.0.try_send(());
            }
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let waker = Waker::from(Arc::new(Signal(tx)));
        let mut cx = Context::from_waker(&waker);
        let mut fut = pin!(fut);
        loop {
            if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
                return v;
            }
            let _ = rx.recv();
        }
    }
}
