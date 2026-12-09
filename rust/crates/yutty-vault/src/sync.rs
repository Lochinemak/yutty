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
    // A restored replica that has written again: same counters, other
    // writes. Our own dots must name the same registers on both sides.
    let ours = |s: &State| s.dot_origins.get(device).cloned().unwrap_or_default();
    let (l, r) = (ours(expected), ours(remote));
    let n = l.len().min(r.len());
    if l[..n] != r[..n] {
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
    if let Some(k) = ["aiSessions", "pluginSidecars", "syncMeta", "knownHosts"].iter().find(|k| payload.contains_key(**k)) {
        return Err(SyncError::SelfCheck(format!("payload carries `{k}`, which lives outside the CRDT")));
    }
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

/// An entity an upload would delete for everyone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deletion {
    pub collection: String,
    pub id: String,
    /// What the user would recognise it by, when the entity has one.
    pub label: Option<String>,
}

/// Entities present on the remote that the merged state no longer shows:
/// the deletions an upload would publish. Callers gate bulk deletions on
/// the user, since the desktop applies remote deletions without asking.
pub fn deletions(remote: &State, expected: &State) -> Result<Vec<Deletion>, CrdtError> {
    let before = crdt::materialize_payload(remote, 0)?;
    let after = crdt::materialize_payload(expected, 0)?;
    let mut out = Vec::new();
    for c in crdt::model::ENTITY_COLLECTIONS {
        let idm = crdt::model::identity_member(c);
        let items = |p: &Map<String, Value>| -> Vec<(String, Option<String>)> {
            p.get(c)
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|o| {
                            let id = o.get(idm)?.as_str()?.to_string();
                            let label = ["label", "name", "title"]
                                .iter()
                                .find_map(|k| o.get(*k)?.as_str().filter(|s| !s.trim().is_empty()))
                                .map(String::from);
                            Some((id, label))
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let kept: Vec<String> = items(&after).into_iter().map(|(id, _)| id).collect();
        out.extend(
            items(&before)
                .into_iter()
                .filter(|(id, _)| !kept.contains(id))
                .map(|(id, label)| Deletion { collection: c.to_string(), id, label }),
        );
    }
    Ok(out)
}

/// More deletions than this in one upload need the user's confirmation.
pub const CONFIRM_DELETIONS_ABOVE: usize = 3;

/// Names a set of deletions, so a confirmation covers exactly that set.
pub fn deletions_token(list: &[Deletion]) -> String {
    use sha2::{Digest, Sha256};
    let mut keys: Vec<String> = list.iter().map(|d| format!("{}\u{0}{}", d.collection, d.id)).collect();
    keys.sort();
    let mut h = Sha256::new();
    for k in keys {
        h.update((k.len() as u64).to_be_bytes());
        h.update(k.as_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// One round of a sync cycle with write-back, after the provider's file
/// was downloaded and opened.
#[derive(Debug)]
pub enum Step {
    /// The provider holds everything the replica has: nothing to upload.
    /// After an upload, this is its verification.
    InSync,
    /// Replace the provider's file with these bytes.
    Upload { bytes: Vec<u8>, deletions: Vec<Deletion> },
    /// The upload would delete more than [`CONFIRM_DELETIONS_ABOVE`]
    /// entities; ask the user, then call again with this token.
    ConfirmDeletions { deletions: Vec<Deletion>, token: String },
    /// No file: never created from here (the desktop owns the first file).
    NoFile,
    /// A schema-1 file: never overwritten from here.
    OldFormat,
}

pub struct StepMeta<'a> {
    pub device_name: Option<&'a str>,
    pub app_version: &'a str,
    pub now_ms: i64,
    /// A token from an earlier [`Step::ConfirmDeletions`] the user accepted.
    pub allowed_deletions: Option<&'a str>,
}

/// Merges the provider's state into the replica's and decides what to do.
/// Returns the merged state to keep (the replica's own if nothing merged).
/// Never uploads over a missing or schema-1 file; every error stops the
/// cycle without uploading.
pub fn step(expected: &State, device: &str, remote: &Remote, password: &str, m: &StepMeta) -> Result<(State, Step), SyncError> {
    let (meta, state) = match remote {
        Remote::Missing => return Ok((expected.clone(), Step::NoFile)),
        Remote::V1 { .. } => return Ok((expected.clone(), Step::OldFormat)),
        Remote::V2 { meta, state } => (meta, state),
    };
    let merged = absorb(expected, device, state)?;
    if !needs_upload(remote, &merged) {
        return Ok((merged, Step::InSync));
    }
    if !dominates(&merged.vector, &state.vector) {
        return Err(SyncError::SelfCheck("merged state does not contain the remote".into()));
    }
    let gone = deletions(state, &merged).map_err(|e| SyncError::SelfCheck(e.to_string()))?;
    if gone.len() > CONFIRM_DELETIONS_ABOVE {
        let token = deletions_token(&gone);
        if m.allowed_deletions != Some(token.as_str()) {
            return Ok((merged, Step::ConfirmDeletions { deletions: gone, token }));
        }
    }
    let bytes = build_upload(
        &merged,
        password,
        &UploadMeta {
            device_id: device,
            device_name: m.device_name,
            app_version: m.app_version,
            previous_version: meta.version,
            now_ms: m.now_ms,
        },
    )?;
    Ok((merged, Step::Upload { bytes, deletions: gone }))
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
        // The restored replica wrote again, further than the remote got.
        let forked = apply_batch(&old, "yut", 3, &[set("z", json!(1)), set("w", json!(1))]).unwrap();
        assert!(matches!(absorb(&forked, "yut", &newer), Err(SyncError::RolledBack { local: 3, remote: 2 })));
        assert!(absorb(&newer, "yut", &old).is_ok());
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
        let d = deletions(&s, &t).unwrap();
        assert_eq!(d, vec![Deletion { collection: "hosts".into(), id: "h1".into(), label: None }]);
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

    fn host(id: &str, label: &str) -> Mutation {
        Mutation::EntityUpsert {
            collection: "hosts".into(),
            entity_id: id.into(),
            value: json!({"label": label, "hostname": "h"}).as_object().unwrap().clone(),
            position: None,
        }
    }

    fn meta(allowed: Option<&str>) -> StepMeta<'_> {
        StepMeta { device_name: Some("Phone"), app_version: "Yutty 0.1", now_ms: 50, allowed_deletions: allowed }
    }

    #[test]
    fn step_uploads_only_what_the_remote_lacks() {
        let desk = apply_batch(&State::default(), "desk", 10, &[host("d1", "D1")]).unwrap();
        let file = upload(&desk, "desk", 4);
        let remote = open_remote(Some(&file), PW).unwrap();

        // Nothing local: in sync after merging.
        let (s, st) = step(&State::default(), "yut", &remote, PW, &meta(None)).unwrap();
        assert!(matches!(st, Step::InSync));
        // A local edit: upload, version + 1, Yutty's meta.
        let mine = apply_batch(&s, "yut", 20, &[host("y1", "Y1")]).unwrap();
        let (merged, st) = step(&mine, "yut", &remote, PW, &meta(None)).unwrap();
        let Step::Upload { bytes, deletions } = st else { panic!("{st:?}") };
        assert!(deletions.is_empty());
        let after = open_remote(Some(&bytes), PW).unwrap();
        let Remote::V2 { meta: m, .. } = &after else { panic!() };
        assert_eq!((m.version, m.device_id.as_str(), m.device_name.as_deref(), m.app_version.as_str()), (6, "yut", Some("Phone"), "Yutty 0.1"));
        assert!(verified(&after, &merged));
        // The upload is its own verification.
        assert!(matches!(step(&merged, "yut", &after, PW, &meta(None)).unwrap().1, Step::InSync));

        // Never creates or replaces a schema-1 file.
        assert!(matches!(step(&mine, "yut", &Remote::Missing, PW, &meta(None)).unwrap().1, Step::NoFile));
    }

    #[test]
    fn bulk_deletions_need_the_exact_confirmation() {
        let hosts: Vec<Mutation> = (0..5).map(|i| host(&format!("h{i}"), &format!("Host {i}"))).collect();
        let desk = apply_batch(&State::default(), "desk", 10, &hosts).unwrap();
        let remote = open_remote(Some(&upload(&desk, "desk", 0)), PW).unwrap();
        let del = |s: &State, ids: &[&str]| {
            let m: Vec<Mutation> = ids.iter().map(|id| Mutation::EntityDelete { collection: "hosts".into(), entity_id: id.to_string() }).collect();
            apply_batch(s, "yut", 20, &m).unwrap()
        };
        let base = absorb(&State::default(), "yut", match &remote { Remote::V2 { state, .. } => state, _ => unreachable!() }).unwrap();

        // Three deletions go through.
        let (_, st) = step(&del(&base, &["h0", "h1", "h2"]), "yut", &remote, PW, &meta(None)).unwrap();
        assert!(matches!(st, Step::Upload { ref deletions, .. } if deletions.len() == 3));
        // Four need confirmation, and only that exact set's token works.
        let four = del(&base, &["h0", "h1", "h2", "h3"]);
        let (_, st) = step(&four, "yut", &remote, PW, &meta(None)).unwrap();
        let Step::ConfirmDeletions { deletions, token } = st else { panic!("{st:?}") };
        assert_eq!(deletions[0].label.as_deref(), Some("Host 0"));
        let five = del(&base, &["h0", "h1", "h2", "h3", "h4"]);
        assert!(matches!(step(&five, "yut", &remote, PW, &meta(Some(&token))).unwrap().1, Step::ConfirmDeletions { .. }));
        assert!(matches!(step(&four, "yut", &remote, PW, &meta(Some(&token))).unwrap().1, Step::Upload { .. }));
    }
}
