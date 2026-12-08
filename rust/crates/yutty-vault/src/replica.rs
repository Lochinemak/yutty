//! The device's own copy of the vault, as stored on disk: the CRDT state
//! plus the device identity, sealed with a random data key (the app keeps
//! that key wrapped by the Android Keystore).
//!
//! Layout: `"YTV1"` ‖ 12-byte nonce ‖ AES-256-GCM(ciphertext ‖ tag), with the
//! magic as associated data. The plaintext is our own JSON, not the shared
//! sync format.

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use serde_json::{Map, Value, json};
use zeroize::Zeroizing;

use crate::crdt::{self, CrdtError, State};

const MAGIC: &[u8; 4] = b"YTV1";
const NONCE_LEN: usize = 12;
const FORMAT: u64 = 1;

#[derive(Debug, thiserror::Error)]
pub enum ReplicaError {
    #[error("data key must be 32 bytes")]
    BadKey,
    #[error("not a Yutty replica file")]
    NotAReplica,
    #[error("replica cannot be decrypted (wrong key or damaged file)")]
    Authentication,
    #[error("replica format {0} is newer than this app")]
    TooNew(u64),
    #[error("replica is malformed: {0}")]
    Malformed(String),
    #[error(transparent)]
    State(#[from] CrdtError),
}

#[derive(Debug, Clone)]
pub struct Replica {
    /// The CRDT device ID this installation writes under. Fresh per install.
    pub device_id: String,
    /// Matches the app's no-backup install marker; a mismatch means the file
    /// was restored or copied and the device ID must change.
    pub install_id: String,
    pub state: State,
    /// Device-local data that never enters the shared state
    /// (`lastConnectedAt` and the like).
    pub local: Map<String, Value>,
}

impl Replica {
    pub fn new(install_id: &str) -> Self {
        Replica { device_id: new_device_id(), install_id: install_id.into(), state: State::default(), local: Map::new() }
    }

    /// Opens a sealed replica. If it was written by another installation,
    /// the device ID is rotated so no dot is ever issued twice.
    pub fn open(bytes: &[u8], key: &[u8], install_id: &str) -> Result<(Self, bool), ReplicaError> {
        let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| ReplicaError::BadKey)?;
        let rest = bytes.strip_prefix(MAGIC.as_slice()).ok_or(ReplicaError::NotAReplica)?;
        if rest.len() < NONCE_LEN + 16 {
            return Err(ReplicaError::NotAReplica);
        }
        let (nonce, ct) = rest.split_at(NONCE_LEN);
        let nonce = Nonce::try_from(nonce).map_err(|_| ReplicaError::NotAReplica)?;
        let plain = Zeroizing::new(
            cipher.decrypt(&nonce, Payload { msg: ct, aad: MAGIC }).map_err(|_| ReplicaError::Authentication)?,
        );
        let v: Value = serde_json::from_slice(&plain).map_err(|e| ReplicaError::Malformed(e.to_string()))?;
        let format = v.get("format").and_then(Value::as_u64).unwrap_or(0);
        if format > FORMAT {
            return Err(ReplicaError::TooNew(format));
        }
        let text = |k: &str| v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(String::from);
        let device_id = text("deviceId").ok_or_else(|| ReplicaError::Malformed("deviceId".into()))?;
        let stored_install = text("installId").unwrap_or_default();
        let state = crdt::read_local_state(v.get("state").unwrap_or(&Value::Null))?;
        let local = v.get("local").and_then(Value::as_object).cloned().unwrap_or_default();
        let mut r = Replica { device_id, install_id: stored_install, state, local };
        let rotated = r.install_id != install_id;
        if rotated {
            r.device_id = new_device_id();
            r.install_id = install_id.into();
        }
        Ok((r, rotated))
    }

    pub fn seal(&self, key: &[u8]) -> Result<Vec<u8>, ReplicaError> {
        let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| ReplicaError::BadKey)?;
        let plain = Zeroizing::new(
            serde_json::to_vec(&json!({
                "format": FORMAT,
                "deviceId": self.device_id,
                "installId": self.install_id,
                "state": crdt::state_to_local_json(&self.state),
                "local": self.local,
            }))
            .map_err(|e| ReplicaError::Malformed(e.to_string()))?,
        );
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).expect("OS randomness");
        let ct = cipher
            .encrypt(&Nonce::from(nonce), Payload { msg: &plain, aad: MAGIC })
            .map_err(|_| ReplicaError::Authentication)?;
        let mut out = Vec::with_capacity(MAGIC.len() + NONCE_LEN + ct.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        Ok(out)
    }
}

/// A random (version 4) UUID, lowercase and hyphenated like the desktop's.
pub fn new_device_id() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS randomness");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crdt::{Mutation, apply_batch};

    #[test]
    fn seal_open_round_trip_and_restore_rotation() {
        let key = [7u8; 32];
        let mut r = Replica::new("install-1");
        r.state = apply_batch(&r.state, &r.device_id, 1, &[Mutation::SettingSet { path: vec!["a".into()], value: json!(1) }]).unwrap();
        let bytes = r.seal(&key).unwrap();
        let (back, rotated) = Replica::open(&bytes, &key, "install-1").unwrap();
        assert!(!rotated);
        assert_eq!(back.device_id, r.device_id);
        // Same file under another installation: new device ID, same data.
        let (moved, rotated) = Replica::open(&bytes, &key, "install-2").unwrap();
        assert!(rotated);
        assert_ne!(moved.device_id, r.device_id);
        assert_eq!(moved.state.vector, r.state.vector);
        // Wrong key and tampering fail closed.
        assert!(matches!(Replica::open(&bytes, &[8u8; 32], "install-1"), Err(ReplicaError::Authentication)));
        let mut bad = bytes.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(Replica::open(&bad, &key, "install-1").is_err());
    }

    #[test]
    fn device_ids_look_like_uuids() {
        let id = new_device_id();
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "4");
        assert_ne!(id, new_device_id());
    }
}
