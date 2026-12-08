//! Read-only sync from S3 (M3). Settings, the master password and the last
//! result live in the replica's device-local area, sealed with it; they
//! never enter the shared state. Kotlin sends the signed request and hands
//! the response back, so the secret key and master password stay here.

use serde_json::{Map, Value, json};
use yutty_vault::crdt::merge_states;
use yutty_vault::envelope::EnvelopeError;
use yutty_vault::s3::{self, Download, S3Config, S3Error};
use yutty_vault::sync::{self, PullOutcome, SyncError};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PullResult {
    /// Merged; `changed` says whether anything new arrived.
    Merged { changed: bool },
    /// Same file as last time (`304`).
    Unchanged,
    /// No sync file at this location yet.
    NoFile,
    /// The desktop has not enabled convergent sync (schema 1 file).
    OldFormat,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SyncStatus {
    pub configured: bool,
    pub last_attempt_ms: Option<i64>,
    pub last_success_ms: Option<i64>,
    /// `merged`, `unchanged`, `noFile`, `oldFormat` or `error`.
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

fn from_sync(e: SyncError) -> FfiError {
    match e {
        SyncError::Envelope(EnvelopeError::Authentication) => sync_err("password", "wrong master password"),
        SyncError::Lineage(e) => sync_err("lineage", e),
        e @ SyncError::RolledBack { .. } => sync_err("rollback", e),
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

fn record(sec: &mut Map<String, Value>, now: i64, result: Result<&str, &FfiError>) {
    let mut st = sec.get("status").and_then(Value::as_object).cloned().unwrap_or_default();
    st.insert("at".into(), json!(now));
    match result {
        Ok(kind) => {
            st.insert("result".into(), json!(kind));
            st.insert("successAt".into(), json!(now));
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
            let mut changed = c != old;
            match input.master_password {
                PasswordChange::Keep => {}
                PasswordChange::Set { value } => {
                    changed |= text(&sec, "masterPassword").as_deref() != Some(value.as_str());
                    sec.insert("masterPassword".into(), json!(value));
                }
                PasswordChange::Clear => changed |= sec.remove("masterPassword").is_some(),
            }
            sec.insert("s3".into(), Value::Object(c));
            if changed {
                sec.remove("etag");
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
            configured: config(&sec).is_some() && text(&sec, "masterPassword").is_some(),
            last_attempt_ms: st.get("at").and_then(Value::as_i64),
            last_success_ms: st.get("successAt").and_then(Value::as_i64),
            last_result: text(&st, "result"),
            last_error_reason: text(&st, "reason"),
            last_error: text(&st, "error"),
        }
    }

    /// The signed `GET` for the sync file, conditional on the last `ETag`
    /// unless `force`.
    pub fn s3_download_request(&self, force: bool) -> Result<HttpRequest, FfiError> {
        let r = self.inner.lock().unwrap();
        let sec = section(&r.local);
        let c = config(&sec).ok_or_else(|| sync_err("config", "S3 is not set up"))?;
        let etag = if force { None } else { text(&sec, "etag") };
        let req = s3::download_request(&c, now_ms() / 1000, etag.as_deref()).map_err(from_s3)?;
        Ok(HttpRequest {
            method: req.method,
            url: req.url,
            headers: req.headers.into_iter().map(|(name, value)| HttpHeader { name, value }).collect(),
        })
    }

    /// Reads the response to [`Vault::s3_download_request`] and merges the
    /// file into the replica. Never produces anything to upload. CPU-bound
    /// (key derivation): call off the main thread. Errors are recorded in
    /// the status and leave the vault as it was.
    pub fn apply_s3_download(&self, status: u16, body: Vec<u8>, etag: Option<String>) -> Result<PullResult, FfiError> {
        let now = now_ms();
        let result = self.pull(status, body);
        let etag = etag.filter(|e| !e.is_empty());
        self.update(|r| {
            let mut sec = section(&r.local);
            match &result {
                Ok((state, outcome)) => {
                    if let Some(remote) = state {
                        // Merge into the current replica: edits made while
                        // the file was being decrypted are kept.
                        r.state = merge_states(&r.state, remote).map_err(vault_err)?;
                    }
                    match (outcome, &etag) {
                        (PullResult::Merged { .. } | PullResult::OldFormat, Some(e)) => {
                            sec.insert("etag".into(), json!(e));
                        }
                        (PullResult::NoFile, _) => {
                            sec.remove("etag");
                        }
                        _ => {}
                    }
                    let kind = match outcome {
                        PullResult::Merged { .. } => "merged",
                        PullResult::Unchanged => "unchanged",
                        PullResult::NoFile => "noFile",
                        PullResult::OldFormat => "oldFormat",
                    };
                    record(&mut sec, now, Ok(kind));
                }
                Err(e) => record(&mut sec, now, Err(e)),
            }
            r.local.insert(LOCAL_KEY.into(), Value::Object(sec));
            Ok(())
        })?;
        result.map(|(_, o)| o)
    }
}

impl Vault {
    /// The decision, without holding the replica lock during key derivation.
    fn pull(&self, status: u16, body: Vec<u8>) -> Result<(Option<yutty_vault::crdt::State>, PullResult), FfiError> {
        let download = s3::classify_download(status, body).map_err(from_s3)?;
        let bytes = match download {
            Download::Unchanged => return Ok((None, PullResult::Unchanged)),
            Download::Missing => None,
            Download::File(b) => Some(b),
        };
        let (expected, device, password) = {
            let r = self.inner.lock().unwrap();
            let pw = text(&section(&r.local), "masterPassword").ok_or_else(|| sync_err("config", "no master password"))?;
            (r.state.clone(), r.device_id.clone(), Zeroizing::new(pw))
        };
        let (state, outcome) = sync::pull(&expected, &device, bytes.as_deref(), &password).map_err(from_sync)?;
        Ok(match outcome {
            PullOutcome::Merged { changed } => (Some(state), PullResult::Merged { changed }),
            PullOutcome::NoFile => (None, PullResult::NoFile),
            PullOutcome::OldFormat => (None, PullResult::OldFormat),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yutty_vault::crdt::{Mutation, State, apply_batch};
    use yutty_vault::replica::new_device_id;
    use yutty_vault::sync::{UploadMeta, build_upload};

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

    #[test]
    fn settings_requests_and_pulls() {
        let dir = std::env::temp_dir().join(format!("yutty-sync-{}", new_device_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("vault.bin").to_string_lossy().into_owned();
        let v = Vault::open(path.clone(), vec![5u8; 32], "i".into()).unwrap();
        assert!(!v.sync_status().configured);
        assert!(v.s3_download_request(false).is_err());

        v.save_s3_settings(input(PasswordChange::Set { value: "master".into() })).unwrap();
        let s = v.s3_settings().unwrap();
        assert!(s.has_secret && s.has_master_password && !s.has_session_token && s.prefix.as_deref() == Some("/team/"));
        let req = v.s3_download_request(false).unwrap();
        assert_eq!(req.url, "http://10.0.2.2:9000/vault/team/netcatty-vault.json");
        assert!(req.headers.iter().any(|h| h.name == "authorization"));

        // A desktop file with one host.
        let desk = apply_batch(&State::default(), "desk", 1, &[Mutation::EntityUpsert {
            collection: "hosts".into(),
            entity_id: "d1".into(),
            value: json!({"label": "Desk", "hostname": "h"}).as_object().unwrap().clone(),
            position: Some(json!(0)),
        }]).unwrap();
        let meta = UploadMeta { device_id: "desk", device_name: None, app_version: "t", previous_version: 0, now_ms: 1 };
        let file = build_upload(&desk, "master", &meta).unwrap();

        assert_eq!(v.apply_s3_download(200, file.clone(), Some("\"e1\"".into())).unwrap(), PullResult::Merged { changed: true });
        assert_eq!(v.hosts()[0].label, "Desk");
        let st = v.sync_status();
        assert_eq!((st.last_result.as_deref(), st.last_success_ms.is_some()), (Some("merged"), true));
        // The ETag is sent next time; a 304 changes nothing.
        let req = v.s3_download_request(false).unwrap();
        assert!(req.headers.iter().any(|h| h.name == "if-none-match" && h.value == "\"e1\""));
        assert!(!v.s3_download_request(true).unwrap().headers.iter().any(|h| h.name == "if-none-match"));
        assert_eq!(v.apply_s3_download(304, vec![], None).unwrap(), PullResult::Unchanged);

        // A wrong password is an error, recorded, and merges nothing.
        v.save_s3_settings(input(PasswordChange::Set { value: "nope".into() })).unwrap();
        assert!(!v.s3_download_request(false).unwrap().headers.iter().any(|h| h.name == "if-none-match"));
        let err = v.apply_s3_download(200, file, None).unwrap_err();
        assert!(matches!(&err, FfiError::Sync { reason, .. } if reason == "password"), "{err:?}");
        let st = v.sync_status();
        assert_eq!((st.last_result.as_deref(), st.last_error_reason.as_deref()), (Some("error"), Some("password")));
        assert!(st.last_success_ms.is_some());
        assert!(matches!(v.apply_s3_download(403, b"<Error><Message>denied</Message></Error>".to_vec(), None),
            Err(FfiError::Sync { reason, .. }) if reason == "credentials"));
        assert_eq!(v.apply_s3_download(404, vec![], None).unwrap(), PullResult::NoFile);
        drop(v);

        // Everything survives reopening; clearing forgets it.
        let v = Vault::open(path, vec![5u8; 32], "i".into()).unwrap();
        assert!(v.sync_status().configured && v.hosts().len() == 1);
        v.clear_sync().unwrap();
        assert!(v.s3_settings().is_none() && v.hosts().len() == 1);
        std::fs::remove_dir_all(dir).ok();
    }
}
