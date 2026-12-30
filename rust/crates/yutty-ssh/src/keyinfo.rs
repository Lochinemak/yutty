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

/// Normalizes pasted or synced private key text so CRLF / lone CR line
/// endings and stray line-end spaces do not break header matching.
pub(crate) fn normalize_pem(pem: &str) -> Zeroizing<String> {
    let normalized = pem.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.lines().map(str::trim_end).collect();
    Zeroizing::new(lines.join("\n").trim().to_string())
}

/// Legacy PEM (`Proc-Type: 4,ENCRYPTED`) cipher name when it is one `russh`
/// cannot decrypt (russh's PKCS#5 decoder handles `AES-128-CBC` only).
pub(crate) fn unsupported_legacy_cipher(norm: &str) -> Option<String> {
    for line in norm.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("DEK-Info:") {
            let cipher = rest.trim().split(',').next().unwrap_or("").trim();
            if !cipher.is_empty() && !cipher.eq_ignore_ascii_case("AES-128-CBC") {
                return Some(cipher.to_string());
            }
        }
    }
    None
}

/// Returns `true` when `norm` carries an encrypted private key header
/// (PKCS#8, legacy PEM, or PuTTY PPK) or `err` indicates encryption.
pub(crate) fn is_encrypted_key(norm: &str, err: &russh::keys::Error) -> bool {
    if matches!(
        err,
        russh::keys::Error::KeyIsEncrypted | russh::keys::Error::SshKey(russh::keys::ssh_key::Error::Encrypted)
    ) {
        return true;
    }
    if norm.starts_with("PuTTY-User-Key-File-") {
        return norm.lines().any(|l| {
            l.trim()
                .strip_prefix("Encryption:")
                .is_some_and(|v| !v.trim().eq_ignore_ascii_case("none"))
        });
    }
    norm.lines().any(|l| {
        let t = l.trim();
        t == "-----BEGIN ENCRYPTED PRIVATE KEY-----"
            || (t.starts_with("Proc-Type:") && t.to_ascii_uppercase().contains("ENCRYPTED"))
    })
}

/// Parses `pem` (OpenSSH, PKCS#1/#8, SEC1 or PuTTY), decrypting it with
/// `passphrase` when it is protected.
pub fn inspect_private_key(pem: &str, passphrase: Option<&str>) -> Result<KeyInfo, KeyInfoError> {
    let norm = normalize_pem(pem);
    let passphrase = passphrase.filter(|p| !p.is_empty());
    let plain = decode_secret_key(&norm, None);
    let encrypted = match &plain {
        Ok(_) => false,
        Err(e) => is_encrypted_key(&norm, e),
    };
    let key = match (plain, passphrase) {
        (Ok(k), _) => k,
        (Err(_), None) if encrypted => {
            if let Some(cipher) = unsupported_legacy_cipher(&norm) {
                return Err(KeyInfoError::Unsupported(format!("encrypted PEM ({cipher})")));
            }
            return Err(KeyInfoError::NeedsPassphrase);
        }
        (Err(e), None) => return Err(KeyInfoError::Invalid(e.to_string())),
        (Err(e), Some(_)) if !encrypted => return Err(KeyInfoError::Invalid(e.to_string())),
        (Err(_), Some(p)) => {
            if let Some(cipher) = unsupported_legacy_cipher(&norm) {
                return Err(KeyInfoError::Unsupported(format!("encrypted PEM ({cipher})")));
            }
            decode_secret_key(&norm, Some(p)).map_err(|_| KeyInfoError::WrongPassphrase)?
        }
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

    #[test]
    fn encrypted_pkcs8_crlf_and_unsupported_legacy_pem() {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let mut buf = Vec::new();
        russh::keys::encode_pkcs8_pem_encrypted(&key, b"p@ss", 1000, &mut buf).unwrap();
        let pkcs8 = String::from_utf8(buf).unwrap();

        // Encrypted PKCS#8 must be recognized as needing a passphrase, not Invalid.
        assert_eq!(inspect_private_key(&pkcs8, None), Err(KeyInfoError::NeedsPassphrase));
        assert_eq!(inspect_private_key(&pkcs8, Some("wrong")), Err(KeyInfoError::WrongPassphrase));
        let ok = inspect_private_key(&pkcs8, Some("p@ss")).unwrap();
        assert!(ok.encrypted);
        assert_eq!(ok.key_type, "ED25519");

        // CRLF + trailing spaces on headers must still decode.
        let crlf = pkcs8.replace('\n', " \r\n");
        let ok_crlf = inspect_private_key(&crlf, Some("p@ss")).unwrap();
        assert_eq!(ok_crlf.fingerprint, ok.fingerprint);

        // Legacy PEM cipher that russh cannot decrypt reports Unsupported rather than WrongPassphrase.
        let legacy = "-----BEGIN RSA PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\nDEK-Info: AES-256-CBC,00112233445566778899AABBCCDDEEFF\n\nAAAA\n-----END RSA PRIVATE KEY-----\n";
        assert!(matches!(inspect_private_key(legacy, None), Err(KeyInfoError::Unsupported(_))));
        assert!(matches!(inspect_private_key(legacy, Some("pw")), Err(KeyInfoError::Unsupported(_))));
    }
}
