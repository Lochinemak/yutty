//! The sync cycle as pure decisions (`docs/protocol/sync-cycle.md`). The
//! caller does the network I/O and persistence; this module says what a
//! downloaded file is, whether it can be merged, whether a provider needs a
//! new file, builds and self-checks that file, and judges verification.
//!
//! Fail-closed throughout: anything unexpected becomes an error that stops
//! uploads to that provider.

use serde_json::{Map, Value};

use crate::crdt::{self, CrdtError, State, build_payload, dominates, merge_states, read_payload_state};
use crate::envelope::{self, EnvelopeError, SyncFileMeta, WriteMeta};
use crate::json::js_eq;

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error(transparent)]
    Envelope(#[from] EnvelopeError),
    #[error("payload is not a JSON object")]
    NotAnObject,
    #[error("unsupported sync schema version {0}")]
    UnsupportedSchema(String),
    #[error("convergent sync envelope is present without schema metadata")]
    EnvelopeWithoutSchema,
    /// The remote file is invalid (validation or snapshot mismatch).
    #[error(transparent)]
    Invalid(CrdtError),
    /// The remote belongs to another lineage (dot reuse, desktop
    /// re-migration). Never overwrite it; adopting it needs the user.
    #[error("remote vault belongs to a different history: {0}")]
    Lineage(CrdtError),
    /// The remote has seen more of our own writes than our replica holds:
    /// the replica was restored or cloned. Rotate the device ID.
    #[error("local replica is behind its own writes on the remote ({remote} > {local})")]
    RolledBack { local: u64, remote: u64 },
    /// A payload this module built failed its own checks. A bug; never upload.
    #[error("self-check failed: {0}")]
    SelfCheck(String),
}

/// What a provider holds.
#[derive(Debug)]
pub enum Remote {
    Missing,
    /// Schema 2, decrypted, hydrated and validated.
    V2 { meta: Box<SyncFileMeta>, state: State },
    /// A plain snapshot (old client or desktop downgrade): a lineage event.
    V1 { meta: Box<SyncFileMeta>, payload: Map<String, Value> },
}

/// Decrypts and classifies a downloaded file. `None` = the provider has no file.
pub fn open_remote(bytes: Option<&[u8]>, password: &str) -> Result<Remote, SyncError> {
    let Some(bytes) = bytes else { return Ok(Remote::Missing) };
    let file = envelope::parse_file(bytes)?;
    let plain = envelope::decrypt(&file, password)?;
    let payload: Value = serde_json::from_slice(&plain).map_err(|_| SyncError::NotAnObject)?;
    let Value::Object(payload) = payload else { return Err(SyncError::NotAnObject) };
    match file.meta.sync_schema_version {
        None if payload.contains_key("convergentSync") => Err(SyncError::EnvelopeWithoutSchema),
        None => Ok(Remote::V1 { meta: Box::new(file.meta), payload }),
        Some(2) => {
            let state = read_payload_state(&payload).map_err(SyncError::Invalid)?;
            Ok(Remote::V2 { meta: Box::new(file.meta), state })
        }
        Some(n) => Err(SyncError::UnsupportedSchema(n.to_string())),
    }
}

/// Folds one provider's state into `expected`, after the rollback check.
pub fn absorb(expected: &State, device: &str, remote: &State) -> Result<State, SyncError> {
    let local = expected.vector.get(device).copied().unwrap_or(0);
    let seen = remote.vector.get(device).copied().unwrap_or(0);
    if seen > local {
        return Err(SyncError::RolledBack { local, remote: seen });
    }
    merge_states(expected, remote).map_err(|e| if e.is_lineage_break() { SyncError::Lineage(e) } else { SyncError::Invalid(e) })
}

