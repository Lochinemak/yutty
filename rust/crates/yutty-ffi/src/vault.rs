//! The local vault replica for Kotlin: host list, edits, and credentials
//! for connecting by host ID (secrets never cross into the JVM).

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use std::sync::Arc;

use yutty_vault::crdt::apply_batch;
use yutty_ssh::keyinfo::{self, KeyInfoError};
use yutty_vault::host_icon;
use yutty_vault::hosts::{self, Credential as VaultCredential, HostInput as VaultHostInput, PasswordChange as VaultPasswordChange};
use yutty_vault::keys::{self as vkeys, IdentityInput as VaultIdentityInput, NewKey};
use yutty_vault::replica::{Replica, ReplicaError, new_device_id};
use yutty_vault::resolve;
use zeroize::Zeroizing;

use crate::FfiError;
use crate::ssh::write_atomic;

#[derive(Debug, Clone, uniffi::Record)]
pub struct HostRecord {
    pub id: String,
    pub label: String,
    pub hostname: String,
    pub port: u16,
    pub username: String,
    pub group: Option<String>,
    pub protocol: String,
    pub auth_method: String,
    pub has_password: bool,
    /// The desktop saved a password that only that device can read.
    pub password_elsewhere: bool,
    pub has_key: bool,
    pub key_id: Option<String>,
    pub identity_id: Option<String>,
    /// Jump hosts the connection goes through, closest first (labels).
    pub jump_hosts: Vec<String>,
    /// `SOCKS5 host:port`, `HTTP host:port`, `command` or `missing`.
    pub proxy: Option<String>,
    /// Terminal encoding: `utf-8` or `gb18030` (from the host's charset).
    pub encoding: String,
    pub icon: HostIcon,
    pub direct_proxy: bool,
    pub startup_command: Option<String>,
}

/// Where a host's icon comes from, as the editor offers it.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum IconSourceChoice {
    /// The OS detected on the host.
    Auto,
    /// An OS logo the user picked (an OS id).
    Os { id: String },
    /// A generic glyph instead of a logo.
    Glyph { id: String },
}

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum IconColorChoice {
    Auto,
    /// A palette colour id.
    Palette { id: String },
    /// `#rrggbb`.
    Custom { hex: String },
}

/// What a host's icon shows, and the choices behind it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct HostIcon {
    /// The OS id shown (picked or detected); empty when unknown.
    pub os: String,
    /// The OS detection found last; empty when never detected.
    pub detected_os: String,
    /// The OS the user last picked by hand, kept while on automatic.
    pub manual_os: String,
    pub source: IconSourceChoice,
    pub color: IconColorChoice,
    /// Detection must not run a command on this host.
    pub skip_probe: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct IconChoice {
    pub source: IconSourceChoice,
    pub color: IconColorChoice,
}

/// The ids the icon editor offers.
#[derive(Debug, Clone, uniffi::Record)]
pub struct HostIconOptions {
    /// OS ids, in the desktop's order.
    pub os: Vec<String>,
    pub glyphs: Vec<String>,
    pub palette: Vec<String>,
}

#[uniffi::export]
pub fn host_icon_options() -> HostIconOptions {
    let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect();
    HostIconOptions { os: own(&host_icon::manual_choices()), glyphs: own(&host_icon::GLYPHS), palette: own(&host_icon::PALETTE) }
}

fn host_icon(a: host_icon::Appearance) -> HostIcon {
    let source = match (a.glyph, a.manual) {
        (Some(id), _) => IconSourceChoice::Glyph { id },
        (None, true) => IconSourceChoice::Os { id: if a.manual_os.is_empty() { a.os.clone() } else { a.manual_os.clone() } },
        (None, false) => IconSourceChoice::Auto,
    };
    HostIcon {
        os: a.os,
        detected_os: a.detected_os,
        manual_os: a.manual_os,
        source,
        color: match a.color {
            host_icon::IconColor::Auto => IconColorChoice::Auto,
            host_icon::IconColor::Palette(id) => IconColorChoice::Palette { id },
            host_icon::IconColor::Custom(hex) => IconColorChoice::Custom { hex },
        },
        skip_probe: a.skip_probe,
    }
}

