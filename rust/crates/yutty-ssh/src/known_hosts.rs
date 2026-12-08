//! Trusted server keys, kept on this device only (the desktop does not sync
//! known hosts either).

use russh::keys::{HashAlg, PublicKey, PublicKeyBase64};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownHostEntry {
    pub host: String,
    pub port: u16,
    /// e.g. `ssh-ed25519`
    pub algorithm: String,
    /// Base64 of the SSH wire-format public key blob.
    pub key: String,
    pub fingerprint: String,
    /// Milliseconds since the Unix epoch.
    pub added_at: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownHosts {
    pub entries: Vec<KnownHostEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyStatus {
    Trusted,
    /// Never seen this host:port before.
    Unknown,
    /// We trust a different key for this host:port. Either the server was
    /// reinstalled or someone is in the middle.
    Changed {
        previous_algorithm: String,
        previous_fingerprint: String,
    },
}

/// What a server presented, in the forms the UI and the store need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresentedKey {
    pub algorithm: String,
    pub key: String,
    pub fingerprint: String,
}

impl PresentedKey {
    pub fn from_public_key(key: &PublicKey) -> Self {
        PresentedKey {
            algorithm: key.algorithm().to_string(),
            key: key.public_key_base64(),
            fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
        }
    }
}

impl KnownHosts {
    pub fn from_json(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(Self::default());
        }
        serde_json::from_slice(bytes)
    }

    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec_pretty(self).expect("known hosts serialize")
    }

    pub fn check(&self, host: &str, port: u16, presented: &PresentedKey) -> HostKeyStatus {
        let mut previous = None;
        for e in self
            .entries
            .iter()
            .filter(|e| e.port == port && e.host.eq_ignore_ascii_case(host))
        {
            if e.key == presented.key {
                return HostKeyStatus::Trusted;
            }
            // Prefer reporting the entry of the same algorithm, if any.
            if previous.is_none() || e.algorithm == presented.algorithm {
                previous = Some(e);
            }
        }
        match previous {
            None => HostKeyStatus::Unknown,
            Some(e) => HostKeyStatus::Changed {
                previous_algorithm: e.algorithm.clone(),
                previous_fingerprint: e.fingerprint.clone(),
            },
        }
    }

    /// Trusts `presented` for host:port, replacing whatever was trusted there.
    pub fn trust(&mut self, host: &str, port: u16, presented: &PresentedKey, now_ms: u64) {
        self.entries
            .retain(|e| !(e.port == port && e.host.eq_ignore_ascii_case(host)));
        self.entries.push(KnownHostEntry {
            host: host.to_string(),
            port,
            algorithm: presented.algorithm.clone(),
            key: presented.key.clone(),
            fingerprint: presented.fingerprint.clone(),
            added_at: now_ms,
        });
    }

    pub fn forget(&mut self, host: &str, port: u16) -> bool {
        let before = self.entries.len();
        self.entries
            .retain(|e| !(e.port == port && e.host.eq_ignore_ascii_case(host)));
        before != self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(k: &str) -> PresentedKey {
        PresentedKey {
            algorithm: "ssh-ed25519".into(),
            key: k.into(),
            fingerprint: format!("SHA256:{k}"),
        }
    }

    #[test]
    fn unknown_then_trusted_then_changed() {
        let mut kh = KnownHosts::default();
        assert_eq!(kh.check("h", 22, &key("a")), HostKeyStatus::Unknown);
        kh.trust("h", 22, &key("a"), 1);
        assert_eq!(kh.check("H", 22, &key("a")), HostKeyStatus::Trusted);
        assert_eq!(kh.check("h", 2222, &key("a")), HostKeyStatus::Unknown);
        assert!(matches!(
            kh.check("h", 22, &key("b")),
            HostKeyStatus::Changed { .. }
        ));
        kh.trust("h", 22, &key("b"), 2);
        assert_eq!(kh.entries.len(), 1);
        let back = KnownHosts::from_json(&kh.to_json()).unwrap();
        assert_eq!(back, kh);
    }
}