/// What a read-only pull did (s3.md §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullOutcome {
    /// The remote was merged; `changed` says whether the replica gained anything.
    Merged { changed: bool },
    /// The provider has no sync file yet.
    NoFile,
    /// The provider holds a schema-1 file: the desktop has not enabled
    /// convergent sync, so there is nothing Yutty may merge.
    OldFormat,
}

/// Downloads never write to the provider. Returns the replica state to keep
/// (unchanged unless merged). Errors leave the replica as it was.
pub fn pull(expected: &State, device: &str, bytes: Option<&[u8]>, password: &str) -> Result<(State, PullOutcome), SyncError> {
    match open_remote(bytes, password)? {
        Remote::Missing => Ok((expected.clone(), PullOutcome::NoFile)),
        Remote::V1 { .. } => Ok((expected.clone(), PullOutcome::OldFormat)),
        Remote::V2 { state, .. } => {
            let merged = absorb(expected, device, &state)?;
            let changed = merged.vector != expected.vector;
            Ok((merged, PullOutcome::Merged { changed }))
        }
    }
}

/// Whether a provider needs a new file. A missing file is never created
/// here and a v1 file is never overwritten: both need the user.
pub fn needs_upload(remote: &Remote, expected: &State) -> bool {
    match remote {
        Remote::V2 { state, .. } => !dominates(&state.vector, &expected.vector),
        Remote::Missing | Remote::V1 { .. } => false,
    }
}

/// After an upload, the provider must hold everything we sent.
pub fn verified(after: &Remote, expected: &State) -> bool {
    matches!(after, Remote::V2 { state, .. } if dominates(&state.vector, &expected.vector))
}

pub struct UploadMeta<'a> {
    pub device_id: &'a str,
    pub device_name: Option<&'a str>,
    pub app_version: &'a str,
    /// `meta.version` of the file being replaced.
    pub previous_version: u64,
    pub now_ms: i64,
}

/// The encrypted file for one provider. `aiSessions`, `pluginSidecars` and
/// `syncMeta` are deliberately absent: the desktop reads absence as
/// "unchanged", while a stale copy would delete its newer items.
pub fn build_upload(expected: &State, password: &str, m: &UploadMeta) -> Result<Vec<u8>, SyncError> {
    let payload = build_payload(expected, m.now_ms, true).map_err(|e| SyncError::SelfCheck(e.to_string()))?;
    let plain = serde_json::to_vec(&Value::Object(payload)).map_err(|e| SyncError::SelfCheck(e.to_string()))?;

    // Read it back exactly as a peer would.
    let reread: Map<String, Value> = serde_json::from_slice(&plain).map_err(|e| SyncError::SelfCheck(e.to_string()))?;
    let state = read_payload_state(&reread).map_err(|e| SyncError::SelfCheck(e.to_string()))?;
    if !js_eq(&crdt::state_to_local_json(&state), &crdt::state_to_local_json(expected)) {
        return Err(SyncError::SelfCheck("payload does not hydrate to the state it was built from".into()));
    }

    let file = envelope::encrypt(
        &plain,
        password,
        WriteMeta {
            version: m.previous_version + 1,
            updated_at: m.now_ms.max(0) as u64,
            device_id: m.device_id.into(),
            device_name: m.device_name.map(Into::into),
            app_version: m.app_version.into(),
            sync_schema_version: Some(2),
        },
    );
    let bytes = envelope::to_bytes(&file);
    let check = envelope::decrypt(&envelope::parse_file(&bytes)?, password)?;
    if check.as_slice() != plain.as_slice() {
        return Err(SyncError::SelfCheck("ciphertext does not decrypt to the payload".into()));
    }
    Ok(bytes)
}