fn icon_choice(c: IconChoice) -> (host_icon::IconSource, host_icon::IconColor) {
    (
        match c.source {
            IconSourceChoice::Auto => host_icon::IconSource::Auto,
            IconSourceChoice::Os { id } => host_icon::IconSource::Os(id),
            IconSourceChoice::Glyph { id } => host_icon::IconSource::Glyph(id),
        },
        match c.color {
            IconColorChoice::Auto => host_icon::IconColor::Auto,
            IconColorChoice::Palette { id } => host_icon::IconColor::Palette(id),
            IconColorChoice::Custom { hex } => host_icon::IconColor::Custom(hex),
        },
    )
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct KeyRecord {
    pub id: String,
    pub label: String,
    pub key_type: String,
    pub key_size: Option<u32>,
    pub public_key: Option<String>,
    pub fingerprint: Option<String>,
    /// `key`, `certificate` or `identity`.
    pub category: String,
    /// The private key can be used on this device.
    pub usable: bool,
    /// Saved by another device in storage only it can read.
    pub elsewhere: bool,
    pub has_passphrase: bool,
    pub has_certificate: bool,
    pub used_by: u32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct IdentityRecord {
    pub id: String,
    pub label: String,
    pub username: String,
    pub auth_method: String,
    pub key_id: Option<String>,
    pub has_password: bool,
    pub password_elsewhere: bool,
    pub used_by: u32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct KeyInfo {
    pub key_type: String,
    pub key_size: Option<u32>,
    pub public_key: String,
    pub fingerprint: String,
    pub comment: String,
    pub encrypted: bool,
}

/// The result of checking a private key the user is about to import.
#[derive(Debug, Clone, uniffi::Enum)]
pub enum KeyCheck {
    Valid { info: KeyInfo },
    NeedsPassphrase,
    WrongPassphrase,
    Invalid { detail: String },
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct KeyImport {
    pub label: String,
    pub private_key: String,
    pub passphrase: Option<String>,
    pub save_passphrase: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ImportedKey {
    pub id: String,
    /// The same private key was already in the vault.
    pub reused: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct IdentityInput {
    pub id: Option<String>,
    pub label: String,
    pub username: String,
    pub auth_method: String,
    pub key_id: Option<String>,
    pub password: PasswordChange,
}

/// Which saved credential a host signs in with.
#[derive(Debug, Clone, uniffi::Enum)]
pub enum CredentialChoice {
    Keep,
    Manual,
    Key { id: String },
    Identity { id: String },
}

/// Parses a private key without storing it. CPU-bound (decrypting a
/// protected key runs a KDF): call off the main thread.
#[uniffi::export]
pub fn inspect_private_key(private_key: String, passphrase: Option<String>) -> KeyCheck {
    let pem = Zeroizing::new(private_key);
    let pass = passphrase.map(Zeroizing::new);
    match keyinfo::inspect_private_key(&pem, pass.as_deref().map(String::as_str)) {
        Ok(i) => KeyCheck::Valid {
            info: KeyInfo {
                key_type: i.key_type,
                key_size: i.key_size,
                public_key: i.public_key,
                fingerprint: i.fingerprint,
                comment: i.comment,
                encrypted: i.encrypted,
            },
        },
        Err(KeyInfoError::NeedsPassphrase) => KeyCheck::NeedsPassphrase,
        Err(KeyInfoError::WrongPassphrase) => KeyCheck::WrongPassphrase,
        Err(e) => KeyCheck::Invalid { detail: e.to_string() },
    }
}

pub(crate) fn password_change(p: PasswordChange) -> VaultPasswordChange {
    match p {
        PasswordChange::Keep => VaultPasswordChange::Keep,
        PasswordChange::Set { value } => VaultPasswordChange::Set(value),
        PasswordChange::Clear => VaultPasswordChange::Clear,
    }
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum PasswordChange {
    Keep,
    Set { value: String },
    Clear,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct HostInput {
    pub id: Option<String>,
    pub label: String,
    pub hostname: String,
    pub port: u16,
    pub username: String,
    pub group: Option<String>,
    pub auth_method: String,
    pub password: PasswordChange,
    pub credential: CredentialChoice,
    /// `None` leaves the icon as it is.
    pub icon: Option<IconChoice>,
    pub direct_proxy: bool,
    pub startup_command: Option<String>,
}

#[derive(uniffi::Object)]
pub struct Vault {
    path: PathBuf,
    key: Zeroizing<Vec<u8>>,
    pub(crate) inner: Mutex<Replica>,
    revision: AtomicU64,
    /// The WebDAV server's last Digest challenge. Never persisted: a nonce
    /// is only good for a while, and the server sends a new one on `401`.
    pub(crate) webdav_digest: Mutex<Option<yutty_vault::webdav::DigestChallenge>>,
}

/// What a connection needs from the vault, resolved in Rust.
pub(crate) struct HostCredentials {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub method: resolve::Method,
    /// The vault's keepalive (interval seconds, count; 0 disables), when the
    /// vault sets one.
    pub keepalive: Option<(u32, u32)>,
    pub password: Option<Zeroizing<String>>,
    pub private_key: Option<Zeroizing<String>>,
    pub passphrase: Option<Zeroizing<String>>,
    pub startup_command: Option<String>,
}

#[uniffi::export]
impl Vault {
    /// Opens (or creates) the replica at `path`, sealed with the 32-byte
    /// `key`. `install_id` is the app's no-backup install marker. File I/O:
    /// call off the main thread.
    #[uniffi::constructor]
    pub fn open(path: String, key: Vec<u8>, install_id: String) -> Result<Arc<Self>, FfiError> {
        let path = PathBuf::from(path);
        let key = Zeroizing::new(key);
        let (replica, dirty) = match std::fs::read(&path) {
            Ok(bytes) => Replica::open(&bytes, &key, &install_id).map_err(vault_err)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Replica::new(&install_id), true),
            Err(e) => return Err(FfiError::Io { detail: e.to_string() }),
        };
        let v = Vault { path, key, inner: Mutex::new(replica), revision: AtomicU64::new(1), webdav_digest: Mutex::new(None) };
        if dirty {
            v.persist(&v.inner.lock().unwrap())?;
        }
        Ok(Arc::new(v))
    }

    /// Bumps on every change; cheap to poll.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn device_id(&self) -> String {
        self.inner.lock().unwrap().device_id.clone()
    }

    pub fn hosts(&self) -> Vec<HostRecord> {
        let r = self.inner.lock().unwrap();
        hosts::host_views(&r.state)
            .into_iter()
            .map(|h| HostRecord {
                jump_hosts: h.jump_hosts,
                proxy: h.proxy,
                has_key: h.key_id.is_some(),
                key_id: h.key_id,
                identity_id: h.identity_id,
                id: h.id,
                label: h.label,
                hostname: h.hostname,
                port: h.port,
                username: h.username,
                group: h.group,
                protocol: h.protocol,
                auth_method: h.auth_method,
                has_password: h.has_password,
                password_elsewhere: h.password_elsewhere,
                encoding: h.encoding.to_string(),
                icon: host_icon(h.appearance),
                direct_proxy: h.direct_proxy,
                startup_command: h.startup_command,
            })
            .collect()
    }

    /// Creates or edits a host; returns its ID.
    pub fn save_host(&self, input: HostInput) -> Result<String, FfiError> {
        let input = VaultHostInput {
            id: input.id,
            label: input.label,
            hostname: input.hostname,
            port: input.port,
            username: input.username,
            group: input.group,
            auth_method: input.auth_method,
            password: password_change(input.password),
            credential: match input.credential {
                CredentialChoice::Keep => VaultCredential::Keep,
                CredentialChoice::Manual => VaultCredential::Manual,
                CredentialChoice::Key { id } => VaultCredential::Key(id),
                CredentialChoice::Identity { id } => VaultCredential::Identity(id),
            },
            icon: input.icon.map(icon_choice),
            direct_proxy: input.direct_proxy,
            startup_command: input.startup_command,
        };
        let now = now_ms();
        self.update(|r| {
            let (id, ms) = hosts::host_mutations(&r.state, &input, &new_device_id(), now).map_err(vault_err)?;
            r.state = apply_batch(&r.state, &r.device_id, now, &ms).map_err(vault_err)?;
            Ok(id)
        })
    }

    /// Stores the OS detection found on a host. Returns whether anything
    /// changed (an unknown name or the stored value change nothing).
    pub fn record_detected_os(&self, host_id: String, os: String) -> Result<bool, FfiError> {
        let ms = host_icon::detected_os_mutations(&self.inner.lock().unwrap().state, &host_id, &os);
        if ms.is_empty() {
            return Ok(false);
        }
        self.apply(|s| Ok(host_icon::detected_os_mutations(s, &host_id, &os)))?;
        Ok(true)
    }

    pub fn delete_host(&self, id: String) -> Result<(), FfiError> {
        self.apply(|s| Ok(hosts::delete_host(s, &id)))
    }

    /// Exports all SSH hosts in the vault as a standalone OpenSSH config file.
    pub fn export_openssh_config(&self) -> String {
        self.with_state(yutty_vault::openssh::export_openssh_config)
    }

    pub fn keys(&self) -> Vec<KeyRecord> {
        let r = self.inner.lock().unwrap();
        vkeys::key_views(&r.state)
            .into_iter()
            .map(|k| KeyRecord {
                fingerprint: k.public_key.as_deref().and_then(keyinfo::public_key_fingerprint),
                id: k.id,
                label: k.label,
                key_type: k.key_type,
                key_size: k.key_size,
                public_key: k.public_key,
                category: k.category,
                usable: k.has_private_key,
                elsewhere: k.private_key_elsewhere,
                has_passphrase: k.has_passphrase,
                has_certificate: k.has_certificate,
                used_by: k.used_by,
            })
            .collect()
    }

    pub fn identities(&self) -> Vec<IdentityRecord> {
        let r = self.inner.lock().unwrap();
        vkeys::identity_views(&r.state)
            .into_iter()
            .map(|i| IdentityRecord {
                id: i.id,
                label: i.label,
                username: i.username,
                auth_method: i.auth_method,
                key_id: i.key_id,
                has_password: i.has_password,
                password_elsewhere: i.password_elsewhere,
                used_by: i.used_by,
            })
            .collect()
    }

    /// Checks the key again, then stores it (or finds the identical one
    /// already saved). CPU-bound and does file I/O: call off the main thread.
    pub fn import_key(&self, input: KeyImport) -> Result<ImportedKey, FfiError> {
        let pem = Zeroizing::new(input.private_key);
        let pass = input.passphrase.map(Zeroizing::new);
        let info = keyinfo::inspect_private_key(&pem, pass.as_deref().map(String::as_str))
            .map_err(|e| FfiError::Key { detail: e.to_string() })?;
        let key = NewKey {
            label: input.label,
            key_type: info.key_type,
            key_size: info.key_size,
            private_key: pem.to_string(),
            public_key: Some(info.public_key),
            passphrase: pass.filter(|_| info.encrypted).map(|p| p.to_string()),
            save_passphrase: input.save_passphrase && info.encrypted,
        };
        let now = now_ms();
        self.update(|r| {
            let (id, ms) = vkeys::import_key(&r.state, &key, &new_device_id(), now);
            let reused = ms.is_empty();
            r.state = apply_batch(&r.state, &r.device_id, now, &ms).map_err(vault_err)?;
            Ok(ImportedKey { id, reused })
        })
    }

    pub fn rename_key(&self, id: String, label: String) -> Result<(), FfiError> {
        self.apply(|s| vkeys::rename(s, "keys", &id, &label))
    }

    /// Refused while a host or identity still uses the key.
    pub fn delete_key(&self, id: String) -> Result<(), FfiError> {
        self.apply(|s| vkeys::delete_key(s, &id))
    }

    /// Creates or edits an identity; returns its ID.
    pub fn save_identity(&self, input: IdentityInput) -> Result<String, FfiError> {
        let input = VaultIdentityInput {
            id: input.id,
            label: input.label,
            username: input.username,
            auth_method: input.auth_method,
            key_id: input.key_id,
            password: password_change(input.password),
        };
        let now = now_ms();
        self.update(|r| {
            let (id, ms) = vkeys::identity_mutations(&r.state, &input, &new_device_id(), now).map_err(vault_err)?;
            r.state = apply_batch(&r.state, &r.device_id, now, &ms).map_err(vault_err)?;
            Ok(id)
        })
    }

    /// Refused while a host still uses the identity.
    pub fn delete_identity(&self, id: String) -> Result<(), FfiError> {
        self.apply(|s| vkeys::delete_identity(s, &id))
    }
}

impl Vault {
    /// Applies `f` to a copy, persists it, then publishes it. A failed write
    /// leaves memory and disk as they were.
    pub(crate) fn update<T>(&self, f: impl FnOnce(&mut Replica) -> Result<T, FfiError>) -> Result<T, FfiError> {
        let mut guard = self.inner.lock().unwrap();
        let mut next = guard.clone();
        let out = f(&mut next)?;
        if next.state.vector != guard.state.vector || next.local != guard.local || next.device_id != guard.device_id {
            self.persist(&next)?;
            *guard = next;
            self.revision.fetch_add(1, Ordering::AcqRel);
        }
        Ok(out)
    }

    /// Reads the replica's state under the lock.
    pub(crate) fn with_state<T>(&self, f: impl FnOnce(&yutty_vault::crdt::State) -> T) -> T {
        f(&self.inner.lock().unwrap().state)
    }

    pub(crate) fn apply(
        &self,
        f: impl FnOnce(&yutty_vault::crdt::model::State) -> Result<Vec<yutty_vault::crdt::Mutation>, yutty_vault::crdt::model::CrdtError>,
    ) -> Result<(), FfiError> {
        let now = now_ms();
        self.update(|r| {
            let ms = f(&r.state).map_err(vault_err)?;
            r.state = apply_batch(&r.state, &r.device_id, now, &ms).map_err(vault_err)?;
            Ok(())
        })
    }

    fn persist(&self, r: &Replica) -> Result<(), FfiError> {
        let bytes = r.seal(&self.key).map_err(vault_err)?;
        write_atomic(&self.path, &bytes)
    }

    pub(crate) fn snapshot(&self) -> Result<serde_json::Map<String, serde_json::Value>, FfiError> {
        let r = self.inner.lock().unwrap();
        yutty_vault::crdt::materialize_payload(&r.state, 0).map_err(vault_err)
    }

    /// The target alone. Refuses hosts behind a proxy or jump hosts.
    #[cfg(test)]
    pub(crate) fn credentials(&self, host_id: &str) -> Result<HostCredentials, FfiError> {
        let r = resolve::resolve(&self.snapshot()?, host_id).map_err(vault_err)?;
        host_credentials(r, None)
    }

    /// Every hop to `host_id` with its secrets, and the first hop's proxy.
    pub(crate) fn route(&self, host_id: &str) -> Result<HostRoute, FfiError> {
        let route = resolve::route(&self.snapshot()?, host_id).map_err(vault_err)?;
        let total = route.hops.len();
        let hops = route
            .hops
            .into_iter()
            .enumerate()
            .map(|(i, h)| host_credentials(h.resolved, (i + 1 < total).then_some(h.label)))
            .collect::<Result<_, _>>()?;
        Ok(HostRoute { hops, proxy: route.proxy })
    }
}

/// `jump` names the hop when this is not the target.
fn host_credentials(r: resolve::Resolved, jump: Option<String>) -> Result<HostCredentials, FfiError> {
    if r.needs_credentials {
        return Err(FfiError::Vault {
            detail: match jump {
                Some(j) => format!("jump host {j} has no username, password or key saved"),
                None => "this host has no username, password or key saved".into(),
            },
        });
    }
    Ok(HostCredentials {
        host: r.hostname,
        port: r.port,
        username: r.username,
        method: r.method,
        password: r.password.map(Zeroizing::new),
        private_key: r.private_key.map(Zeroizing::new),
        passphrase: r.passphrase.map(Zeroizing::new),
        keepalive: r.keepalive_from_vault.then_some((r.keepalive_interval, r.keepalive_count_max)),
        startup_command: r.startup_command,
    })
}

pub(crate) struct HostRoute {
    /// Jump hosts first, the target last.
    pub hops: Vec<HostCredentials>,
    pub proxy: Option<resolve::Proxy>,
}

pub(crate) fn vault_err(e: impl std::fmt::Display) -> FfiError {
    FfiError::Vault { detail: e.to_string() }
}

impl From<ReplicaError> for FfiError {
    fn from(e: ReplicaError) -> Self {
        vault_err(e)
    }
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(id: Option<String>, pw: PasswordChange) -> HostInput {
        HostInput {
            id,
            label: "Dev".into(),
            hostname: "10.0.2.2".into(),
            port: 2222,
            username: "demo".into(),
            group: Some("lab".into()),
            auth_method: "password".into(),
            password: pw,
            credential: CredentialChoice::Manual,
            icon: None,
            direct_proxy: false,
            startup_command: None,
        }
    }

    #[test]
    fn persists_and_resolves_credentials() {
        let dir = std::env::temp_dir().join(format!("yutty-vault-{}", new_device_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("vault.bin").to_string_lossy().into_owned();
        let key = vec![3u8; 32];

        let v = Vault::open(path.clone(), key.clone(), "i1".into()).unwrap();
        let device = v.device_id();
        let id = v.save_host(input(None, PasswordChange::Set { value: "s3cret".into() })).unwrap();
        let r0 = v.revision();
        // An unchanged save writes nothing.
        v.save_host(input(Some(id.clone()), PasswordChange::Keep)).unwrap();
        assert_eq!(v.revision(), r0);
        drop(v);

        let v = Vault::open(path.clone(), key.clone(), "i1".into()).unwrap();
        assert_eq!(v.device_id(), device);
        let h = &v.hosts()[0];
        assert!(h.has_password && h.port == 2222 && h.group.as_deref() == Some("lab"));
        let c = v.credentials(&id).unwrap();
        assert_eq!(c.password.as_deref().map(String::as_str), Some("s3cret"));

        v.save_host(input(Some(id.clone()), PasswordChange::Clear)).unwrap();
        assert!(!v.hosts()[0].has_password);
        v.delete_host(id).unwrap();
        assert!(v.hosts().is_empty());
        drop(v);

        // Restored onto another install: same data, new device ID.
        let v = Vault::open(path, key, "i2".into()).unwrap();
        assert_ne!(v.device_id(), device);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn imported_keys_and_identities_reach_credentials() {
        use russh::keys::ssh_key::{LineEnding, PrivateKey};
        use russh::keys::Algorithm;
        let dir = std::env::temp_dir().join(format!("yutty-vault-{}", new_device_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("vault.bin").to_string_lossy().into_owned();
        let v = Vault::open(path, vec![4u8; 32], "i1".into()).unwrap();

        let k = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let pem = k.encrypt(&mut rand::rng(), "pp").unwrap().to_openssh(LineEnding::LF).unwrap().to_string();
        assert!(matches!(inspect_private_key(pem.clone(), None), KeyCheck::NeedsPassphrase));
        let KeyCheck::Valid { info } = inspect_private_key(pem.clone(), Some("pp".into())) else { panic!() };
        assert_eq!(info.key_type, "ED25519");
        assert!(v.import_key(KeyImport { label: "x".into(), private_key: pem.clone(), passphrase: Some("bad".into()), save_passphrase: true }).is_err());

        let imported = v.import_key(KeyImport { label: "laptop".into(), private_key: pem.clone(), passphrase: Some("pp".into()), save_passphrase: true }).unwrap();
        assert!(!imported.reused);
        let again = v.import_key(KeyImport { label: "dup".into(), private_key: pem.clone(), passphrase: Some("pp".into()), save_passphrase: false }).unwrap();
        assert!(again.reused && again.id == imported.id);
        let keys = v.keys();
        assert_eq!(keys.len(), 1);
        assert!(keys[0].usable && keys[0].has_passphrase && keys[0].fingerprint.as_deref() == Some(info.fingerprint.as_str()));

        let ident = v.save_identity(IdentityInput { id: None, label: "ops".into(), username: "deploy".into(),
            auth_method: "key".into(), key_id: Some(imported.id.clone()), password: PasswordChange::Keep }).unwrap();
        let mut h = input(None, PasswordChange::Keep);
        h.credential = CredentialChoice::Identity { id: ident.clone() };
        let host = v.save_host(h).unwrap();
        let rec = &v.hosts()[0];
        assert_eq!((rec.username.as_str(), rec.identity_id.as_deref()), ("deploy", Some(ident.as_str())));
        let c = v.credentials(&host).unwrap();
        assert_eq!(c.username, "deploy");
        assert_eq!(c.private_key.as_deref().map(String::as_str), Some(pem.as_str()));
        assert_eq!(c.passphrase.as_deref().map(String::as_str), Some("pp"));

        // In use: neither can be deleted.
        assert!(v.delete_identity(ident.clone()).is_err());
        assert!(v.delete_key(imported.id.clone()).is_err());
        v.delete_host(host).unwrap();
        v.delete_identity(ident).unwrap();
        v.delete_key(imported.id).unwrap();
        assert!(v.keys().is_empty() && v.identities().is_empty());
        std::fs::remove_dir_all(dir).ok();
    }
}
