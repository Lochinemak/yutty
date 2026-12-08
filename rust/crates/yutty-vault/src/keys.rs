//! Typed views of the shared `keys` and `identities` collections, and the
//! writes Yutty makes to them. Like hosts, unknown fields are never touched.

use serde_json::{Map, Value, json};

use crate::crdt::Mutation;
use crate::crdt::materialize::materialize_entities;
use crate::crdt::model::{CrdtError, State};
use crate::hosts::{PasswordChange, entity, is_secret_placeholder, next_position};

/// Spacing of the `order` field both apps keep on keys and identities.
const ORDER_STEP: f64 = 1000.0;

fn s(o: &Map<String, Value>, k: &str) -> Option<String> {
    o.get(k).and_then(Value::as_str).map(String::from)
}

fn secret_state(o: &Map<String, Value>, k: &str) -> (bool, bool) {
    match o.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()) {
        Some(v) if is_secret_placeholder(v) => (false, true),
        Some(_) => (true, false),
        None => (false, false),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeyView {
    pub id: String,
    pub label: String,
    pub key_type: String,
    pub key_size: Option<u32>,
    pub public_key: Option<String>,
    /// `key`, `certificate` or `identity`.
    pub category: String,
    /// The private key text is usable on this device.
    pub has_private_key: bool,
    /// The private key is bound to another device (or is a file reference).
    pub private_key_elsewhere: bool,
    pub has_passphrase: bool,
    pub has_certificate: bool,
    /// Hosts and identities that point at this key.
    pub used_by: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IdentityView {
    pub id: String,
    pub label: String,
    pub username: String,
    /// `password`, `key` or `certificate`.
    pub auth_method: String,
    pub key_id: Option<String>,
    pub has_password: bool,
    pub password_elsewhere: bool,
    pub used_by: u32,
}

fn refs(state: &State, collection: &str, field: &str, id: &str) -> u32 {
    materialize_entities(state.collections.get(collection))
        .iter()
        .filter(|o| o.get(field).and_then(Value::as_str) == Some(id))
        .count() as u32
}

pub fn key_views(state: &State) -> Vec<KeyView> {
    materialize_entities(state.collections.get("keys"))
        .iter()
        .filter_map(|o| {
            let id = s(o, "id")?;
            let (has_private_key, elsewhere) = secret_state(o, "privateKey");
            let (has_passphrase, _) = secret_state(o, "passphrase");
            let size = o.get("keySize").and_then(Value::as_f64).filter(|v| v.fract() == 0.0 && *v > 0.0 && *v < 1e6);
            Some(KeyView {
                label: s(o, "label").unwrap_or_default(),
                key_type: s(o, "type").unwrap_or_default(),
                key_size: size.map(|v| v as u32),
                public_key: s(o, "publicKey").filter(|p| !p.is_empty()),
                category: s(o, "category").filter(|c| !c.is_empty()).unwrap_or_else(|| "key".into()),
                has_private_key,
                private_key_elsewhere: elsewhere || (!has_private_key && s(o, "source").as_deref() == Some("reference")),
                has_passphrase,
                has_certificate: o.get("certificate").and_then(Value::as_str).is_some_and(|c| !c.is_empty()),
                used_by: refs(state, "hosts", "identityFileId", &id) + refs(state, "identities", "keyId", &id),
                id,
            })
        })
        .collect()
}

pub fn identity_views(state: &State) -> Vec<IdentityView> {
    materialize_entities(state.collections.get("identities"))
        .iter()
        .filter_map(|o| {
            let id = s(o, "id")?;
            let (has_password, password_elsewhere) = secret_state(o, "password");
            Some(IdentityView {
                label: s(o, "label").unwrap_or_default(),
                username: s(o, "username").unwrap_or_default(),
                auth_method: s(o, "authMethod").filter(|m| !m.is_empty()).unwrap_or_else(|| "password".into()),
                key_id: s(o, "keyId").filter(|k| !k.is_empty()),
                has_password,
                password_elsewhere,
                used_by: refs(state, "hosts", "identityId", &id),
                id,
            })
        })
        .collect()
}

/// The next `order` value: one step past the largest, counting an entity
/// without one as sitting at its (1-based) place times the step.
fn next_order(state: &State, collection: &str) -> f64 {
    materialize_entities(state.collections.get(collection))
        .iter()
        .enumerate()
        .map(|(i, o)| o.get("order").and_then(Value::as_f64).filter(|v| v.is_finite()).unwrap_or((i as f64 + 1.0) * ORDER_STEP))
        .fold(0.0, f64::max)
        + ORDER_STEP
}

/// A key the user imported, already checked by the SSH layer.
#[derive(Debug, Clone)]
pub struct NewKey {
    pub label: String,
    pub key_type: String,
    pub key_size: Option<u32>,
    pub private_key: String,
    pub public_key: Option<String>,
    /// Stored only when `save_passphrase` is set.
    pub passphrase: Option<String>,
    pub save_passphrase: bool,
}

/// Writes for importing a key. An identical private key already in the
/// vault is reused rather than duplicated: returns its ID and no writes.
pub fn import_key(state: &State, key: &NewKey, new_id: &str, now_ms: i64) -> (String, Vec<Mutation>) {
    let text = key.private_key.trim();
    let existing = materialize_entities(state.collections.get("keys")).into_iter().find(|o| {
        o.get("privateKey").and_then(Value::as_str).is_some_and(|p| p.trim() == text)
    });
    if let Some(id) = existing.and_then(|o| s(&o, "id")) {
        return (id, Vec::new());
    }
    let mut v = Map::new();
    v.insert("id".into(), json!(new_id));
    let label = key.label.trim();
    v.insert("label".into(), json!(if label.is_empty() { "Imported Key" } else { label }));
    v.insert("type".into(), json!(key.key_type));
    if let Some(size) = key.key_size {
        v.insert("keySize".into(), json!(size));
    }
    v.insert("privateKey".into(), json!(key.private_key));
    if let Some(p) = key.public_key.as_ref().filter(|p| !p.is_empty()) {
        v.insert("publicKey".into(), json!(p));
    }
    if key.save_passphrase
        && let Some(p) = key.passphrase.as_ref().filter(|p| !p.is_empty())
    {
        v.insert("passphrase".into(), json!(p));
    }
    v.insert("savePassphrase".into(), json!(key.save_passphrase));
    v.insert("source".into(), json!("imported"));
    v.insert("category".into(), json!("key"));
    v.insert("created".into(), json!(now_ms));
    v.insert("order".into(), crate::json::js_number(next_order(state, "keys")));
    let position = next_position(state, "keys");
    let m = Mutation::EntityUpsert { collection: "keys".into(), entity_id: new_id.into(), value: v, position: Some(position) };
    (new_id.to_string(), vec![m])
}

pub fn rename(state: &State, collection: &str, id: &str, label: &str) -> Result<Vec<Mutation>, CrdtError> {
    let current = entity(state, collection, id).ok_or_else(|| CrdtError::Mutation(format!("{collection}/{id} does not exist")))?;
    if current.get("label").and_then(Value::as_str) == Some(label) {
        return Ok(Vec::new());
    }
    Ok(vec![Mutation::EntityFieldSet { collection: collection.into(), entity_id: id.into(), field: "label".into(), value: json!(label) }])
}

/// Deleting something still referenced would leave hosts pointing at
/// nothing, so it is refused; the UI shows the count first.
pub fn delete_key(state: &State, id: &str) -> Result<Vec<Mutation>, CrdtError> {
    if entity(state, "keys", id).is_none() {
        return Ok(Vec::new());
    }
    let used = refs(state, "hosts", "identityFileId", id) + refs(state, "identities", "keyId", id);
    if used > 0 {
        return Err(CrdtError::Mutation(format!("key is used by {used} hosts or identities")));
    }
    Ok(vec![Mutation::EntityDelete { collection: "keys".into(), entity_id: id.into() }])
}

pub fn delete_identity(state: &State, id: &str) -> Result<Vec<Mutation>, CrdtError> {
    if entity(state, "identities", id).is_none() {
        return Ok(Vec::new());
    }
    let used = refs(state, "hosts", "identityId", id);
    if used > 0 {
        return Err(CrdtError::Mutation(format!("identity is used by {used} hosts")));
    }
    Ok(vec![Mutation::EntityDelete { collection: "identities".into(), entity_id: id.into() }])
}

#[derive(Debug, Clone)]
pub struct IdentityInput {
    /// `None` creates one.
    pub id: Option<String>,
    pub label: String,
    pub username: String,
    /// `password`, `key` or `certificate`.
    pub auth_method: String,
    /// Required for `key` and `certificate`; ignored for `password`.
    pub key_id: Option<String>,
    pub password: PasswordChange,
}

pub fn identity_mutations(state: &State, input: &IdentityInput, new_id: &str, now_ms: i64) -> Result<(String, Vec<Mutation>), CrdtError> {
    let method = input.auth_method.as_str();
    if !matches!(method, "password" | "key" | "certificate") {
        return Err(CrdtError::Mutation(format!("unknown identity method {method}")));
    }
    let key_id = if method == "password" { None } else { input.key_id.clone().filter(|k| !k.is_empty()) };
    if method != "password" {
        let k = key_id.as_deref().ok_or_else(|| CrdtError::Mutation("pick a key".into()))?;
        entity(state, "keys", k).ok_or_else(|| CrdtError::Mutation(format!("key {k} does not exist")))?;
    }
    let Some(id) = &input.id else {
        let mut v = Map::new();
        v.insert("id".into(), json!(new_id));
        v.insert("label".into(), json!(input.label));
        v.insert("username".into(), json!(input.username));
        v.insert("authMethod".into(), json!(method));
        if let PasswordChange::Set(p) = &input.password {
            v.insert("password".into(), json!(p));
        }
        if let Some(k) = &key_id {
            v.insert("keyId".into(), json!(k));
        }
        v.insert("created".into(), json!(now_ms));
        v.insert("order".into(), crate::json::js_number(next_order(state, "identities")));
        let position = next_position(state, "identities");
        let m = Mutation::EntityUpsert { collection: "identities".into(), entity_id: new_id.into(), value: v, position: Some(position) };
        return Ok((new_id.to_string(), vec![m]));
    };

    let cur = entity(state, "identities", id).ok_or_else(|| CrdtError::Mutation(format!("identity {id} does not exist")))?;
    let mut out = Vec::new();
    let set = |out: &mut Vec<Mutation>, field: &str, value: Value| {
        if cur.get(field) != Some(&value) {
            out.push(Mutation::EntityFieldSet { collection: "identities".into(), entity_id: id.clone(), field: field.into(), value });
        }
    };
    let del = |out: &mut Vec<Mutation>, field: &str| {
        if cur.contains_key(field) {
            out.push(Mutation::EntityFieldDelete { collection: "identities".into(), entity_id: id.clone(), field: field.into() });
        }
    };
    set(&mut out, "label", json!(input.label));
    set(&mut out, "username", json!(input.username));
    set(&mut out, "authMethod", json!(method));
    match &key_id {
        Some(k) => set(&mut out, "keyId", json!(k)),
        None => del(&mut out, "keyId"),
    }
    match &input.password {
        PasswordChange::Set(p) => set(&mut out, "password", json!(p)),
        PasswordChange::Clear => del(&mut out, "password"),
        PasswordChange::Keep => {}
    }
    Ok((id.clone(), out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crdt::{apply_batch, materialize_payload};

    fn key(pem: &str) -> NewKey {
        NewKey {
            label: "  ".into(),
            key_type: "ED25519".into(),
            key_size: None,
            private_key: pem.into(),
            public_key: Some("ssh-ed25519 AAAA me".into()),
            passphrase: Some("pp".into()),
            save_passphrase: false,
        }
    }

    #[test]
    fn import_reuses_identical_keys_and_follows_order() {
        // A desktop key with an explicit order, one without, and a field Yutty does not know.
        let desk = apply_batch(&State::default(), "desk", 1, &[
            Mutation::EntityUpsert { collection: "keys".into(), entity_id: "k1".into(),
                value: json!({"label": "a", "type": "RSA", "privateKey": "PEM-1\n", "order": 5000, "x": 1}).as_object().unwrap().clone(),
                position: Some(json!(0)) },
            Mutation::EntityUpsert { collection: "keys".into(), entity_id: "k2".into(),
                value: json!({"label": "b", "type": "RSA", "privateKey": "enc:v2:zz"}).as_object().unwrap().clone(),
                position: Some(json!(1)) },
        ]).unwrap();
        let (id, ms) = import_key(&desk, &key("  PEM-1  "), "new", 9);
        assert_eq!((id.as_str(), ms.len()), ("k1", 0));

        let (id, ms) = import_key(&desk, &key("PEM-2"), "new", 9);
        let s = apply_batch(&desk, "yut", 9, &ms).unwrap();
        let p = materialize_payload(&s, 0).unwrap();
        assert_eq!(id, "new");
        assert_eq!(p["keys"][2], json!({"id": "new", "label": "Imported Key", "type": "ED25519", "privateKey": "PEM-2",
            "publicKey": "ssh-ed25519 AAAA me", "savePassphrase": false, "source": "imported", "category": "key",
            "created": 9, "order": 6000}));
        let v = key_views(&s);
        assert!(v[1].private_key_elsewhere && !v[1].has_private_key);
        assert!(v[2].has_private_key && !v[2].has_passphrase);
    }

    #[test]
    fn identities_and_references() {
        let (kid, ms) = import_key(&State::default(), &key("PEM"), "k", 1);
        let s = apply_batch(&State::default(), "yut", 1, &ms).unwrap();
        let input = IdentityInput { id: None, label: "ops".into(), username: "root".into(), auth_method: "key".into(),
            key_id: Some(kid.clone()), password: PasswordChange::Keep };
        let (iid, ms) = identity_mutations(&s, &input, "i", 2).unwrap();
        let s = apply_batch(&s, "yut", 2, &ms).unwrap();
        assert_eq!(key_views(&s)[0].used_by, 1);
        assert!(delete_key(&s, &kid).is_err());

        // Switch to password: keyId goes, password is set, nothing else is written.
        let edit = IdentityInput { id: Some(iid.clone()), auth_method: "password".into(), key_id: None,
            password: PasswordChange::Set("pw".into()), ..input };
        let (_, ms) = identity_mutations(&s, &edit, "", 3).unwrap();
        assert_eq!(ms.len(), 3);
        let s = apply_batch(&s, "yut", 3, &ms).unwrap();
        let i = &identity_views(&s)[0];
        assert!(i.has_password && i.key_id.is_none() && i.auth_method == "password");
        assert!(identity_mutations(&s, &edit, "", 4).unwrap().1.is_empty());

        let s = apply_batch(&s, "yut", 4, &delete_key(&s, &kid).unwrap()).unwrap();
        assert!(key_views(&s).is_empty());
        let s = apply_batch(&s, "yut", 5, &delete_identity(&s, &iid).unwrap()).unwrap();
        assert!(identity_views(&s).is_empty());
    }
}