/// Entities present on the remote that the merged state no longer shows:
/// the deletions an upload would publish. Callers gate bulk deletions on
/// the user, since the desktop applies remote deletions without asking.
pub fn deletions(remote: &State, expected: &State) -> Result<Vec<(String, String)>, CrdtError> {
    let before = crdt::materialize_payload(remote, 0)?;
    let after = crdt::materialize_payload(expected, 0)?;
    let mut out = Vec::new();
    for c in crdt::model::ENTITY_COLLECTIONS {
        let idm = crdt::model::identity_member(c);
        let ids = |p: &Map<String, Value>| -> Vec<String> {
            p.get(c)
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|o| o.get(idm)?.as_str().map(String::from)).collect())
                .unwrap_or_default()
        };
        let kept = ids(&after);
        out.extend(ids(&before).into_iter().filter(|id| !kept.contains(id)).map(|id| (c.to_string(), id)));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crdt::{Mutation, apply_batch, materialize_payload};
    use serde_json::json;

    const PW: &str = "pw";

    fn set(path: &str, v: Value) -> Mutation {
        Mutation::SettingSet { path: vec![path.into()], value: v }
    }

    fn upload(state: &State, device: &str, prev: u64) -> Vec<u8> {
        let meta = UploadMeta { device_id: device, device_name: None, app_version: "t", previous_version: prev, now_ms: 1 };
        build_upload(state, PW, &meta).unwrap()
    }

    #[test]
    fn two_writers_converge_through_one_provider() {
        let desk = apply_batch(&State::default(), "desk", 10, &[set("a", json!(1))]).unwrap();
        let mut provider = upload(&desk, "desk", 0);

        // Yutty joins: no replica yet, so it starts from the remote.
        let Remote::V2 { state: remote, .. } = open_remote(Some(&provider), PW).unwrap() else { panic!() };
        let mut yutty = absorb(&State::default(), "yut", &remote).unwrap();
        yutty = apply_batch(&yutty, "yut", 20, &[set("b", json!(2))]).unwrap();
        // The desktop writes concurrently and uploads first.
        let desk2 = apply_batch(&desk, "desk", 21, &[set("c", json!(3))]).unwrap();
        provider = upload(&desk2, "desk", 1);

        // Yutty's round: download, merge, upload, verify.
        let remote = open_remote(Some(&provider), PW).unwrap();
        let Remote::V2 { state: rs, meta } = &remote else { panic!() };
        let expected = absorb(&yutty, "yut", rs).unwrap();
        assert!(needs_upload(&remote, &expected));
        provider = upload(&expected, "yut", meta.version);
        assert!(verified(&open_remote(Some(&provider), PW).unwrap(), &expected));

        let s = materialize_payload(&expected, 0).unwrap();
        assert_eq!(s["settings"], json!({"a": 1, "b": 2, "c": 3}));
        // Nothing new: no upload.
        assert!(!needs_upload(&open_remote(Some(&provider), PW).unwrap(), &expected));
    }

    #[test]
    fn overwritten_upload_is_not_verified() {
        let a = apply_batch(&State::default(), "a", 1, &[set("x", json!(1))]).unwrap();
        let b = apply_batch(&State::default(), "b", 1, &[set("y", json!(1))]).unwrap();
        let provider = upload(&b, "b", 0);
        assert!(!verified(&open_remote(Some(&provider), PW).unwrap(), &a));
    }

    #[test]
    fn restored_replica_is_detected() {
        let old = apply_batch(&State::default(), "yut", 1, &[set("x", json!(1))]).unwrap();
        let newer = apply_batch(&old, "yut", 2, &[set("x", json!(2))]).unwrap();
        // The remote has our counter 2; the restored replica only knows 1.
        assert!(matches!(absorb(&old, "yut", &newer), Err(SyncError::RolledBack { local: 1, remote: 2 })));
    }

    #[test]
    fn lineage_break_is_reported_as_such() {
        let a = apply_batch(&State::default(), "desk", 1, &[set("x", json!(1))]).unwrap();
        let b = apply_batch(&State::default(), "desk", 1, &[set("y", json!(1))]).unwrap();
        assert!(matches!(absorb(&a, "yut", &b), Err(SyncError::Lineage(_))));
    }

    #[test]
    fn missing_and_v1_files_are_never_overwritten() {
        let s = apply_batch(&State::default(), "a", 1, &[set("x", json!(1))]).unwrap();
        assert!(!needs_upload(&Remote::Missing, &s));
        let v1 = envelope::encrypt(br#"{"hosts":[]}"#, PW, WriteMeta {
            version: 3,
            updated_at: 0,
            device_id: "old".into(),
            device_name: None,
            app_version: "1".into(),
            sync_schema_version: None,
        });
        let remote = open_remote(Some(&envelope::to_bytes(&v1)), PW).unwrap();
        assert!(matches!(remote, Remote::V1 { .. }));
        assert!(!needs_upload(&remote, &s));
    }

    #[test]
    fn envelope_without_schema_and_future_schema_fail_closed() {
        let mk = |plain: &[u8], schema| {
            envelope::to_bytes(&envelope::encrypt(plain, PW, WriteMeta {
                version: 1,
                updated_at: 0,
                device_id: "d".into(),
                device_name: None,
                app_version: "1".into(),
                sync_schema_version: schema,
            }))
        };
        assert!(matches!(open_remote(Some(&mk(br#"{"convergentSync":null}"#, None)), PW), Err(SyncError::EnvelopeWithoutSchema)));
        assert!(matches!(open_remote(Some(&mk(b"{}", Some(3))), PW), Err(SyncError::UnsupportedSchema(_))));
        assert!(matches!(open_remote(Some(&mk(b"{}", Some(2))), PW), Err(SyncError::Invalid(_))));
        assert!(open_remote(Some(&mk(b"{}", None)), "wrong").is_err());
    }

    #[test]
    fn deletions_are_listed() {
        let s = apply_batch(&State::default(), "a", 1, &[
            Mutation::EntityUpsert { collection: "hosts".into(), entity_id: "h1".into(), value: Map::new(), position: None },
            Mutation::EntityUpsert { collection: "hosts".into(), entity_id: "h2".into(), value: Map::new(), position: None },
        ]).unwrap();
        let t = apply_batch(&s, "b", 2, &[Mutation::EntityDelete { collection: "hosts".into(), entity_id: "h1".into() }]).unwrap();
        assert_eq!(deletions(&s, &t).unwrap(), vec![("hosts".to_string(), "h1".to_string())]);
    }

    #[test]
    fn read_only_pull() {
        let desk = apply_batch(&State::default(), "desk", 10, &[set("a", json!(1))]).unwrap();
        let file = upload(&desk, "desk", 0);
        // Yutty has its own edit; the pull adds the desktop's and keeps it.
        let mine = apply_batch(&State::default(), "yut", 5, &[set("b", json!(2))]).unwrap();
        let (s, o) = pull(&mine, "yut", Some(&file), PW).unwrap();
        assert_eq!(o, PullOutcome::Merged { changed: true });
        assert_eq!(materialize_payload(&s, 0).unwrap()["settings"], json!({"a": 1, "b": 2}));
        let (_, o) = pull(&s, "yut", Some(&file), PW).unwrap();
        assert_eq!(o, PullOutcome::Merged { changed: false });

        assert_eq!(pull(&mine, "yut", None, PW).unwrap().1, PullOutcome::NoFile);
        assert!(matches!(pull(&mine, "yut", Some(&file), "wrong"), Err(SyncError::Envelope(EnvelopeError::Authentication))));
        // Our own writes on the remote that we no longer hold: refused.
        let rolled = apply_batch(&State::default(), "yut", 1, &[set("x", json!(0)), set("y", json!(0))]).unwrap();
        let file = upload(&rolled, "yut", 0);
        let behind = apply_batch(&State::default(), "yut", 1, &[set("x", json!(0))]).unwrap();
        assert!(matches!(pull(&behind, "yut", Some(&file), PW), Err(SyncError::RolledBack { .. })));
    }
}
