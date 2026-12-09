//! Sync with S3 (M3, M4), Google Drive (M7) or WebDAV. Settings, the master
//! password and the last result live in the replica's device-local area,
//! sealed with it; they never enter the shared state. Kotlin sends the
//! requests and hands the responses back: for S3 and WebDAV Rust builds and
//! signs them, so the secrets stay here; for Drive Kotlin holds the OAuth
//! token (Play services issues it) and Rust only sees the file. The master
//! password stays here either way.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use yutty_vault::crdt::{State, dominates, merge_states};
use yutty_vault::envelope::EnvelopeError;
use yutty_vault::replica::new_device_id;
use yutty_vault::s3::{self, Download, S3Config, S3Error, Upload};
use yutty_vault::sync::{self, Deletion, Remote, Step, StepMeta, SyncError};
use yutty_vault::webdav::{self, AuthType, WebDavConfig, WebDavError};
use zeroize::Zeroizing;

use crate::FfiError;
use crate::vault::{PasswordChange, Vault, now_ms, vault_err};

const LOCAL_KEY: &str = "sync";

#[derive(Debug, Clone, uniffi::Record)]
pub struct S3Settings {
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub prefix: Option<String>,
    pub access_key_id: String,
    pub force_path_style: bool,
    pub has_secret: bool,
    pub has_session_token: bool,
    pub has_master_password: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct S3SettingsInput {
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub prefix: Option<String>,
    pub access_key_id: String,
    pub force_path_style: bool,
    pub secret_access_key: PasswordChange,
    pub session_token: PasswordChange,
    pub master_password: PasswordChange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SyncProvider {
    S3,
    GoogleDrive,
    WebDav,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum WebDavAuthType {
    Basic,
    Digest,
    Token,
}

impl From<AuthType> for WebDavAuthType {
    fn from(a: AuthType) -> Self {
        match a {
            AuthType::Basic => Self::Basic,
            AuthType::Digest => Self::Digest,
            AuthType::Token => Self::Token,
        }
    }
}

impl From<WebDavAuthType> for AuthType {
    fn from(a: WebDavAuthType) -> Self {
        match a {
            WebDavAuthType::Basic => Self::Basic,
            WebDavAuthType::Digest => Self::Digest,
            WebDavAuthType::Token => Self::Token,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct WebDavSettings {
    pub endpoint: String,
    pub auth_type: WebDavAuthType,
    pub username: String,
    pub has_password: bool,
    pub has_token: bool,
    pub has_master_password: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct WebDavSettingsInput {
    pub endpoint: String,
    pub auth_type: WebDavAuthType,
    pub username: String,
    pub password: PasswordChange,
    pub token: PasswordChange,
    pub master_password: PasswordChange,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct DriveSettings {
    /// The Google account (email) the vault is read with.
    pub account: String,
    pub has_master_password: bool,
}

/// What Kotlin found in Drive's `appDataFolder`.
#[derive(Debug, Clone, uniffi::Enum)]
pub enum DriveDownload {
    /// No `netcatty-vault.json`: the desktop has not synced to this account.
    Missing,
    /// The file's `md5Checksum` matches [`Vault::drive_known_checksum`].
    Unchanged,
    /// The file (the first one listed, as the desktop picks it). `others` is
    /// how many more files share its name: Yutty never writes then, since
    /// it cannot know which one the desktop will read next.
    File { bytes: Vec<u8>, checksum: Option<String>, others: u32 },
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct HttpHeader {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<HttpHeader>,
}

/// How a sync cycle ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PullResult {
    /// Merged; `changed` says whether anything new arrived.
    Merged { changed: bool },
    /// Same file as last time (`304`) and nothing to upload.
    Unchanged,
    /// This device's changes were uploaded and read back from the store.
    Uploaded,
    /// No sync file at this location yet.
    NoFile,
    /// The desktop has not enabled convergent sync (schema 1 file).
    OldFormat,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct DeletionRecord {
    pub collection: String,
    pub id: String,
    pub label: Option<String>,
}

/// What to do after a download (see `SyncRepository` for the loop).
#[derive(Debug, Clone, uniffi::Enum)]
pub enum SyncStep {
    Done { result: PullResult },
    /// Download again without `If-None-Match`: the body is needed.
    Refetch,
    /// Send this `PUT`, then hand the response to `s3_upload_result`.
    Upload { request: HttpRequest, body: Vec<u8>, conditional: bool },
    /// Drive: replace the file's content with `body` (unconditionally: Drive
    /// v3 has no preconditions), then hand the response to
    /// `drive_upload_result`.
    Put { body: Vec<u8> },
    /// The upload would delete these for every device; ask, then run the
    /// cycle again with `token`.
    ConfirmDeletions { items: Vec<DeletionRecord>, token: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum UploadOutcome {
    /// Stored; download again to verify.
    Stored,
    /// Someone replaced the file first; download again and retry.
    Retry,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SyncStatus {
    pub configured: bool,
    pub provider: Option<SyncProvider>,
    pub upload_enabled: bool,
    /// This device has changes the store does not have yet (as of the last
    /// file read). `None` until a file was read.
    pub pending_changes: Option<bool>,
    pub last_attempt_ms: Option<i64>,
    pub last_success_ms: Option<i64>,
    /// `merged`, `unchanged`, `uploaded`, `noFile`, `oldFormat`, `confirm`
    /// or `error`.
    pub last_result: Option<String>,
    /// For `error`: the `FfiError::Sync` reason and detail.
    pub last_error_reason: Option<String>,
    pub last_error: Option<String>,
}

fn sync_err(reason: &str, detail: impl std::fmt::Display) -> FfiError {
    FfiError::Sync { reason: reason.into(), detail: detail.to_string() }
}

fn from_s3(e: S3Error) -> FfiError {
    match e {
        S3Error::Config(d) => sync_err("config", d),
        S3Error::Credentials(d) => sync_err("credentials", d),
        S3Error::Http(d) => sync_err("network", d),
    }
}

fn from_webdav(e: WebDavError) -> FfiError {
    match e {
        WebDavError::Config(d) => sync_err("config", d),
        WebDavError::Credentials(d) => sync_err("credentials", d),
        WebDavError::Http(d) => sync_err("network", d),
    }
}

fn from_sync(e: SyncError) -> FfiError {
    match e {
        SyncError::Envelope(EnvelopeError::Authentication) => sync_err("password", "wrong master password"),
        SyncError::Lineage(e) => sync_err("lineage", e),
        e @ SyncError::RolledBack { .. } => sync_err("rollback", e),
        e @ SyncError::SelfCheck(_) => sync_err("selfcheck", e),
        e => sync_err("invalid", e),
    }
}

fn section(local: &Map<String, Value>) -> Map<String, Value> {
    local.get(LOCAL_KEY).and_then(Value::as_object).cloned().unwrap_or_default()
}

fn text(o: &Map<String, Value>, k: &str) -> Option<String> {
    o.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(String::from)
}

fn config(sec: &Map<String, Value>) -> Option<S3Config> {
    let c = sec.get("s3")?.as_object()?;
    Some(S3Config {
        endpoint: text(c, "endpoint").unwrap_or_default(),
        region: text(c, "region").unwrap_or_default(),
        bucket: text(c, "bucket").unwrap_or_default(),
        access_key_id: text(c, "accessKeyId").unwrap_or_default(),
        secret_access_key: text(c, "secretAccessKey").unwrap_or_default(),
        session_token: text(c, "sessionToken"),
        prefix: text(c, "prefix"),
        force_path_style: c.get("forcePathStyle").and_then(Value::as_bool).unwrap_or(true),
    })
}

/// The store in use. Settings saved before M7 hold only `s3`.
fn provider(sec: &Map<String, Value>) -> Option<SyncProvider> {
    match sec.get("provider").and_then(Value::as_str) {
        Some("gdrive") => drive_account(sec).map(|_| SyncProvider::GoogleDrive),
        Some("webdav") => webdav_config(sec).map(|_| SyncProvider::WebDav),
        Some("s3") | None => config(sec).map(|_| SyncProvider::S3),
        Some(_) => None,
    }
}

fn webdav_config(sec: &Map<String, Value>) -> Option<WebDavConfig> {
    let c = sec.get("webdav")?.as_object()?;
    Some(WebDavConfig {
        endpoint: text(c, "endpoint").unwrap_or_default(),
        auth_type: AuthType::parse(c.get("authType").and_then(Value::as_str)),
        username: text(c, "username").unwrap_or_default(),
        password: text(c, "password").unwrap_or_default(),
        token: text(c, "token").unwrap_or_default(),
    })
}

fn drive_account(sec: &Map<String, Value>) -> Option<String> {
    text(sec.get("gdrive")?.as_object()?, "account")
}

fn require(sec: &Map<String, Value>, p: SyncProvider) -> Result<(), FfiError> {
    match provider(sec) {
        Some(q) if q == p => Ok(()),
        _ => Err(sync_err("config", match p {
            SyncProvider::S3 => "S3 is not set up",
            SyncProvider::GoogleDrive => "Google Drive is not set up",
            SyncProvider::WebDav => "WebDAV is not set up",
        })),
    }
}

fn set_master_password(sec: &mut Map<String, Value>, change: PasswordChange) -> bool {
    match change {
        PasswordChange::Keep => false,
        PasswordChange::Set { value } => {
            let changed = text(sec, "masterPassword").as_deref() != Some(value.as_str());
            sec.insert("masterPassword".into(), json!(value));
            changed
        }
        PasswordChange::Clear => sec.remove("masterPassword").is_some(),
    }
}

fn record(sec: &mut Map<String, Value>, now: i64, result: Result<&str, &FfiError>) {
    let mut st = sec.get("status").and_then(Value::as_object).cloned().unwrap_or_default();
    st.insert("at".into(), json!(now));
    match result {
        Ok(kind) => {
            st.insert("result".into(), json!(kind));
            if kind != "confirm" {
                st.insert("successAt".into(), json!(now));
            }
            st.remove("reason");
            st.remove("error");
        }
        Err(e) => {
            st.insert("result".into(), json!("error"));
            let (reason, detail) = match e {
                FfiError::Sync { reason, detail } => (reason.clone(), detail.clone()),
                other => ("invalid".to_string(), other.to_string()),
            };
            st.insert("reason".into(), json!(reason));
            st.insert("error".into(), json!(detail));
        }
    }
    sec.insert("status".into(), Value::Object(st));
}

#[uniffi::export]
impl Vault {
    pub fn s3_settings(&self) -> Option<S3Settings> {
        let r = self.inner.lock().unwrap();
        // Shown even while Drive is in use: switching back needs no retyping.
        let sec = section(&r.local);
        let c = config(&sec)?;
        Some(S3Settings {
            endpoint: c.endpoint,
            region: c.region,
            bucket: c.bucket,
            prefix: c.prefix,
            access_key_id: c.access_key_id,
            force_path_style: c.force_path_style,
            has_secret: !c.secret_access_key.is_empty(),
            has_session_token: c.session_token.is_some(),
            has_master_password: text(&sec, "masterPassword").is_some(),
        })
    }

    /// Saves the S3 settings. Any change forgets the cached `ETag`, so the
    /// next pull reads the file again.
    pub fn save_s3_settings(&self, input: S3SettingsInput) -> Result<(), FfiError> {
        self.update(|r| {
            let mut sec = section(&r.local);
            let old = sec.get("s3").and_then(Value::as_object).cloned().unwrap_or_default();
            let secret = |change: PasswordChange, key: &str| match change {
                PasswordChange::Keep => old.get(key).cloned(),
                PasswordChange::Set { value } => Some(json!(value)),
                PasswordChange::Clear => None,
            };
            let mut c = Map::new();
            c.insert("endpoint".into(), json!(input.endpoint.trim()));
            c.insert("region".into(), json!(input.region.trim()));
            c.insert("bucket".into(), json!(input.bucket.trim()));
            if let Some(p) = input.prefix.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
                c.insert("prefix".into(), json!(p));
            }
            c.insert("accessKeyId".into(), json!(input.access_key_id.trim()));
            c.insert("forcePathStyle".into(), json!(input.force_path_style));
            if let Some(v) = secret(input.secret_access_key, "secretAccessKey") {
                c.insert("secretAccessKey".into(), v);
            }
            if let Some(v) = secret(input.session_token, "sessionToken") {
                c.insert("sessionToken".into(), v);
            }
            if c != old {
                // Another server: whether it honors If-Match is unknown again.
                sec.remove("ifMatch");
            }
            let mut changed = c != old || provider(&sec) != Some(SyncProvider::S3);
            changed |= set_master_password(&mut sec, input.master_password);
            // The Drive account stays saved for switching back.
            sec.insert("s3".into(), Value::Object(c));
            sec.insert("provider".into(), json!("s3"));
            if changed {
                forget_remote(&mut sec);
            }
            r.local.insert(LOCAL_KEY.into(), Value::Object(sec));
            Ok(())
        })
    }

    /// Forgets the sync settings, master password and status. The vault
    /// contents stay.
    pub fn clear_sync(&self) -> Result<(), FfiError> {
        self.update(|r| {
            r.local.remove(LOCAL_KEY);
            Ok(())
        })
    }

    pub fn sync_status(&self) -> SyncStatus {
        let r = self.inner.lock().unwrap();
        let sec = section(&r.local);
        let st = sec.get("status").and_then(Value::as_object).cloned().unwrap_or_default();
        SyncStatus {
            configured: provider(&sec).is_some() && text(&sec, "masterPassword").is_some(),
            provider: provider(&sec),
            upload_enabled: upload_enabled(&sec),
            pending_changes: remote_vector(&sec).map(|v| !dominates(&v, &r.state.vector)),
            last_attempt_ms: st.get("at").and_then(Value::as_i64),
            last_success_ms: st.get("successAt").and_then(Value::as_i64),
            last_result: text(&st, "result"),
            last_error_reason: text(&st, "reason"),
            last_error: text(&st, "error"),
        }
    }

    /// The master switch for write-back. Off by default.
    pub fn set_sync_upload(&self, enabled: bool) -> Result<(), FfiError> {
        self.update(|r| {
            let mut sec = section(&r.local);
            sec.insert("upload".into(), json!(enabled));
            r.local.insert(LOCAL_KEY.into(), Value::Object(sec));
            Ok(())
        })
    }

    /// Records a cycle that ended without an answer from the vault (network
    /// failure, too many rounds). `reason` as in `FfiError::Sync`.
    pub fn record_sync_failure(&self, reason: String, detail: String) -> Result<(), FfiError> {
        let now = now_ms();
        self.update(|r| {
            let mut sec = section(&r.local);
            record(&mut sec, now, Err(&sync_err(&reason, detail)));
            r.local.insert(LOCAL_KEY.into(), Value::Object(sec));
            Ok(())
        })
    }

    /// The signed `GET` for the sync file, conditional on the last `ETag`
    /// unless `force`.
    pub fn s3_download_request(&self, force: bool) -> Result<HttpRequest, FfiError> {
        let r = self.inner.lock().unwrap();
        let sec = section(&r.local);
        require(&sec, SyncProvider::S3)?;
        let c = config(&sec).ok_or_else(|| sync_err("config", "S3 is not set up"))?;
        // A 304 is only useful when we know what the cached file held.
        let etag = if force || remote_vector(&sec).is_none() {
            None
        } else {
            sec.get("remote").and_then(|r| r.get("etag")).and_then(Value::as_str).map(String::from)
        };
        let req = s3::download_request(&c, now_ms() / 1000, etag.as_deref()).map_err(from_s3)?;
        Ok(http(req))
    }

    /// One round of a sync cycle: reads the response to
    /// [`Vault::s3_download_request`], merges the file into the replica and,
    /// with write-back on, says what to upload. CPU-bound (key derivation):
    /// call off the main thread. Errors are recorded in the status and leave
    /// the replica as it was; nothing is uploaded after an error.
    pub fn s3_sync_step(
        &self,
        status: u16,
        body: Vec<u8>,
        etag: Option<String>,
        device_name: Option<String>,
        app_version: String,
        allowed_deletions: Option<String>,
    ) -> Result<SyncStep, FfiError> {
        let download = s3::classify_download(status, body).map_err(from_s3);
        let etag = etag.filter(|e| !e.is_empty());
        self.sync_step(SyncProvider::S3, download, etag, 0, 0, device_name, app_version, allowed_deletions)
    }

    /// Like [`Vault::s3_sync_step`], for what Kotlin read from Drive. Never
    /// creates the file; never writes when several files share its name.
    pub fn drive_sync_step(
        &self,
        download: DriveDownload,
        device_name: Option<String>,
        app_version: String,
        allowed_deletions: Option<String>,
    ) -> Result<SyncStep, FfiError> {
        let (download, tag, others) = match download {
            DriveDownload::Missing => (Download::Missing, None, 0),
            DriveDownload::Unchanged => (Download::Unchanged, None, 0),
            DriveDownload::File { bytes, checksum, others } => {
                let d = if bytes.iter().all(u8::is_ascii_whitespace) { Download::Missing } else { Download::File(bytes) };
                (d, checksum.filter(|c| !c.is_empty()), others)
            }
        };
        self.sync_step(SyncProvider::GoogleDrive, Ok(download), tag, others, 0, device_name, app_version, allowed_deletions)
    }

    /// The `md5Checksum` of the Drive file last read, when a metadata check
    /// may stand in for a download (as S3's `If-None-Match`). `None` means
    /// download it.
    pub fn drive_known_checksum(&self) -> Option<String> {
        let r = self.inner.lock().unwrap();
        let sec = section(&r.local);
        remote_vector(&sec)?;
        sec.get("remote").and_then(|r| r.get("etag")).and_then(Value::as_str).map(String::from)
    }

    pub fn drive_settings(&self) -> Option<DriveSettings> {
        let r = self.inner.lock().unwrap();
        let sec = section(&r.local);
        // Saved even while S3 is in use; `sync_status().provider` says which is.
        drive_account(&sec).map(|account| DriveSettings { account, has_master_password: text(&sec, "masterPassword").is_some() })
    }

    /// Switches sync to Google Drive under `account`. A different account,
    /// password or store forgets what was cached about the remote file.
    pub fn save_drive_settings(&self, account: String, master_password: PasswordChange) -> Result<(), FfiError> {
        let account = account.trim().to_string();
        if account.is_empty() {
            return Err(sync_err("config", "no Google account"));
        }
        self.update(|r| {
            let mut sec = section(&r.local);
            let mut changed = drive_account(&sec).as_deref() != Some(account.as_str())
                || provider(&sec) != Some(SyncProvider::GoogleDrive);
            changed |= set_master_password(&mut sec, master_password);
            sec.insert("gdrive".into(), json!({"account": account}));
            // The S3 settings stay saved for switching back.
            sec.insert("provider".into(), json!("gdrive"));
            if changed {
                forget_remote(&mut sec);
            }
            r.local.insert(LOCAL_KEY.into(), Value::Object(sec));
            Ok(())
        })
    }

    /// Reads the response to the content update of a [`SyncStep::Put`].
    /// After `Stored`, read the file again to verify.
    pub fn drive_upload_result(&self, status: u16, body: Vec<u8>) -> Result<UploadOutcome, FfiError> {
        let now = now_ms();
        let outcome = match status {
            200..=299 => Ok(UploadOutcome::Stored),
            404 => Err(sync_err("noFile", "the sync file was deleted while uploading")),
            401 | 403 => Err(sync_err("credentials", drive_message(status, &body))),
            _ => Err(sync_err("network", drive_message(status, &body))),
        };
        self.update(|r| {
            let mut sec = section(&r.local);
            match &outcome {
                Ok(_) => {
                    sec.insert("uploaded".into(), json!(true));
                }
                Err(e) => record(&mut sec, now, Err(e)),
            }
            r.local.insert(LOCAL_KEY.into(), Value::Object(sec));
            Ok(())
        })?;
        outcome
    }

    /// [`Vault::s3_adopt_remote`] for Drive, with a full download.
    pub fn drive_adopt_remote(&self, bytes: Vec<u8>, checksum: Option<String>) -> Result<(), FfiError> {
        self.adopt(SyncProvider::GoogleDrive, Ok(Download::File(bytes)), checksum)
    }

    /// Reads the response to an upload. `conditional` as in
    /// [`SyncStep::Upload`]. After `Stored`, download again (forced) to
    /// verify; after `Retry`, run the next round.
    pub fn s3_upload_result(&self, status: u16, body: Vec<u8>, conditional: bool) -> Result<UploadOutcome, FfiError> {
        let now = now_ms();
        let outcome = s3::classify_upload(status, &body, conditional).map_err(from_s3).and_then(|u| match u {
            Upload::Gone => Err(sync_err("noFile", "the sync file was deleted while uploading")),
            u => Ok(u),
        });
        self.update(|r| {
            let mut sec = section(&r.local);
            match &outcome {
                Ok(Upload::Stored) => {
                    sec.insert("uploaded".into(), json!(true));
                }
                Ok(Upload::IfMatchUnsupported) => {
                    sec.insert("ifMatch".into(), json!(false));
                }
                Ok(_) => {}
                Err(e) => record(&mut sec, now, Err(e)),
            }
            r.local.insert(LOCAL_KEY.into(), Value::Object(sec));
            Ok(())
        })?;
        Ok(match outcome? {
            Upload::Stored => UploadOutcome::Stored,
            _ => UploadOutcome::Retry,
        })
    }

    /// Recovery from a `lineage` or `rollback` error: replaces this device's
    /// copy with the store's and starts writing under a new device ID. This
    /// device's changes that the store does not have are dropped. Takes the
    /// response to a forced download.
    pub fn s3_adopt_remote(&self, status: u16, body: Vec<u8>, etag: Option<String>) -> Result<(), FfiError> {
        self.adopt(SyncProvider::S3, s3::classify_download(status, body).map_err(from_s3), etag)
    }

    /// Shown even while another store is in use: switching back needs no
    /// retyping.
    pub fn webdav_settings(&self) -> Option<WebDavSettings> {
        let r = self.inner.lock().unwrap();
        let sec = section(&r.local);
        let c = webdav_config(&sec)?;
        Some(WebDavSettings {
            endpoint: c.endpoint,
            auth_type: c.auth_type.into(),
            username: c.username,
            has_password: !c.password.is_empty(),
            has_token: !c.token.is_empty(),
            has_master_password: text(&sec, "masterPassword").is_some(),
        })
    }

    /// Switches sync to WebDAV. Refuses an address that cannot work. Any
    /// change forgets what was cached about the remote file.
    pub fn save_webdav_settings(&self, input: WebDavSettingsInput) -> Result<(), FfiError> {
        let changed = self.update(|r| {
            let mut sec = section(&r.local);
            let old = sec.get("webdav").and_then(Value::as_object).cloned().unwrap_or_default();
            let secret = |change: PasswordChange, key: &str| match change {
                PasswordChange::Keep => old.get(key).cloned(),
                PasswordChange::Set { value } => Some(json!(value)),
                PasswordChange::Clear => None,
            };
            let mut c = Map::new();
            c.insert("endpoint".into(), json!(input.endpoint.trim()));
            c.insert("authType".into(), json!(AuthType::from(input.auth_type).as_str()));
            c.insert("username".into(), json!(input.username.trim()));
            if let Some(v) = secret(input.password, "password") {
                c.insert("password".into(), v);
            }
            if let Some(v) = secret(input.token, "token") {
                c.insert("token".into(), v);
            }
            sec.insert("webdav".into(), Value::Object(c.clone()));
            let config = webdav_config(&sec).expect("just saved");
            webdav::file_url(&config).map_err(from_webdav)?;
            if c != old {
                // Another server: whether it honors If-Match is unknown again.
                sec.remove("webdavIfMatch");
                sec.remove("webdavRefused");
            }
            let mut changed = c != old || provider(&sec) != Some(SyncProvider::WebDav);
            changed |= set_master_password(&mut sec, input.master_password);
            // The other stores' settings stay saved for switching back.
            sec.insert("provider".into(), json!("webdav"));
            if changed {
                forget_remote(&mut sec);
            }
            r.local.insert(LOCAL_KEY.into(), Value::Object(sec));
            Ok(c != old)
        })?;
        if changed {
            *self.webdav_digest.lock().unwrap() = None;
        }
        Ok(())
    }

    /// The `GET` for the sync file, conditional on the last `ETag` unless
    /// `force`.
    pub fn webdav_download_request(&self, force: bool) -> Result<HttpRequest, FfiError> {
        let (c, etag) = {
            let r = self.inner.lock().unwrap();
            let sec = section(&r.local);
            require(&sec, SyncProvider::WebDav)?;
            let c = webdav_config(&sec).ok_or_else(|| sync_err("config", "WebDAV is not set up"))?;
            let etag = if force || remote_vector(&sec).is_none() {
                None
            } else {
                sec.get("remote").and_then(|r| r.get("etag")).and_then(Value::as_str).map(String::from)
            };
            (c, etag)
        };
        let req = webdav::download_request(&c, self.webdav_digest.lock().unwrap().as_mut(), etag.as_deref()).map_err(from_webdav)?;
        Ok(dav_http(req))
    }

    /// The server answered `401` with these `WWW-Authenticate` values: the
    /// `Authorization` to send `method` to `url` again with, or `None` when
    /// there is nothing better to try (not Digest, or no Digest challenge
    /// Yutty can answer). Send it once; a second `401` is final.
    pub fn webdav_authorize(&self, method: String, url: String, challenges: Vec<String>) -> Result<Option<String>, FfiError> {
        let c = {
            let r = self.inner.lock().unwrap();
            let sec = section(&r.local);
            require(&sec, SyncProvider::WebDav)?;
            webdav_config(&sec).ok_or_else(|| sync_err("config", "WebDAV is not set up"))?
        };
        if c.auth_type != AuthType::Digest {
            return Ok(None);
        }
        let Some(mut ch) = webdav::parse_digest(&challenges) else { return Ok(None) };
        let header = webdav::digest(&mut ch, &c.username, &c.password, &method, &url, &webdav::new_cnonce());
        *self.webdav_digest.lock().unwrap() = Some(ch);
        Ok(Some(header))
    }

    /// Like [`Vault::s3_sync_step`], for the response to
    /// [`Vault::webdav_download_request`]. Never creates the file.
    pub fn webdav_sync_step(
        &self,
        status: u16,
        body: Vec<u8>,
        etag: Option<String>,
        device_name: Option<String>,
        app_version: String,
        allowed_deletions: Option<String>,
    ) -> Result<SyncStep, FfiError> {
        let pad_to = if (200..300).contains(&status) { body.len() } else { 0 };
        let download = webdav::classify_download(status, body).map_err(from_webdav);
        let etag = etag.filter(|e| !e.is_empty());
        self.sync_step(SyncProvider::WebDav, download, etag, 0, pad_to, device_name, app_version, allowed_deletions)
    }

    /// Reads the response to the `PUT` of a [`SyncStep::Upload`]. After
    /// `Stored`, download again (forced) to verify; after `Retry`, run the
    /// next round.
    pub fn webdav_upload_result(&self, status: u16) -> Result<UploadOutcome, FfiError> {
        let now = now_ms();
        let outcome = webdav::classify_upload(status).map_err(from_webdav).and_then(|u| match u {
            webdav::Upload::Gone => Err(sync_err("noFile", "the sync file was deleted while uploading")),
            u => Ok(u),
        });
        self.update(|r| {
            let mut sec = section(&r.local);
            match &outcome {
                Ok(webdav::Upload::Stored) => {
                    sec.insert("uploaded".into(), json!(true));
                    sec.remove("webdavRefused");
                }
                Ok(webdav::Upload::Conflict) if status == 412 => {
                    // The same precondition refused twice, with the file
                    // unchanged in between (same ETag read again): the server
                    // cannot evaluate it. Go on without; the verification
                    // download still catches a concurrent writer.
                    let sent = sec.get("webdavSent").cloned();
                    if sent.is_some() && sec.get("webdavRefused") == sent.as_ref() {
                        sec.insert("webdavIfMatch".into(), json!(false));
                        sec.remove("webdavRefused");
                    } else if let Some(s) = sent {
                        sec.insert("webdavRefused".into(), s);
                    }
                }
                Ok(_) => {}
                Err(e) => record(&mut sec, now, Err(e)),
            }
            r.local.insert(LOCAL_KEY.into(), Value::Object(sec));
            Ok(())
        })?;
        outcome.map(|u| match u {
            webdav::Upload::Stored => UploadOutcome::Stored,
            _ => UploadOutcome::Retry,
        })
    }

    /// [`Vault::s3_adopt_remote`] for WebDAV.
    pub fn webdav_adopt_remote(&self, status: u16, body: Vec<u8>, etag: Option<String>) -> Result<(), FfiError> {
        self.adopt(SyncProvider::WebDav, webdav::classify_download(status, body).map_err(from_webdav), etag)
    }
}

impl Vault {
    fn adopt(&self, p: SyncProvider, download: Result<Download, FfiError>, tag: Option<String>) -> Result<(), FfiError> {
        let now = now_ms();
        let Download::File(bytes) = download? else {
            return Err(sync_err("noFile", "there is no vault in the store to use"));
        };
        let password = {
            let r = self.inner.lock().unwrap();
            let sec = section(&r.local);
            require(&sec, p)?;
            Zeroizing::new(text(&sec, "masterPassword").ok_or_else(|| sync_err("config", "no master password"))?)
        };
        let Remote::V2 { meta, state } = sync::open_remote(Some(&bytes), &password).map_err(from_sync)? else {
            return Err(sync_err("oldFormat", "the store holds an old-format vault"));
        };
        self.update(|r| {
            let mut sec = section(&r.local);
            sec.insert("remote".into(), json!({"etag": tag.filter(|e| !e.is_empty()), "vector": state.vector, "version": meta.version}));
            sec.remove("uploaded");
            record(&mut sec, now, Ok("merged"));
            r.local.insert(LOCAL_KEY.into(), Value::Object(sec));
            r.state = state;
            r.device_id = new_device_id();
            Ok(())
        })
    }

    /// One round of a cycle for any store. `tag` is the file's ETag or
    /// checksum; `others` the number of further files with the same name;
    /// `pad_to` the length of the file read (WebDAV pads its upload to it).
    #[allow(clippy::too_many_arguments)]
    fn sync_step(
        &self,
        p: SyncProvider,
        download: Result<Download, FfiError>,
        tag: Option<String>,
        others: u32,
        pad_to: usize,
        device_name: Option<String>,
        app_version: String,
        allowed_deletions: Option<String>,
    ) -> Result<SyncStep, FfiError> {
        let now = now_ms();
        let result = {
            let sec = section(&self.inner.lock().unwrap().local);
            require(&sec, p)
        }
        .and(download)
        .and_then(|d| self.decide(d, device_name.as_deref(), &app_version, allowed_deletions.as_deref(), now));
        let mut refused = None;
        let step = self.update(|r| {
            let mut sec = section(&r.local);
            let step = match &result {
                Err(e) => {
                    record(&mut sec, now, Err(e));
                    None
                }
                Ok(Decision::Refetch) => Some(SyncStep::Refetch),
                Ok(Decision::Unchanged) => {
                    record(&mut sec, now, Ok("unchanged"));
                    Some(SyncStep::Done { result: PullResult::Unchanged })
                }
                Ok(Decision::Opened { merged, remote, step }) => {
                    let before = r.state.vector.clone();
                    if let Some(m) = merged {
                        // Into the current replica: edits made meanwhile stay.
                        r.state = merge_states(&r.state, m).map_err(vault_err)?;
                    }
                    match remote {
                        Some((vector, version)) => {
                            sec.insert("remote".into(), json!({"etag": tag, "vector": vector, "version": version}));
                        }
                        None => forget_remote(&mut sec),
                    }
                    let uploaded = sec.get("uploaded").and_then(Value::as_bool).unwrap_or(false);
                    let done = |sec: &mut Map<String, Value>, kind: &str, result: PullResult| {
                        sec.remove("uploaded");
                        record(sec, now, Ok(kind));
                        SyncStep::Done { result }
                    };
                    Some(match step {
                        Step::NoFile => done(&mut sec, "noFile", PullResult::NoFile),
                        Step::OldFormat => done(&mut sec, "oldFormat", PullResult::OldFormat),
                        Step::InSync if uploaded => done(&mut sec, "uploaded", PullResult::Uploaded),
                        Step::InSync => {
                            let changed = r.state.vector != before;
                            done(&mut sec, "merged", PullResult::Merged { changed })
                        }
                        Step::ConfirmDeletions { deletions, token } => {
                            record(&mut sec, now, Ok("confirm"));
                            SyncStep::ConfirmDeletions { items: deletions.iter().map(record_of).collect(), token: token.clone() }
                        }
                        Step::Upload { .. } if others > 0 => {
                            // The merge is kept, but writing could land in
                            // a copy the desktop never reads.
                            let e = sync_err(
                                "duplicate",
                                format!("{} files named netcatty-vault.json are in this Drive; not writing", others + 1),
                            );
                            record(&mut sec, now, Err(&e));
                            sec.remove("uploaded");
                            refused = Some(e);
                            SyncStep::Refetch
                        }
                        Step::Upload { bytes, .. } => match p {
                            SyncProvider::GoogleDrive => SyncStep::Put { body: bytes.clone() },
                            SyncProvider::S3 => {
                                let c = config(&sec).ok_or_else(|| sync_err("config", "S3 is not set up"))?;
                                let if_match = if sec.get("ifMatch").and_then(Value::as_bool) == Some(false) { None } else { tag.clone() };
                                let req = s3::upload_request(&c, now / 1000, bytes, if_match.as_deref()).map_err(from_s3)?;
                                SyncStep::Upload { request: http(req), body: bytes.clone(), conditional: if_match.is_some() }
                            }
                            SyncProvider::WebDav => {
                                let c = webdav_config(&sec).ok_or_else(|| sync_err("config", "WebDAV is not set up"))?;
                                // Never unconditional unless the server proved it
                                // cannot evaluate If-Match: `*` at least keeps a
                                // deleted file from being created again.
                                let if_match = if sec.get("webdavIfMatch").and_then(Value::as_bool) == Some(false) {
                                    None
                                } else {
                                    Some(webdav::if_match_for(tag.as_deref()))
                                };
                                match &if_match {
                                    Some(m) => sec.insert("webdavSent".into(), json!(m)),
                                    None => sec.remove("webdavSent"),
                                };
                                let req = webdav::upload_request(&c, self.webdav_digest.lock().unwrap().as_mut(), if_match.as_deref())
                                    .map_err(from_webdav)?;
                                SyncStep::Upload {
                                    request: dav_http(req),
                                    body: webdav::pad(bytes.clone(), pad_to),
                                    conditional: if_match.is_some(),
                                }
                            }
                        },
                    })
                }
            };
            r.local.insert(LOCAL_KEY.into(), Value::Object(sec));
            Ok(step)
        })?;
        result?;
        if let Some(e) = refused {
            return Err(e);
        }
        Ok(step.expect("a step for every successful decision"))
    }
}

enum Decision {
    Refetch,
    Unchanged,
    Opened {
        /// The replica's state with the remote merged in (`None` when there
        /// was nothing to merge).
        merged: Option<Box<State>>,
        /// The remote's vector and `meta.version`, to cache with its ETag.
        remote: Option<(Value, u64)>,
        step: Step,
    },
}

impl Vault {
    /// The decision, without holding the replica lock during key derivation.
    fn decide(
        &self,
        download: Download,
        device_name: Option<&str>,
        app_version: &str,
        allowed: Option<&str>,
        now: i64,
    ) -> Result<Decision, FfiError> {
        let (expected, device, password, sec) = {
            let r = self.inner.lock().unwrap();
            let sec = section(&r.local);
            let pw = text(&sec, "masterPassword").ok_or_else(|| sync_err("config", "no master password"))?;
            (r.state.clone(), r.device_id.clone(), Zeroizing::new(pw), sec)
        };
        let upload = upload_enabled(&sec);
        let bytes = match download {
            Download::Unchanged => {
                let uploaded = sec.get("uploaded").and_then(Value::as_bool).unwrap_or(false);
                return Ok(match remote_vector(&sec) {
                    Some(v) if !uploaded && !(upload && !dominates(&v, &expected.vector)) => Decision::Unchanged,
                    _ => Decision::Refetch,
                });
            }
            Download::Missing => None,
            Download::File(b) => Some(b),
        };
        let remote = sync::open_remote(bytes.as_deref(), &password).map_err(from_sync)?;
        let info = match &remote {
            Remote::V2 { meta, state } => Some((json!(state.vector), meta.version)),
            _ => None,
        };
        let (merged, step) = if upload {
            let meta = StepMeta { device_name, app_version, now_ms: now, allowed_deletions: allowed };
            sync::step(&expected, &device, &remote, &password, &meta).map_err(from_sync)?
        } else {
            match &remote {
                Remote::V2 { state, .. } => (sync::absorb(&expected, &device, state).map_err(from_sync)?, Step::InSync),
                Remote::Missing => (expected, Step::NoFile),
                Remote::V1 { .. } => (expected, Step::OldFormat),
            }
        };
        let merged = matches!(remote, Remote::V2 { .. }).then(|| Box::new(merged));
        Ok(Decision::Opened { merged, remote: info, step })
    }
}

fn upload_enabled(sec: &Map<String, Value>) -> bool {
    sec.get("upload").and_then(Value::as_bool).unwrap_or(false)
}

/// The vector of the file last read from the store.
fn remote_vector(sec: &Map<String, Value>) -> Option<BTreeMap<String, u64>> {
    serde_json::from_value(sec.get("remote")?.get("vector")?.clone()).ok()
}

fn forget_remote(sec: &mut Map<String, Value>) {
    sec.remove("remote");
    sec.remove("etag");
    sec.remove("uploaded");
}

/// Drive's JSON error message, or the status.
fn drive_message(status: u16, body: &[u8]) -> String {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v.pointer("/error/message").and_then(Value::as_str).map(String::from))
        .unwrap_or_else(|| format!("HTTP {status}"))
}

fn record_of(d: &Deletion) -> DeletionRecord {
    DeletionRecord { collection: d.collection.clone(), id: d.id.clone(), label: d.label.clone() }
}

fn dav_http(req: webdav::Request) -> HttpRequest {
    HttpRequest {
        method: req.method,
        url: req.url,
        headers: req.headers.into_iter().map(|(name, value)| HttpHeader { name, value }).collect(),
    }
}

fn http(req: s3::SignedRequest) -> HttpRequest {
    HttpRequest {
        method: req.method,
        url: req.url,
        headers: req.headers.into_iter().map(|(name, value)| HttpHeader { name, value }).collect(),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use yutty_vault::crdt::{Mutation, apply_batch};
    use yutty_vault::sync::{UploadMeta, build_upload, open_remote};

    fn input(pw: PasswordChange) -> S3SettingsInput {
        S3SettingsInput {
            endpoint: "http://10.0.2.2:9000".into(),
            region: "".into(),
            bucket: "vault".into(),
            prefix: Some(" /team/ ".into()),
            access_key_id: "AK".into(),
            force_path_style: true,
            secret_access_key: PasswordChange::Set { value: "SK".into() },
            session_token: PasswordChange::Keep,
            master_password: pw,
        }
    }

    fn host(id: &str, label: &str) -> Mutation {
        Mutation::EntityUpsert {
            collection: "hosts".into(),
            entity_id: id.into(),
            value: json!({"label": label, "hostname": "h"}).as_object().unwrap().clone(),
            position: Some(json!(0)),
        }
    }

    fn desk_file(state: &State, version: u64) -> Vec<u8> {
        let meta = UploadMeta { device_id: "desk", device_name: None, app_version: "t", previous_version: version, now_ms: 1 };
        build_upload(state, "master", &meta).unwrap()
    }

    fn open(dir: &std::path::Path) -> std::sync::Arc<Vault> {
        Vault::open(dir.join("vault.bin").to_string_lossy().into_owned(), vec![5u8; 32], "i".into()).unwrap()
    }

    fn step(v: &Vault, status: u16, body: Vec<u8>, etag: Option<&str>) -> Result<SyncStep, FfiError> {
        v.s3_sync_step(status, body, etag.map(Into::into), Some("Phone".into()), "Yutty test".into(), None)
    }

    fn header<'a>(r: &'a HttpRequest, name: &str) -> Option<&'a str> {
        r.headers.iter().find(|h| h.name == name).map(|h| h.value.as_str())
    }

    fn tempdir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("yutty-sync-{}", new_device_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn settings_requests_and_pulls() {
        let dir = tempdir();
        let v = open(&dir);
        assert!(!v.sync_status().configured);
        assert!(v.s3_download_request(false).is_err());

        v.save_s3_settings(input(PasswordChange::Set { value: "master".into() })).unwrap();
        let s = v.s3_settings().unwrap();
        assert!(s.has_secret && s.has_master_password && !s.has_session_token && s.prefix.as_deref() == Some("/team/"));
        let req = v.s3_download_request(false).unwrap();
        assert_eq!(req.url, "http://10.0.2.2:9000/vault/team/netcatty-vault.json");
        assert!(header(&req, "authorization").is_some());

        let desk = apply_batch(&State::default(), "desk", 1, &[host("d1", "Desk")]).unwrap();
        let file = desk_file(&desk, 0);

        // Read-only by default: merges, never uploads.
        assert!(!v.sync_status().upload_enabled);
        let local = Mutation::SettingSet { path: vec!["mine".into()], value: json!(1) };
        v.update(|r| {
            r.state = apply_batch(&r.state, &r.device_id, 2, std::slice::from_ref(&local)).unwrap();
            Ok(())
        })
        .unwrap();
        assert!(matches!(step(&v, 200, file.clone(), Some("\"e1\"")).unwrap(),
            SyncStep::Done { result: PullResult::Merged { changed: true } }));
        assert_eq!(v.hosts()[0].label, "Desk");
        let st = v.sync_status();
        assert_eq!((st.last_result.as_deref(), st.last_success_ms.is_some(), st.pending_changes), (Some("merged"), true, Some(true)));
        // The ETag is sent next time; a 304 changes nothing.
        let req = v.s3_download_request(false).unwrap();
        assert_eq!(header(&req, "if-none-match"), Some("\"e1\""));
        assert!(header(&v.s3_download_request(true).unwrap(), "if-none-match").is_none());
        assert!(matches!(step(&v, 304, vec![], None).unwrap(), SyncStep::Done { result: PullResult::Unchanged }));

        // A wrong password is an error, recorded, and merges nothing.
        v.save_s3_settings(input(PasswordChange::Set { value: "nope".into() })).unwrap();
        assert!(header(&v.s3_download_request(false).unwrap(), "if-none-match").is_none());
        let err = step(&v, 200, file, None).unwrap_err();
        assert!(matches!(&err, FfiError::Sync { reason, .. } if reason == "password"), "{err:?}");
        let st = v.sync_status();
        assert_eq!((st.last_result.as_deref(), st.last_error_reason.as_deref()), (Some("error"), Some("password")));
        assert!(st.last_success_ms.is_some());
        assert!(matches!(step(&v, 403, b"<Error><Message>denied</Message></Error>".to_vec(), None),
            Err(FfiError::Sync { reason, .. }) if reason == "credentials"));
        assert!(matches!(step(&v, 404, vec![], None).unwrap(), SyncStep::Done { result: PullResult::NoFile }));
        drop(v);

        // Everything survives reopening; clearing forgets it.
        let v = open(&dir);
        assert!(v.sync_status().configured && v.hosts().len() == 1);
        v.clear_sync().unwrap();
        assert!(v.s3_settings().is_none() && v.hosts().len() == 1);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn write_back_round_trip() {
        let dir = tempdir();
        let v = open(&dir);
        v.save_s3_settings(input(PasswordChange::Set { value: "master".into() })).unwrap();
        v.set_sync_upload(true).unwrap();
        let desk = apply_batch(&State::default(), "desk", 1, &[host("d1", "Desk")]).unwrap();
        let mut store = desk_file(&desk, 0);

        // First read: nothing of ours yet, in sync.
        assert!(matches!(step(&v, 200, store.clone(), Some("\"e1\"")).unwrap(),
            SyncStep::Done { result: PullResult::Merged { changed: true } }));
        assert_eq!(v.sync_status().pending_changes, Some(false));
        // An edit here: a 304 is not enough to build the upload.
        let edit = Mutation::EntityFieldSet {
            collection: "hosts".into(),
            entity_id: "d1".into(),
            field: "label".into(),
            value: json!("Phone edit"),
        };
        v.update(|r| {
            r.state = apply_batch(&r.state, &r.device_id, 2, std::slice::from_ref(&edit)).unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(v.sync_status().pending_changes, Some(true));
        assert!(matches!(step(&v, 304, vec![], None).unwrap(), SyncStep::Refetch));
        let SyncStep::Upload { request, conditional, .. } = step(&v, 200, store.clone(), Some("\"e1\"")).unwrap() else { panic!() };
        assert!(conditional && request.method == "PUT");
        assert_eq!(header(&request, "if-match"), Some("\"e1\""));
        // The desktop got there first: 412, retry with what it wrote.
        assert_eq!(v.s3_upload_result(412, vec![], true).unwrap(), UploadOutcome::Retry);
        let desk2 = apply_batch(&desk, "desk", 3, &[host("d2", "Desk 2")]).unwrap();
        store = desk_file(&desk2, 1);
        let SyncStep::Upload { body, .. } = step(&v, 200, store.clone(), Some("\"e2\"")).unwrap() else { panic!() };
        // This store ignores If-Match.
        assert_eq!(v.s3_upload_result(501, vec![], true).unwrap(), UploadOutcome::Retry);
        let SyncStep::Upload { request, .. } = step(&v, 200, store.clone(), Some("\"e2\"")).unwrap() else { panic!() };
        assert!(header(&request, "if-match").is_none());
        assert_eq!(v.s3_upload_result(200, vec![], false).unwrap(), UploadOutcome::Stored);
        store = body;
        // Verification: a 304 is never trusted after an upload.
        assert!(matches!(step(&v, 304, vec![], None).unwrap(), SyncStep::Refetch));
        assert!(matches!(step(&v, 200, store.clone(), Some("\"e3\"")).unwrap(), SyncStep::Done { result: PullResult::Uploaded }));
        let st = v.sync_status();
        assert_eq!((st.last_result.as_deref(), st.pending_changes), (Some("uploaded"), Some(false)));
        // The desktop sees both hosts and Yutty's label.
        let Remote::V2 { state, meta } = open_remote(Some(&store), "master").unwrap() else { panic!() };
        assert_eq!((meta.version, meta.device_name.as_deref()), (3, Some("Phone")));
        let snap = yutty_vault::crdt::materialize_payload(&state, 0).unwrap();
        let labels: Vec<&str> = snap["hosts"].as_array().unwrap().iter().map(|h| h["label"].as_str().unwrap()).collect();
        assert_eq!(labels.len(), 2);
        assert!(labels.contains(&"Phone edit") && labels.contains(&"Desk 2"), "{labels:?}");

        // Never creates a file.
        assert!(matches!(step(&v, 404, vec![], None).unwrap(), SyncStep::Done { result: PullResult::NoFile }));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn bulk_deletions_wait_for_the_user_and_lineage_breaks_can_be_adopted() {
        let dir = tempdir();
        let v = open(&dir);
        v.save_s3_settings(input(PasswordChange::Set { value: "master".into() })).unwrap();
        v.set_sync_upload(true).unwrap();
        let hosts: Vec<Mutation> = (0..5).map(|i| host(&format!("h{i}"), &format!("Host {i}"))).collect();
        let desk = apply_batch(&State::default(), "desk", 1, &hosts).unwrap();
        let store = desk_file(&desk, 0);
        step(&v, 200, store.clone(), None).unwrap();
        for i in 0..4 {
            v.delete_host(format!("h{i}")).unwrap();
        }
        let SyncStep::ConfirmDeletions { items, token } = step(&v, 200, store.clone(), None).unwrap() else { panic!() };
        assert_eq!(items.len(), 4);
        assert_eq!(v.sync_status().last_result.as_deref(), Some("confirm"));
        let allowed = v.s3_sync_step(200, store.clone(), None, None, "t".into(), Some(token)).unwrap();
        assert!(matches!(allowed, SyncStep::Upload { .. }));

        // The desktop re-migrated: same device, counters restarted.
        let other = apply_batch(&State::default(), "desk", 1, &[host("x", "New lineage")]).unwrap();
        let foreign = desk_file(&other, 0);
        let err = step(&v, 200, foreign.clone(), None).unwrap_err();
        assert!(matches!(&err, FfiError::Sync { reason, .. } if reason == "lineage"), "{err:?}");
        let old_device = v.inner.lock().unwrap().device_id.clone();
        v.s3_adopt_remote(200, foreign.clone(), Some("\"e9\"".into())).unwrap();
        assert_ne!(v.inner.lock().unwrap().device_id, old_device);
        assert_eq!(v.hosts().iter().map(|h| h.label.as_str()).collect::<Vec<_>>(), vec!["New lineage"]);
        assert!(matches!(step(&v, 200, foreign, None).unwrap(), SyncStep::Done { result: PullResult::Merged { changed: false } }));
        std::fs::remove_dir_all(dir).ok();
    }

    fn drive(v: &Vault, d: DriveDownload) -> Result<SyncStep, FfiError> {
        v.drive_sync_step(d, Some("Phone".into()), "Yutty test".into(), None)
    }

    fn file(bytes: &[u8], sum: &str, others: u32) -> DriveDownload {
        DriveDownload::File { bytes: bytes.to_vec(), checksum: Some(sum.into()), others }
    }

    #[test]
    fn drive_settings_switch_stores_and_round_trip() {
        let dir = tempdir();
        let v = open(&dir);
        assert!(v.save_drive_settings("  ".into(), PasswordChange::Keep).is_err());
        v.save_s3_settings(input(PasswordChange::Set { value: "master".into() })).unwrap();
        assert_eq!(v.sync_status().provider, Some(SyncProvider::S3));
        // A Drive step while S3 is the store is refused.
        assert!(matches!(drive(&v, DriveDownload::Missing), Err(FfiError::Sync { reason, .. }) if reason == "config"));

        // Switching keeps the master password, drops S3's settings.
        v.save_drive_settings("me@example.com".into(), PasswordChange::Keep).unwrap();
        let st = v.sync_status();
        assert_eq!((st.provider, st.configured), (Some(SyncProvider::GoogleDrive), true));
        // S3's settings stay for switching back, but S3 is not in use.
        assert!(v.s3_settings().is_some());
        assert!(v.s3_download_request(false).is_err());
        let d = v.drive_settings().unwrap();
        assert_eq!((d.account.as_str(), d.has_master_password), ("me@example.com", true));
        v.set_sync_upload(true).unwrap();

        // Never creates the file.
        assert!(matches!(drive(&v, DriveDownload::Missing).unwrap(), SyncStep::Done { result: PullResult::NoFile }));
        assert_eq!(v.drive_known_checksum(), None);

        let desk = apply_batch(&State::default(), "desk", 1, &[host("d1", "Desk")]).unwrap();
        let mut store = desk_file(&desk, 0);
        assert!(matches!(drive(&v, file(&store, "m1", 0)).unwrap(), SyncStep::Done { result: PullResult::Merged { changed: true } }));
        assert_eq!(v.drive_known_checksum().as_deref(), Some("m1"));
        assert!(matches!(drive(&v, DriveDownload::Unchanged).unwrap(), SyncStep::Done { result: PullResult::Unchanged }));

        // An edit: unchanged metadata is not enough, the content is needed.
        v.delete_host("d1".into()).unwrap();
        assert!(matches!(drive(&v, DriveDownload::Unchanged).unwrap(), SyncStep::Refetch));
        let SyncStep::Put { body } = drive(&v, file(&store, "m1", 0)).unwrap() else { panic!() };
        assert!(matches!(v.drive_upload_result(401, br#"{"error":{"message":"expired"}}"#.to_vec()),
            Err(FfiError::Sync { reason, detail }) if reason == "credentials" && detail == "expired"));
        assert_eq!(v.drive_upload_result(200, vec![]).unwrap(), UploadOutcome::Stored);
        store = body;
        // Verification reads the content again.
        assert!(matches!(drive(&v, DriveDownload::Unchanged).unwrap(), SyncStep::Refetch));
        assert!(matches!(drive(&v, file(&store, "m2", 0)).unwrap(), SyncStep::Done { result: PullResult::Uploaded }));
        assert_eq!(v.sync_status().pending_changes, Some(false));
        let Remote::V2 { state, .. } = open_remote(Some(&store), "master").unwrap() else { panic!() };
        assert!(yutty_vault::crdt::materialize_payload(&state, 0).unwrap()["hosts"].as_array().unwrap().is_empty());
                // Back to S3 and to Drive again: nothing to retype, the cache is dropped each time.
        v.save_s3_settings(input(PasswordChange::Keep)).unwrap();
        assert_eq!(v.sync_status().provider, Some(SyncProvider::S3));
        assert_eq!(v.drive_settings().map(|d| d.account).as_deref(), Some("me@example.com"));
        v.save_drive_settings("me@example.com".into(), PasswordChange::Keep).unwrap();
        assert_eq!(v.sync_status().provider, Some(SyncProvider::GoogleDrive));
        assert_eq!(v.drive_known_checksum(), None);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn drive_duplicates_merge_but_never_write() {
        let dir = tempdir();
        let v = open(&dir);
        v.save_drive_settings("me@example.com".into(), PasswordChange::Set { value: "master".into() }).unwrap();
        v.set_sync_upload(true).unwrap();
        let desk = apply_batch(&State::default(), "desk", 1, &[host("d1", "Desk")]).unwrap();
        let store = desk_file(&desk, 0);
        // Nothing to write: a duplicate does not matter.
        assert!(matches!(drive(&v, file(&store, "m1", 1)).unwrap(), SyncStep::Done { .. }));
        v.delete_host("d1".into()).unwrap();
        let desk2 = apply_batch(&desk, "desk", 2, &[host("d2", "Desk 2")]).unwrap();
        let err = drive(&v, file(&desk_file(&desk2, 1), "m2", 1)).unwrap_err();
        assert!(matches!(&err, FfiError::Sync { reason, .. } if reason == "duplicate"), "{err:?}");
        // The desktop's new host was still merged in.
        assert_eq!(v.hosts().iter().map(|h| h.label.as_str()).collect::<Vec<_>>(), vec!["Desk 2"]);
        assert_eq!(v.sync_status().last_error_reason.as_deref(), Some("duplicate"));

        // Adopting the remote works the same as for S3.
        let other = apply_batch(&State::default(), "desk", 1, &[host("x", "New lineage")]).unwrap();
        v.drive_adopt_remote(desk_file(&other, 0), Some("m9".into())).unwrap();
        assert_eq!(v.drive_known_checksum().as_deref(), Some("m9"));
        assert_eq!(v.hosts().len(), 1);
        std::fs::remove_dir_all(dir).ok();
    }

    fn dav_input(auth: WebDavAuthType, pw: PasswordChange) -> WebDavSettingsInput {
        WebDavSettingsInput {
            endpoint: " dav.example.com/remote.php/dav/files/me/ ".into(),
            auth_type: auth,
            username: " me ".into(),
            password: PasswordChange::Set { value: "pässwörd".into() },
            token: PasswordChange::Keep,
            master_password: pw,
        }
    }

    fn dav(v: &Vault, status: u16, body: Vec<u8>, etag: Option<&str>) -> Result<SyncStep, FfiError> {
        v.webdav_sync_step(status, body, etag.map(Into::into), Some("Phone".into()), "Yutty test".into(), None)
    }

    #[test]
    fn webdav_settings_and_digest() {
        let dir = tempdir();
        let v = open(&dir);
        let mut bad = dav_input(WebDavAuthType::Basic, PasswordChange::Set { value: "master".into() });
        bad.endpoint = "https://me:pw@dav.example.com/".into();
        assert!(matches!(v.save_webdav_settings(bad), Err(FfiError::Sync { reason, .. }) if reason == "config"));
        assert!(v.webdav_settings().is_none());

        v.save_webdav_settings(dav_input(WebDavAuthType::Digest, PasswordChange::Set { value: "master".into() })).unwrap();
        let st = v.sync_status();
        assert_eq!((st.provider, st.configured), (Some(SyncProvider::WebDav), true));
        let s = v.webdav_settings().unwrap();
        assert_eq!((s.username.as_str(), s.auth_type, s.has_password, s.has_token), ("me", WebDavAuthType::Digest, true, false));
        // Digest: the first request goes without; the 401's challenge is answered.
        let req = v.webdav_download_request(false).unwrap();
        assert_eq!(req.url, "https://dav.example.com/remote.php/dav/files/me/netcatty-vault.json");
        assert!(header(&req, "Authorization").is_none());
        assert_eq!(v.webdav_authorize("GET".into(), req.url.clone(), vec!["Basic realm=\"x\"".into()]).unwrap(), None);
        let challenge = vec!["Digest realm=\"dav\", nonce=\"n1\", qop=\"auth\"".to_string()];
        let auth = v.webdav_authorize("GET".into(), req.url.clone(), challenge.clone()).unwrap().unwrap();
        assert!(auth.starts_with("Digest username=\"me\"") && auth.contains("nc=00000001") && auth.contains("uri=\"/remote.php/dav/files/me/netcatty-vault.json\""));
        // Later requests answer the same challenge with the next count.
        let req = v.webdav_download_request(false).unwrap();
        assert!(header(&req, "Authorization").unwrap().contains("nc=00000002"));
        // Changing the server forgets the challenge; Basic needs none.
        v.save_webdav_settings(dav_input(WebDavAuthType::Basic, PasswordChange::Keep)).unwrap();
        assert_eq!(header(&v.webdav_download_request(false).unwrap(), "Authorization"), Some("Basic bWU6cMOkc3N3w7ZyZA=="));
        assert_eq!(v.webdav_authorize("GET".into(), req.url, challenge).unwrap(), None);
        // Other stores refuse WebDAV calls and the other way round.
        assert!(v.s3_download_request(false).is_err());
        v.save_s3_settings(input(PasswordChange::Keep)).unwrap();
        assert!(v.webdav_download_request(false).is_err());
        assert!(v.webdav_settings().is_some());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn webdav_write_back_round_trip() {
        let dir = tempdir();
        let v = open(&dir);
        v.save_webdav_settings(dav_input(WebDavAuthType::Basic, PasswordChange::Set { value: "master".into() })).unwrap();
        let desk = apply_batch(&State::default(), "desk", 1, &[host("d1", "Desk")]).unwrap();
        // The desktop's in-place fallback may have left the file padded.
        let mut store = desk_file(&desk, 0);
        store.extend_from_slice(&[b' '; 3000]);

        // Read-only first: merges, the ETag is used for 304s.
        assert!(matches!(dav(&v, 200, store.clone(), Some("\"e1\"")).unwrap(), SyncStep::Done { result: PullResult::Merged { changed: true } }));
        assert_eq!(header(&v.webdav_download_request(false).unwrap(), "If-None-Match"), Some("\"e1\""));
        assert!(matches!(dav(&v, 304, vec![], None).unwrap(), SyncStep::Done { result: PullResult::Unchanged }));
        assert!(matches!(dav(&v, 401, b"<html/>".to_vec(), None), Err(FfiError::Sync { reason, .. }) if reason == "credentials"));

        v.set_sync_upload(true).unwrap();
        v.delete_host("d1".into()).unwrap();
        assert!(matches!(dav(&v, 304, vec![], None).unwrap(), SyncStep::Refetch));
        let SyncStep::Upload { request, body, conditional } = dav(&v, 200, store.clone(), Some("\"e1\"")).unwrap() else { panic!() };
        assert!(conditional && request.method == "PUT");
        assert_eq!(header(&request, "If-Match"), Some("\"e1\""));
        assert_eq!(header(&request, "Content-Type"), Some("application/octet-stream"));
        // Padded to the old length, so a non-truncating server leaves no tail.
        assert_eq!(body.len(), store.len());
        assert!(body.ends_with(b"   "));
        // Refused although the file did not change, twice: the server cannot
        // evaluate If-Match, so the next upload goes without.
        assert_eq!(v.webdav_upload_result(412).unwrap(), UploadOutcome::Retry);
        let SyncStep::Upload { request, .. } = dav(&v, 200, store.clone(), Some("\"e1\"")).unwrap() else { panic!() };
        assert_eq!(header(&request, "If-Match"), Some("\"e1\""));
        assert_eq!(v.webdav_upload_result(412).unwrap(), UploadOutcome::Retry);
        let SyncStep::Upload { request, body, conditional } = dav(&v, 200, store.clone(), Some("\"e1\"")).unwrap() else { panic!() };
        assert!(!conditional && header(&request, "If-Match").is_none());
        assert_eq!(v.webdav_upload_result(204).unwrap(), UploadOutcome::Stored);
        store = body;
        // Verification reads it again; a 304 is not trusted after an upload.
        assert!(matches!(dav(&v, 304, vec![], None).unwrap(), SyncStep::Refetch));
        assert!(matches!(dav(&v, 200, store.clone(), Some("\"e2\"")).unwrap(), SyncStep::Done { result: PullResult::Uploaded }));
        let Remote::V2 { state, meta } = open_remote(Some(&store), "master").unwrap() else { panic!() };
        assert_eq!(meta.version, 2);
        assert!(yutty_vault::crdt::materialize_payload(&state, 0).unwrap()["hosts"].as_array().unwrap().is_empty());

        // New settings: If-Match is tried again. A weak ETag cannot be
        // matched, so `*` stands in: replace only an existing file.
        v.save_webdav_settings(WebDavSettingsInput { endpoint: "https://other.example/dav".into(), ..dav_input(WebDavAuthType::Basic, PasswordChange::Keep) }).unwrap();
        dav(&v, 200, store.clone(), Some("W/\"e2\"")).unwrap();
        v.apply(|_| Ok(vec![host("p1", "Phone")])).unwrap();
        let SyncStep::Upload { request, .. } = dav(&v, 200, store.clone(), Some("W/\"e2\"")).unwrap() else { panic!() };
        assert_eq!(header(&request, "If-Match"), Some("*"));
        // A legitimate 412 (another device wrote) does not turn If-Match off.
        assert_eq!(v.webdav_upload_result(412).unwrap(), UploadOutcome::Retry);
        let desk2 = apply_batch(&state, "desk", 2, &[host("d2", "Desk 2")]).unwrap();
        let SyncStep::Upload { request, .. } = dav(&v, 200, desk_file(&desk2, 1), Some("\"e3\"")).unwrap() else { panic!() };
        assert_eq!(header(&request, "If-Match"), Some("\"e3\""));
        // The folder or file vanished meanwhile: stop, never create it.
        assert!(matches!(v.webdav_upload_result(409), Err(FfiError::Sync { reason, .. }) if reason == "noFile"));
        assert!(matches!(dav(&v, 404, vec![], None).unwrap(), SyncStep::Done { result: PullResult::NoFile }));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn concurrent_edits_show_as_conflicts_and_resolve() {
        let dir = tempdir();
        let v = open(&dir);
        v.save_drive_settings("me@example.com".into(), PasswordChange::Set { value: "master".into() }).unwrap();
        let base = apply_batch(&State::default(), "desk", 1, &[host("h1", "Base")]).unwrap();
        assert!(matches!(drive(&v, file(&desk_file(&base, 0), "m0", 0)).unwrap(), SyncStep::Done { .. }));
        assert!(v.conflicts().unwrap().is_empty());

        // Both sides rename the host without seeing the other.
        let set = |label: &str| Mutation::EntityFieldSet {
            collection: "hosts".into(),
            entity_id: "h1".into(),
            field: "label".into(),
            value: json!(label),
        };
        v.apply(|_| Ok(vec![set("Phone")])).unwrap();
        let desk = apply_batch(&base, "desk", 2, &[set("Desk")]).unwrap();
        drive(&v, file(&desk_file(&desk, 1), "m1", 0)).unwrap();

        let list = v.conflicts().unwrap();
        assert_eq!(list.len(), 1);
        let c = &list[0];
        assert_eq!((c.kind, c.collection.as_deref(), c.field.as_deref()), (crate::library::ConflictKind::Field, Some("hosts"), Some("label")));
        let mine = c.choices.iter().find(|k| k.this_device).unwrap();
        assert_eq!(mine.value_json.as_deref(), Some("\"Phone\""));
        assert!(c.choices.iter().any(|k| !k.this_device && k.value_json.as_deref() == Some("\"Desk\"")));

        // A stale key is refused; the right one keeps the phone's value.
        assert!(v.resolve_conflict(c.key.clone(), "nobody:1".into()).is_err());
        v.resolve_conflict(c.key.clone(), mine.dot.clone()).unwrap();
        assert!(v.conflicts().unwrap().is_empty());
        assert_eq!(v.hosts()[0].label, "Phone");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn snippets_are_read_from_the_vault() {
        let dir = tempdir();
        let v = open(&dir);
        let sn = Mutation::EntityUpsert {
            collection: "snippets".into(),
            entity_id: "s1".into(),
            value: json!({"label": "L", "command": "a\nb", "multiLineRunMode": "lineDelay", "package": " ops "}).as_object().unwrap().clone(),
            position: Some(json!(0)),
        };
        v.apply(|_| Ok(vec![sn])).unwrap();
        let list = v.snippets();
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].line_delay, list[0].package.as_deref(), list[0].script), (true, Some("ops"), false));
        assert_eq!(crate::library::snippet_writes(list[0].clone(), true), vec!["a\r", "b\r"]);
        std::fs::remove_dir_all(dir).ok();
    }
}
