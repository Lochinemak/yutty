//! The encrypted sync file, `netcatty-vault.json`.
//!
//! ```json
//! { "meta": { "version": 7, "updatedAt": 1733650000000, "deviceId": "…",
//!             "deviceName": "…", "appVersion": "…", "iv": "<b64>", "salt": "<b64>",
//!             "algorithm": "AES-256-GCM", "kdf": "PBKDF2", "kdfIterations": 600000,
//!             "syncSchemaVersion": 2 },
//!   "payload": "<b64 of AES-256-GCM(ciphertext || 16-byte tag)>" }
//! ```
//!
//! The key is PBKDF2-HMAC-SHA256 over the UTF-8 password with the file's own
//! salt; there is no associated data; base64 is the standard padded alphabet.
//! See `docs/protocol/envelope.md`.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub const FILE_NAME: &str = "netcatty-vault.json";
pub const ALGORITHM: &str = "AES-256-GCM";
pub const KDF_PBKDF2: &str = "PBKDF2";
pub const DEFAULT_ITERATIONS: u32 = 600_000;
pub const SALT_LEN: usize = 32;
pub const IV_LEN: usize = 12;
const TAG_LEN: usize = 16;

/// Bounds on `meta.kdfIterations`. The field sits outside the authenticated
/// ciphertext, so a hostile file could ask for an absurd count; we refuse
/// rather than spin for minutes or accept a weakened key.
pub const MIN_ITERATIONS: u32 = 100_000;
pub const MAX_ITERATIONS: u32 = 10_000_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncFileMeta {
    pub version: u64,
    pub updated_at: u64,
    pub device_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    pub app_version: String,
    pub iv: String,
    pub salt: String,
    pub algorithm: String,
    pub kdf: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kdf_iterations: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_schema_version: Option<u64>,
    /// Keys a newer writer added. Kept for inspection; never written back,
    /// since every upload mints fresh metadata.
    #[serde(flatten, skip_serializing)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncedFile {
    pub meta: SyncFileMeta,
    pub payload: String,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum EnvelopeError {
    #[error("not a sync file: {0}")]
    Malformed(String),
    #[error("unsupported cipher {0:?}")]
    UnsupportedAlgorithm(String),
    #[error("unsupported key derivation {0:?}")]
    UnsupportedKdf(String),
    #[error("kdfIterations {0} is outside the accepted range")]
    BadIterations(u64),
    #[error("bad base64 in {0}")]
    Base64(&'static str),
    #[error("{field} is {got} bytes, expected {want}")]
    BadLength {
        field: &'static str,
        got: usize,
        want: usize,
    },
    /// GCM authentication failed: wrong master password, or the file was
    /// altered. The two are indistinguishable by design.
    #[error("decryption failed (wrong master password or damaged file)")]
    Authentication,
}

/// Everything about an upload except the key material.
#[derive(Debug, Clone)]
pub struct WriteMeta {
    /// Remote revision this upload replaces, plus one.
    pub version: u64,
    /// Milliseconds since the Unix epoch.
    pub updated_at: u64,
    pub device_id: String,
    pub device_name: Option<String>,
    pub app_version: String,
    pub sync_schema_version: Option<u64>,
}

/// Parses the file as stored remotely. Trailing whitespace or padding after
/// the JSON object is ignored (one WebDAV write path pads in place).
pub fn parse_file(bytes: &[u8]) -> Result<SyncedFile, EnvelopeError> {
    let mut stream = serde_json::Deserializer::from_slice(bytes).into_iter::<SyncedFile>();
    match stream.next() {
        Some(Ok(file)) => Ok(file),
        Some(Err(e)) => Err(EnvelopeError::Malformed(e.to_string())),
        None => Err(EnvelopeError::Malformed("empty".into())),
    }
}

/// Compact JSON, as the S3 and WebDAV writers produce.
pub fn to_bytes(file: &SyncedFile) -> Vec<u8> {
    serde_json::to_vec(file).expect("SyncedFile always serializes")
}

/// Checks the metadata the decryptor depends on, before any expensive work.
pub fn check_meta(meta: &SyncFileMeta) -> Result<u32, EnvelopeError> {
    if meta.algorithm != ALGORITHM {
        return Err(EnvelopeError::UnsupportedAlgorithm(meta.algorithm.clone()));
    }
    if meta.kdf != KDF_PBKDF2 {
        return Err(EnvelopeError::UnsupportedKdf(meta.kdf.clone()));
    }
    let iterations = meta.kdf_iterations.unwrap_or(DEFAULT_ITERATIONS as u64);
    if !(MIN_ITERATIONS as u64..=MAX_ITERATIONS as u64).contains(&iterations) {
        return Err(EnvelopeError::BadIterations(iterations));
    }
    Ok(iterations as u32)
}

pub fn decrypt(file: &SyncedFile, password: &str) -> Result<Zeroizing<Vec<u8>>, EnvelopeError> {
    let iterations = check_meta(&file.meta)?;
    let salt = decode("meta.salt", &file.meta.salt)?;
    if salt.is_empty() {
        return Err(EnvelopeError::BadLength {
            field: "meta.salt",
            got: 0,
            want: SALT_LEN,
        });
    }
    let iv = decode("meta.iv", &file.meta.iv)?;
    if iv.len() != IV_LEN {
        return Err(EnvelopeError::BadLength {
            field: "meta.iv",
            got: iv.len(),
            want: IV_LEN,
        });
    }
    let sealed = decode("payload", &file.payload)?;
    if sealed.len() < TAG_LEN {
        return Err(EnvelopeError::Authentication);
    }
    let key = derive_key(password, &salt, iterations);
    let cipher = Aes256Gcm::new_from_slice(&key[..]).expect("32-byte key");
    let nonce = Nonce::try_from(iv.as_slice()).expect("length checked above");
    cipher
        .decrypt(&nonce, sealed.as_slice())
        .map(Zeroizing::new)
        .map_err(|_| EnvelopeError::Authentication)
}

/// Encrypts with a fresh random salt and IV.
pub fn encrypt(plaintext: &[u8], password: &str, meta: WriteMeta) -> SyncedFile {
    let mut salt = [0u8; SALT_LEN];
    let mut iv = [0u8; IV_LEN];
    getrandom::fill(&mut salt).expect("OS randomness");
    getrandom::fill(&mut iv).expect("OS randomness");
    encrypt_with(plaintext, password, meta, &salt, &iv)
}

/// Deterministic variant for test vectors. Never reuse a salt/IV pair.
pub fn encrypt_with(
    plaintext: &[u8],
    password: &str,
    meta: WriteMeta,
    salt: &[u8; SALT_LEN],
    iv: &[u8; IV_LEN],
) -> SyncedFile {
    let key = derive_key(password, salt, DEFAULT_ITERATIONS);
    let cipher = Aes256Gcm::new_from_slice(&key[..]).expect("32-byte key");
    let sealed = cipher
        .encrypt(&Nonce::from(*iv), plaintext)
        .expect("AES-GCM encryption of an in-memory buffer cannot fail");
    SyncedFile {
        meta: SyncFileMeta {
            version: meta.version,
            updated_at: meta.updated_at,
            device_id: meta.device_id,
            device_name: meta.device_name,
            app_version: meta.app_version,
            iv: B64.encode(iv),
            salt: B64.encode(salt),
            algorithm: ALGORITHM.into(),
            kdf: KDF_PBKDF2.into(),
            kdf_iterations: Some(DEFAULT_ITERATIONS as u64),
            sync_schema_version: meta.sync_schema_version,
            extra: Map::new(),
        },
        payload: B64.encode(sealed),
    }
}

/// The last key derived, so that reading back a file we just wrote (the
/// self-check, then the verification download) does not pay for another
/// 600 000 rounds. Keyed by a digest of everything that goes into the key.
type Key = Zeroizing<[u8; 32]>;
/// (digest of the inputs, derived key)
static LAST_KEY: std::sync::Mutex<Option<(Key, Key)>> = std::sync::Mutex::new(None);

fn derive_key(password: &str, salt: &[u8], iterations: u32) -> Zeroizing<[u8; 32]> {
    let mut h = Sha256::new();
    for part in [password.as_bytes(), salt, &iterations.to_be_bytes()] {
        h.update((part.len() as u64).to_be_bytes());
        h.update(part);
    }
    let id = Zeroizing::new(<[u8; 32]>::from(h.finalize()));
    if let Some((cached_id, key)) = LAST_KEY.lock().unwrap().as_ref()
        && cached_id[..] == id[..]
    {
        return key.clone();
    }
    let mut key = Zeroizing::new([0u8; 32]);
    pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, iterations, &mut key[..]);
    *LAST_KEY.lock().unwrap() = Some((id, key.clone()));
    key
}

fn decode(field: &'static str, s: &str) -> Result<Vec<u8>, EnvelopeError> {
    B64.decode(s).map_err(|_| EnvelopeError::Base64(field))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta() -> WriteMeta {
        WriteMeta {
            version: 3,
            updated_at: 1_733_650_000_000,
            device_id: "device-a".into(),
            device_name: Some("Pixel".into()),
            app_version: "0.1.0".into(),
            sync_schema_version: Some(2),
        }
    }

    #[test]
    fn round_trip() {
        let file = encrypt(br#"{"hosts":[]}"#, "pw", meta());
        let back = parse_file(&to_bytes(&file)).unwrap();
        assert_eq!(&decrypt(&back, "pw").unwrap()[..], br#"{"hosts":[]}"#);
        assert_eq!(decrypt(&back, "nope"), Err(EnvelopeError::Authentication));
    }

    #[test]
    fn meta_layout() {
        let file = encrypt_with(b"x", "pw", meta(), &[7; SALT_LEN], &[9; IV_LEN]);
        let json: Value = serde_json::from_slice(&to_bytes(&file)).unwrap();
        let keys: Vec<_> = json["meta"].as_object().unwrap().keys().cloned().collect();
        let mut want = vec![
            "algorithm",
            "appVersion",
            "deviceId",
            "deviceName",
            "iv",
            "kdf",
            "kdfIterations",
            "salt",
            "syncSchemaVersion",
            "updatedAt",
            "version",
        ];
        want.sort();
        assert_eq!(keys, want);
        // ciphertext (1 byte) + 16-byte tag
        assert_eq!(B64.decode(&file.payload).unwrap().len(), 17);
    }

    #[test]
    fn tolerates_trailing_padding() {
        let mut bytes = to_bytes(&encrypt(b"{}", "pw", meta()));
        bytes.extend_from_slice(b"      \n  ");
        assert!(parse_file(&bytes).is_ok());
    }

    #[test]
    fn rejects_unknown_kdf_and_absurd_iterations() {
        let mut file = encrypt(b"{}", "pw", meta());
        file.meta.kdf = "Argon2id".into();
        assert!(matches!(
            decrypt(&file, "pw"),
            Err(EnvelopeError::UnsupportedKdf(_))
        ));
        file.meta.kdf = KDF_PBKDF2.into();
        file.meta.kdf_iterations = Some(u32::MAX as u64);
        assert!(matches!(
            decrypt(&file, "pw"),
            Err(EnvelopeError::BadIterations(_))
        ));
    }

    #[test]
    fn missing_iterations_means_default() {
        let mut file = encrypt(b"{}", "pw", meta());
        file.meta.kdf_iterations = None;
        assert!(decrypt(&file, "pw").is_ok());
    }
}
