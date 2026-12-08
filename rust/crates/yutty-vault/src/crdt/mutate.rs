//! Authoring writes (`docs/protocol/mutations.md`). Every mutation is built
//! from one primitive that replaces a register by a single candidate whose
//! context is the register's whole causal context.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use super::model::*;
use super::validate::validate;

/// One change, in the JSON shape the desktop uses for the same operation so
/// conformance tests can feed identical inputs to both implementations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Mutation {
    #[serde(rename_all = "camelCase")]
    EntityUpsert {
        collection: String,
        entity_id: String,
        value: Map<String, Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        position: Option<Value>,
    },
    #[serde(rename_all = "camelCase")]
    EntityFieldSet { collection: String, entity_id: String, field: String, value: Value },
    #[serde(rename_all = "camelCase")]
    EntityFieldDelete { collection: String, entity_id: String, field: String },
    #[serde(rename_all = "camelCase")]
    EntityDelete { collection: String, entity_id: String },
    SettingSet { path: Vec<String>, value: Value },
    SettingDelete { path: Vec<String> },
    StringEntryAdd {
        collection: String,
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        position: Option<Value>,
    },
    StringEntryDelete { collection: String, value: String },
    ResolveRegister {
        address: AddrJson,
        #[serde(default, deserialize_with = "member_present", skip_serializing_if = "Option::is_none")]
        value: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tombstone: Option<bool>,
    },
}

/// A member that is present, even as `null`.
fn member_present<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum AddrJson {
    #[serde(rename_all = "camelCase")]
    EntityPresence { collection: String, entity_id: String },
    #[serde(rename_all = "camelCase")]
    EntityPosition { collection: String, entity_id: String },
    #[serde(rename_all = "camelCase")]
    EntityField { collection: String, entity_id: String, field: String },
    Setting { path: Vec<String> },
    StringEntryPresence { collection: String, value: String },
    StringEntryPosition { collection: String, value: String },
}

impl From<&AddrJson> for Addr {
    fn from(a: &AddrJson) -> Addr {
        match a {
            AddrJson::EntityPresence { collection, entity_id } => Addr::presence(collection, entity_id),
            AddrJson::EntityPosition { collection, entity_id } => Addr::position(collection, entity_id),
            AddrJson::EntityField { collection, entity_id, field } => Addr::field(collection, entity_id, field),
            AddrJson::Setting { path } => Addr::Setting(path.clone()),
            AddrJson::StringEntryPresence { collection, value } => Addr::entry_presence(collection, value),
            AddrJson::StringEntryPosition { collection, value } => Addr::entry_position(collection, value),
        }
    }
}

/// Applies `mutations` as one batch: all or nothing, validated before and
/// after. `now_ms` is the wall clock for every write in the batch.
pub fn apply_batch(state: &State, device: &str, now_ms: i64, mutations: &[Mutation]) -> Result<State> {
    if device.is_empty() {
        return Err(CrdtError::Mutation("Device ID must not be empty".into()));
    }
    validate(state)?;
    let mut next = state.clone();
    let mut w = Writer { state: &mut next, device, now: now_ms };
    for m in mutations {
        w.apply(m)?;
    }
    validate(&next)?;
    Ok(next)
}

struct Writer<'a> {
    state: &'a mut State,
    device: &'a str,
    now: i64,
}

