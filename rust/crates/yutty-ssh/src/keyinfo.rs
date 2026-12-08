//! Reading a private key the user is importing: is it a key we can use,
//! does it need a passphrase, and what to show and store about it.

use russh::keys::{Algorithm, EcdsaCurve, HashAlg, decode_secret_key};
use zeroize::Zeroizing;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyInfo {
    /// The vault's key type: `RSA`, `ECDSA`, `ED25519`, `ED25519-SK`, `ECDSA-SK`.
    pub key_type: String,
    /// RSA modulus bits, or the ECDSA curve size.
    pub key_size: Option<u32>,
    /// One OpenSSH `authorized_keys` line.
    pub public_key: String,
    /// `SHA256:…`
    pub fingerprint: String,
    /// The comment stored in the key, if any.
    pub comment: String,
    /// The key text is passphrase-protected.
    pub encrypted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyInfoError {
    #[error("this key is protected by a passphrase")]
    NeedsPassphrase,
    #[error("wrong passphrase")]
    WrongPassphrase,
    #[error("unsupported key type {0}")]
    Unsupported(String),
    #[error("not a private key this app can read: {0}")]
    Invalid(String),
}

/// Parses `pem` (OpenSSH, PKCS#1/#8, SEC1 or PuTTY), decrypting it with
/// `passphrase` when it is protected.
pub fn inspect_private_key(pem: &str, passphrase: Option<&str>) -> Result<KeyInfo, KeyInfoError> {
    let passphrase = passphrase.filter(|p| !p.is_empty());
    let plain = decode_secret_key(pem, None);
    let encrypted = matches!(plain, Err(russh::keys::Error::KeyIsEncrypted));
    let key = match (plain, passphrase) {
        (Ok(k), _) => k,
        (Err(_), None) if encrypted => return Err(KeyInfoError::NeedsPassphrase),
        (Err(e), None) => return Err(KeyInfoError::Invalid(e.to_string())),
        (Err(e), Some(_)) if !encrypted => return Err(KeyInfoError::Invalid(e.to_string())),
        (Err(_), Some(p)) => decode_secret_key(pem, Some(p)).map_err(|_| KeyInfoError::WrongPassphrase)?,
    };
    let public = key.public_key();
    let (key_type, key_size) = match public.algorithm() {
        Algorithm::Ed25519 => ("ED25519", None),
        Algorithm::Rsa { .. } => ("RSA", public.key_data().rsa().map(|r| r.key_size())),
        Algorithm::Ecdsa { curve } => (
            "ECDSA",
            Some(match curve {
                EcdsaCurve::NistP256 => 256,
                EcdsaCurve::NistP384 => 384,
                EcdsaCurve::NistP521 => 521,
            }),
        ),
        Algorithm::SkEd25519 => ("ED25519-SK", None),
        Algorithm::SkEcdsaSha2NistP256 => ("ECDSA-SK", None),
        other => return Err(KeyInfoError::Unsupported(other.to_string())),
    };
    let line = Zeroizing::new(public.to_openssh().map_err(|e| KeyInfoError::Invalid(e.to_string()))?);
    Ok(KeyInfo {
        key_type: key_type.into(),
        key_size,
        public_key: line.trim().to_string(),
        fingerprint: public.fingerprint(HashAlg::Sha256).to_string(),
        comment: public.comment().to_string(),
        encrypted,
    })
}

/// `SHA256:…` of an OpenSSH public key line, if it parses.
pub fn public_key_fingerprint(line: &str) -> Option<String> {
    russh::keys::PublicKey::from_openssh(line.trim()).ok().map(|k| k.fingerprint(HashAlg::Sha256).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::ssh_key::{LineEnding, PrivateKey};

    fn ed25519(pass: Option<&str>) -> String {
        let mut k = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        k.set_comment("me@box");
        let k = match pass {
            Some(p) => k.encrypt(&mut rand::rng(), p).unwrap(),
            None => k,
        };
        k.to_openssh(LineEnding::LF).unwrap().to_string()
    }

    #[test]
    fn plain_and_protected_keys() {
        let plain = inspect_private_key(&ed25519(None), None).unwrap();
        assert_eq!(plain.key_type, "ED25519");
        assert!(!plain.encrypted && plain.public_key.starts_with("ssh-ed25519 ") && plain.public_key.ends_with(" me@box"));
        assert!(plain.fingerprint.starts_with("SHA256:"));
        assert_eq!(public_key_fingerprint(&plain.public_key).as_deref(), Some(plain.fingerprint.as_str()));

        let pem = ed25519(Some("hunter2"));
        assert_eq!(inspect_private_key(&pem, None), Err(KeyInfoError::NeedsPassphrase));
        assert_eq!(inspect_private_key(&pem, Some("nope")), Err(KeyInfoError::WrongPassphrase));
        let ok = inspect_private_key(&pem, Some("hunter2")).unwrap();
        assert!(ok.encrypted);

        assert!(matches!(inspect_private_key("hello", None), Err(KeyInfoError::Invalid(_))));
    }
}
