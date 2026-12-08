use std::sync::Arc;
use std::time::Duration;

use russh::client;
use russh::keys::{HashAlg, PublicKeyOrCertificate};
use tokio::sync::oneshot;

/// What the server presented during key exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKeyInfo {
    /// The key algorithm, e.g. `ssh-ed25519`.
    pub algorithm: String,
    /// OpenSSH-style fingerprint, e.g. `SHA256:abc…`.
    pub fingerprint_sha256: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    #[error("could not reach {0}")]
    Network(String),
    #[error("the server did not present a host key")]
    NoHostKey,
    #[error("timed out")]
    Timeout,
}

/// Opens a TCP connection, runs the SSH handshake up to host-key
/// verification, records the server's key and then hangs up. No
/// authentication is attempted.
pub async fn probe_host_key(
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<HostKeyInfo, ProbeError> {
    let (tx, rx) = oneshot::channel();
    let handler = Recorder { tx: Some(tx) };
    let config = Arc::new(client::Config::default());

    let target = format!("{host}:{port}");
    let connect = client::connect(config, target.clone(), handler);
    // Rejecting the key aborts the handshake, so the connect result is an
    // error even on success; what matters is whether the key was captured.
    if tokio::time::timeout(timeout, connect).await.is_err() {
        return Err(ProbeError::Timeout);
    }
    match rx.await {
        Ok(info) => Ok(info),
        Err(_) => Err(ProbeError::Network(target)),
    }
}

struct Recorder {
    tx: Option<oneshot::Sender<HostKeyInfo>>,
}

impl client::Handler for Recorder {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let (algorithm, fingerprint) = match server_public_key {
            PublicKeyOrCertificate::PublicKey { key, .. } => {
                (key.algorithm(), key.fingerprint(HashAlg::Sha256))
            }
            PublicKeyOrCertificate::Certificate(cert) => {
                let key = cert.public_key();
                (key.algorithm(), key.fingerprint(HashAlg::Sha256))
            }
        };
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(HostKeyInfo {
                algorithm: algorithm.to_string(),
                fingerprint_sha256: fingerprint.to_string(),
            });
        }
        Ok(false)
    }
}