impl Writer<'_> {
    fn apply(&mut self, m: &Mutation) -> Result<()> {
        match m {
            Mutation::EntityUpsert { collection, entity_id, value, position } => {
                self.upsert(collection, entity_id, value, position.as_ref())
            }
            Mutation::EntityFieldSet { collection, entity_id, field, value } => {
                self.field_set(collection, entity_id, field, value)
            }
            Mutation::EntityFieldDelete { collection, entity_id, field } => self.field_delete(collection, entity_id, field),
            Mutation::EntityDelete { collection, entity_id } => {
                self.ensure_entity(collection, entity_id);
                self.write(&Addr::presence(collection, entity_id), Payload::Tombstone)
            }
            Mutation::SettingSet { path, value } => self.set_setting(path, value),
            Mutation::SettingDelete { path } => self.delete_setting(path),
            Mutation::StringEntryAdd { collection, value, position } => self.add_entry(collection, value, position.as_ref()),
            Mutation::StringEntryDelete { collection, value } => self.delete_entry(collection, value),
            Mutation::ResolveRegister { address, value, tombstone } => self.resolve(address, value.as_ref(), *tombstone),
        }
    }

    /// The write primitive.
    fn write(&mut self, addr: &Addr, payload: Payload) -> Result<()> {
        let context = causal_context(self.state.register(addr));
        let counter = self.state.vector.get(self.device).copied().unwrap_or(0);
        if counter >= MAX_SAFE {
            return Err(CrdtError::Mutation(format!("Device counter exhausted for {}", self.device)));
        }
        let counter = counter + 1;
        let origins = self.state.dot_origins.entry(self.device.to_string()).or_default();
        if origins.len() as u64 != counter - 1 {
            return Err(invalid(format!("dotOrigins.{} is out of step with the vector", self.device)));
        }
        origins.push(addr.id());
        self.state.vector.insert(self.device.to_string(), counter);
        self.state.hlc = self.state.hlc.tick(self.now)?;
        let reg = Register::single(Candidate { dot: Dot::new(self.device, counter), context, hlc: self.state.hlc, payload });
        self.put(addr, reg)
    }

    fn put(&mut self, addr: &Addr, reg: Register) -> Result<()> {
        match addr {
            Addr::Presence { collection, entity } => self.entity_mut(collection, entity).presence = Some(reg),
            Addr::Position { collection, entity } => self.entity_mut(collection, entity).position = Some(reg),
            Addr::Field { collection, entity, field } => {
                self.entity_mut(collection, entity).fields.insert(field.clone(), reg);
            }
            Addr::Setting(path) => {
                self.state.settings.insert(encode_setting_path(path)?, reg);
            }
            Addr::EntryPresence { collection, value } => self.entry_mut(collection, value).presence = Some(reg),
            Addr::EntryPosition { collection, value } => self.entry_mut(collection, value).position = Some(reg),
        }
        Ok(())
    }

    fn entity_mut(&mut self, c: &str, e: &str) -> &mut Entity {
        self.state.collections.entry(c.to_string()).or_default().entry(e.to_string()).or_default()
    }

    fn entry_mut(&mut self, c: &str, v: &str) -> &mut Entry {
        self.state.string_collections.entry(c.to_string()).or_default().entry(v.to_string()).or_default()
    }

    /// Creates the entity if absent; returns whether it was created.
    fn ensure_entity(&mut self, c: &str, e: &str) -> bool {
        let created = self.state.entity(c, e).is_none();
        self.entity_mut(c, e);
        created
    }

    fn upsert(&mut self, c: &str, e: &str, value: &Map<String, Value>, position: Option<&Value>) -> Result<()> {
        if let Some(id) = value.get("id")
            && id.as_str() != Some(e)
        {
            return Err(CrdtError::Mutation("Entity value ID must match its structural ID".into()));
        }
        let created = self.ensure_entity(c, e);
        let presence_addr = Addr::presence(c, e);
        let presence = self.state.register(&presence_addr);
        let mut changed = created || !present(presence) || conflicted(presence);

        let existing: Vec<String> = self.state.entity(c, e).map(|x| x.fields.keys().cloned().collect()).unwrap_or_default();
        let names = sorted_utf16(existing.iter().chain(value.keys().filter(|k| *k != "id")));
        for f in names {
            if f.is_empty() {
                return Err(CrdtError::Mutation("Entity field must not be empty".into()));
            }
            let addr = Addr::field(c, e, &f);
            let reg = self.state.register(&addr);
            match value.get(&f) {
                None => {
                    if present(reg) {
                        self.write(&addr, Payload::Tombstone)?;
                        changed = true;
                    }
                }
                Some(v) => {
                    if reg.is_none() || conflicted(reg) || !equals(reg, v) {
                        self.write(&addr, Payload::Value(v.clone()))?;
                        changed = true;
                    }
                }
            }
        }
        if let Some(p) = position {
            let addr = Addr::position(c, e);
            let reg = self.state.register(&addr);
            if reg.is_none() || conflicted(reg) || !equals(reg, p) {
                self.write(&addr, Payload::Value(p.clone()))?;
                changed = true;
            }
        }
        if changed {
            self.write(&presence_addr, Payload::Value(Value::Bool(true)))?;
        }
        Ok(())
    }

    fn field_set(&mut self, c: &str, e: &str, f: &str, v: &Value) -> Result<()> {
        check_field(f)?;
        self.ensure_entity(c, e);
        let addr = Addr::field(c, e, f);
        let reg = self.state.register(&addr);
        if reg.is_some() && !conflicted(reg) && equals(reg, v) {
            return Ok(());
        }
        self.write(&addr, Payload::Value(v.clone()))?;
        self.write(&Addr::presence(c, e), Payload::Value(Value::Bool(true)))
    }

    fn field_delete(&mut self, c: &str, e: &str, f: &str) -> Result<()> {
        check_field(f)?;
        if self.state.entity(c, e).is_none() {
            return Ok(());
        }
        let addr = Addr::field(c, e, f);
        if !present(self.state.register(&addr)) {
            return Ok(());
        }
        self.write(&addr, Payload::Tombstone)?;
        let presence_addr = Addr::presence(c, e);
        if present(self.state.register(&presence_addr)) {
            self.write(&presence_addr, Payload::Value(Value::Bool(true)))?;
        }
        Ok(())
    }

    fn add_entry(&mut self, c: &str, s: &str, position: Option<&Value>) -> Result<()> {
        if c.is_empty() || s.is_empty() {
            return Err(CrdtError::Mutation("String entries require a collection and a value".into()));
        }
        let created = self.state.entry(c, s).is_none();
        self.entry_mut(c, s);
        let presence_addr = Addr::entry_presence(c, s);
        let presence = self.state.register(&presence_addr);
        let mut changed = created || !present(presence) || conflicted(presence);
        if let Some(p) = position {
            let addr = Addr::entry_position(c, s);
            let reg = self.state.register(&addr);
            if reg.is_none() || conflicted(reg) || !equals(reg, p) {
                self.write(&addr, Payload::Value(p.clone()))?;
                changed = true;
            }
        }
        if changed {
            self.write(&presence_addr, Payload::Value(Value::Bool(true)))?;
        }
        Ok(())
    }

    fn delete_entry(&mut self, c: &str, s: &str) -> Result<()> {
        if c.is_empty() || s.is_empty() {
            return Err(CrdtError::Mutation("String entries require a collection and a value".into()));
        }
        let addr = Addr::entry_presence(c, s);
        if !present(self.state.register(&addr)) {
            return Ok(());
        }
        self.write(&addr, Payload::Tombstone)
    }

    fn set_setting(&mut self, path: &[String], v: &Value) -> Result<()> {
        self.tombstone_related(path, true)?;
        let addr = Addr::Setting(path.to_vec());
        let reg = self.state.register(&addr);
        if reg.is_some() && !conflicted(reg) && equals(reg, v) {
            return Ok(());
        }
        self.write(&addr, Payload::Value(v.clone()))
    }

    fn delete_setting(&mut self, path: &[String]) -> Result<()> {
        self.tombstone_related(path, false)?;
        let addr = Addr::Setting(path.to_vec());
        let reg = self.state.register(&addr);
        if let Some(r) = reg
            && !r.conflicted()
            && r.winner().is_tombstone()
        {
            return Ok(());
        }
        self.write(&addr, Payload::Tombstone)
    }

    fn tombstone_related(&mut self, path: &[String], include_ancestors: bool) -> Result<()> {
        let own = encode_setting_path(path)?;
        for k in sorted_utf16(self.state.settings.keys()) {
            if k == own {
                continue;
            }
            let other = decode_setting_path(&k)?;
            let related = other.starts_with(path) || (include_ancestors && path.starts_with(&other));
            if related && present(self.state.settings.get(&k)) {
                self.write(&Addr::Setting(other), Payload::Tombstone)?;
            }
        }
        Ok(())
    }

    fn resolve(&mut self, address: &AddrJson, value: Option<&Value>, tombstone: Option<bool>) -> Result<()> {
        let addr = Addr::from(address);
        if self.state.register(&addr).is_none() {
            return Err(CrdtError::Mutation("Cannot resolve a register that does not exist".into()));
        }
        let tomb = tombstone == Some(true);
        if tomb == value.is_some() {
            return Err(CrdtError::Mutation("A resolution needs exactly one of value or tombstone".into()));
        }
        match (&addr, value) {
            (Addr::Setting(p), Some(v)) => self.set_setting(p, v),
            (Addr::Setting(p), None) => self.delete_setting(p),
            (_, Some(v)) => self.write(&addr, Payload::Value(v.clone())),
            (_, None) => self.write(&addr, Payload::Tombstone),
        }
    }
}

fn check_field(f: &str) -> Result<()> {
    if f.is_empty() || f == "id" {
        return Err(CrdtError::Mutation("Entity IDs are structural and cannot be field registers".into()));
    }
    Ok(())
}
