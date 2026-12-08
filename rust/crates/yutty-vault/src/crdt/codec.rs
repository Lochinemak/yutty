//! JSON ⇄ [`State`]: the `convergentSync` envelope inside a payload
//! (hydration and compaction, `materialize.md` §5–6) and the local replica
//! form (every value inline, plus `"schemaVersion": 2`).

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::materialize::{materialize_payload, snapshot_matches};
use super::model::*;
use super::validate::validate;
use crate::json::{as_f64, js_eq};

pub const ENCODING: &str = "materialized-winner-v1";

/// Where `"materialized": true` values come from while parsing.
enum Source<'a> {
    /// Local replica: compaction is not allowed.
    Inline,
    /// An envelope: values come from the payload's snapshot.
    Snapshot(&'a Map<String, Value>),
}

// ---------------------------------------------------------------- reading

/// Reads, hydrates and fully checks the `convergentSync` member of a
/// decrypted payload, including the snapshot-equals-materialization rule.
pub fn read_payload_state(payload: &Map<String, Value>) -> Result<State> {
    let env = payload.get("convergentSync").and_then(Value::as_object).ok_or_else(|| invalid("Unsupported convergent sync envelope"))?;
    if env.get("schemaVersion").and_then(Value::as_f64) != Some(2.0) || env.get("encoding").and_then(Value::as_str) != Some(ENCODING) {
        return Err(invalid("Unsupported convergent sync envelope"));
    }
    let st = env.get("state").and_then(Value::as_object).ok_or_else(|| invalid("Convergent sync envelope state is invalid"))?;
    let state = parse_state(st, &Source::Snapshot(payload))?;
    validate(&state)?;
    let expected = materialize_payload(&state, 0)?;
    if !snapshot_matches(payload, &expected) {
        return Err(invalid("Convergent envelope does not match its materialized v1 snapshot"));
    }
    Ok(state)
}

/// Reads a local replica written by [`state_to_local_json`].
pub fn read_local_state(v: &Value) -> Result<State> {
    let obj = v.as_object().ok_or_else(|| invalid("replica is not an object"))?;
    if obj.get("schemaVersion").and_then(Value::as_f64) != Some(2.0) {
        return Err(invalid("Expected convergent sync schema version 2"));
    }
    let state = parse_state(obj, &Source::Inline)?;
    validate(&state)?;
    Ok(state)
}

fn obj(v: Option<&Value>, err: impl FnOnce() -> String) -> Result<&Map<String, Value>> {
    v.and_then(Value::as_object).ok_or_else(|| invalid(err()))
}

/// An optional map member: absent reads as empty, anything but an object fails.
fn opt_obj<'a>(m: &'a Map<String, Value>, key: &str) -> Result<Option<&'a Map<String, Value>>> {
    match m.get(key) {
        None => Ok(None),
        Some(Value::Object(o)) => Ok(Some(o)),
        Some(_) => Err(invalid("Collections, settings, and stringCollections must be objects")),
    }
}

fn safe_int(v: Option<&Value>, min: u64) -> Option<u64> {
    let n = as_f64(v?.as_number()?);
    (n.fract() == 0.0 && n >= min as f64 && n <= MAX_SAFE as f64).then_some(n as u64)
}

fn parse_state(st: &Map<String, Value>, src: &Source) -> Result<State> {
    let mut state = State::default();
    for (d, n) in obj(st.get("vector"), || "vector must be an object".into())? {
        let n = safe_int(Some(n), 1).ok_or_else(|| invalid(format!("vector.{d} must be a positive integer")))?;
        state.vector.insert(d.clone(), n);
    }
    for (d, m) in obj(st.get("dotOrigins"), || "dotOrigins must be an object".into())? {
        let m = m.as_object().ok_or_else(|| invalid(format!("dotOrigins.{d} must be an object")))?;
        let n = state.vector.get(d).copied().unwrap_or(0) as usize;
        if m.len() != n {
            return Err(invalid(format!("dotOrigins.{d} must cover every counter in the state vector")));
        }
        let mut origins = Vec::with_capacity(n);
        for k in 1..=n {
            let rid = m.get(&k.to_string()).and_then(Value::as_str).filter(|s| !s.is_empty());
            origins.push(rid.ok_or_else(|| invalid(format!("dotOrigins.{d}.{k} must contain a register identity")))?.to_string());
        }
        state.dot_origins.insert(d.clone(), origins);
    }
    state.hlc = parse_hlc(st.get("hlc"), "hlc")?;

    if let Some(cols) = opt_obj(st, "collections")? {
        for (c, col) in cols {
            let ents = col
                .as_object()
                .filter(|_| is_entity_collection(c))
                .and_then(|o| o.get("entities"))
                .and_then(Value::as_object)
                .ok_or_else(|| invalid(format!("Unsupported or invalid convergent collection: {c}")))?;
            let mut out = BTreeMap::new();
            for (e, ent) in ents {
                let ent = ent.as_object().ok_or_else(|| invalid(format!("Invalid convergent entity: {c}/{e}")))?;
                let fields = obj(ent.get("fields"), || format!("Invalid convergent entity: {c}/{e}"))?;
                let label = format!("{c}/{e}");
                let presence = parse_register(ent.get("presence"), &format!("{label} presence"), &Lookup::Presence, src)?;
                let position = match ent.get("position") {
                    Some(p) if !is_falsy(p) => Some(parse_register(Some(p), &format!("{label} position"), &Lookup::Position, src)?),
                    _ => None,
                };
                let mut fmap = BTreeMap::new();
                for (f, r) in fields {
                    let lookup = Lookup::Field { collection: c, entity: e, field: f };
                    fmap.insert(f.clone(), parse_register(Some(r), &format!("{label} field {f}"), &lookup, src)?);
                }
                out.insert(e.clone(), Entity { presence: Some(presence), position, fields: fmap });
            }
            state.collections.insert(c.clone(), out);
        }
    }
    if let Some(settings) = opt_obj(st, "settings")? {
        for (k, r) in settings {
            let path = decode_setting_path(k)?;
            state.settings.insert(k.clone(), parse_register(Some(r), &format!("setting {k}"), &Lookup::Setting(&path), src)?);
        }
    }
    if let Some(cols) = opt_obj(st, "stringCollections")? {
        for (c, col) in cols {
            let entries = col
                .as_object()
                .filter(|_| is_string_collection(c))
                .and_then(|o| o.get("entries"))
                .and_then(Value::as_object)
                .ok_or_else(|| invalid(format!("Unsupported or invalid convergent string collection: {c}")))?;
            let mut out = BTreeMap::new();
            for (s, ent) in entries {
                let ent = ent.as_object().ok_or_else(|| invalid(format!("Invalid convergent string entry: {c}/{s}")))?;
                let label = format!("{c}/{s}");
                let presence = parse_register(ent.get("presence"), &format!("{label} presence"), &Lookup::Presence, src)?;
                let position = match ent.get("position") {
                    Some(p) if !is_falsy(p) => Some(parse_register(Some(p), &format!("{label} position"), &Lookup::Position, src)?),
                    _ => None,
                };
                out.insert(s.clone(), Entry { presence: Some(presence), position });
            }
            state.string_collections.insert(c.clone(), out);
        }
    }
    Ok(state)
}

/// JavaScript truthiness, for the desktop's "falsy position means none".
fn is_falsy(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Bool(b) => !b,
        Value::Number(n) => as_f64(n) == 0.0,
        Value::String(s) => s.is_empty(),
        _ => false,
    }
}

fn parse_hlc(v: Option<&Value>, label: &str) -> Result<Hlc> {
    let o = obj(v, || format!("{label} must be an object"))?;
    let wall = safe_int(o.get("wallTime"), 0).ok_or_else(|| invalid(format!("{label}.wallTime must be a non-negative integer")))?;
    let logical = safe_int(o.get("logical"), 0).ok_or_else(|| invalid(format!("{label}.logical must be a non-negative integer")))?;
    Ok(Hlc { wall, logical })
}

fn parse_dot(v: &Value, label: &str) -> Result<Dot> {
    let o = v.as_object().ok_or_else(|| invalid(format!("{label} must be a dot")))?;
    let device = o.get("deviceId").and_then(Value::as_str).filter(|s| !s.is_empty());
    let device = device.ok_or_else(|| invalid(format!("{label}.deviceId must not be empty")))?;
    let counter = safe_int(o.get("counter"), 1).ok_or_else(|| invalid(format!("{label}.counter must be a positive integer")))?;
    Ok(Dot::new(device, counter))
}

enum Lookup<'a> {
    Presence,
    Position,
    Field { collection: &'a str, entity: &'a str, field: &'a str },
    Setting(&'a [String]),
}

fn parse_register(v: Option<&Value>, label: &str, lookup: &Lookup, src: &Source) -> Result<Register> {
    let cands = v
        .and_then(Value::as_object)
        .and_then(|o| o.get("candidates"))
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or_else(|| invalid(format!("{label} has no candidates")))?;
    let mut out = Vec::with_capacity(cands.len());
    for c in cands {
        let c = c.as_object().ok_or_else(|| invalid(format!("{label} must contain a dot")))?;
        let dot = parse_dot(c.get("dot").unwrap_or(&Value::Null), &format!("{label}.dot"))?;
        let context = c
            .get("context")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid(format!("{label}.context must be an array of dots")))?
            .iter()
            .enumerate()
            .map(|(i, d)| parse_dot(d, &format!("{label}.context[{i}]")))
            .collect::<Result<Vec<_>>>()?;
        let hlc = parse_hlc(c.get("hlc"), &format!("{label}.hlc"))?;
        let tombstone = match c.get("tombstone") {
            None | Some(Value::Bool(false)) => false,
            Some(Value::Bool(true)) => true,
            Some(_) => return Err(invalid(format!("{label} has an invalid tombstone marker"))),
        };
        let materialized = match c.get("materialized") {
            None => false,
            Some(Value::Bool(true)) => true,
            Some(_) => return Err(invalid(format!("{label} has an invalid materialized marker"))),
        };
        let payload = if tombstone {
            if materialized || c.contains_key("value") {
                return Err(invalid(format!("{label} tombstone contains a value marker")));
            }
            Payload::Tombstone
        } else if materialized {
            if c.contains_key("value") {
                return Err(invalid(format!("{label} cannot reconstruct its materialized value")));
            }
            let v = reconstruct(lookup, src).ok_or_else(|| invalid(format!("{label} cannot reconstruct its materialized value")))??;
            Payload::Value(v)
        } else {
            Payload::Value(c.get("value").cloned().ok_or_else(|| invalid(format!("{label} is missing a JSON value")))?)
        };
        out.push(Candidate { dot, context, hlc, payload });
    }
    let mut reg = Register { candidates: out };
    reg.sort();
    Ok(reg)
}

/// The value a compacted candidate stands for. `None`: nothing to take it
/// from; `Some(Err)`: the snapshot itself is malformed.
fn reconstruct(lookup: &Lookup, src: &Source) -> Option<Result<Value>> {
    let Source::Snapshot(p) = src else { return None };
    match lookup {
        Lookup::Presence => Some(Ok(Value::Bool(true))),
        Lookup::Position => None,
        Lookup::Field { collection, entity, field } => {
            let idm = identity_member(collection);
            for el in p.get(*collection)?.as_array()? {
                let Some(id) = el.as_object().and_then(|o| o.get(idm)).and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                    return Some(Err(invalid(format!("{collection} contains an entity without a stable identifier"))));
                };
                if id == *entity {
                    return el.get(*field).cloned().map(Ok);
                }
            }
            None
        }
        Lookup::Setting(path) => {
            let mut node = p.get("settings")?;
            for seg in path.iter() {
                node = node.as_object()?.get(seg)?;
            }
            Some(Ok(node.clone()))
        }
    }
}

// ---------------------------------------------------------------- writing

fn dot_json(d: &Dot) -> Value {
    let mut m = Map::new();
    m.insert("deviceId".into(), Value::String(d.device.clone()));
    m.insert("counter".into(), Value::from(d.counter));
    Value::Object(m)
}

fn hlc_json(h: Hlc) -> Value {
    let mut m = Map::new();
    m.insert("wallTime".into(), Value::from(h.wall));
    m.insert("logical".into(), Value::from(h.logical));
    Value::Object(m)
}

/// `compact`: the snapshot value this register's winner may point at.
fn register_json(reg: &Register, compact: Option<&Value>) -> Value {
    let winner = reg.winner();
    let mut cands: Vec<&Candidate> = reg.candidates.iter().collect();
    cands.sort_by(|a, b| cmp_dot(&a.dot, &b.dot));
    let list = cands
        .into_iter()
        .map(|c| {
            let mut ctx: Vec<&Dot> = c.context.iter().collect();
            ctx.sort_by(|a, b| cmp_dot(a, b));
            let mut m = Map::new();
            m.insert("dot".into(), dot_json(&c.dot));
            m.insert("context".into(), Value::Array(ctx.into_iter().map(dot_json).collect()));
            m.insert("hlc".into(), hlc_json(c.hlc));
            match &c.payload {
                Payload::Tombstone => {
                    m.insert("tombstone".into(), Value::Bool(true));
                }
                Payload::Value(v) => {
                    let is_winner = std::ptr::eq(c, winner);
                    if is_winner && compact.is_some_and(|s| js_eq(s, v)) {
                        m.insert("materialized".into(), Value::Bool(true));
                    } else {
                        m.insert("value".into(), v.clone());
                    }
                }
            }
            Value::Object(m)
        })
        .collect();
    let mut m = Map::new();
    m.insert("candidates".into(), Value::Array(list));
    Value::Object(m)
}

fn state_json(state: &State, snapshot: Option<&Map<String, Value>>) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("vector".into(), Value::Object(state.vector.iter().map(|(d, n)| (d.clone(), Value::from(*n))).collect()));
    let origins = state
        .dot_origins
        .iter()
        .map(|(d, list)| {
            let m: Map<String, Value> =
                list.iter().enumerate().map(|(i, rid)| ((i + 1).to_string(), Value::String(rid.clone()))).collect();
            (d.clone(), Value::Object(m))
        })
        .collect();
    out.insert("dotOrigins".into(), Value::Object(origins));
    out.insert("hlc".into(), hlc_json(state.hlc));

    let mut cols = Map::new();
    for (c, ents) in &state.collections {
        let idm = identity_member(c);
        let snap_rows: BTreeMap<&str, &Map<String, Value>> = snapshot
            .and_then(|p| p.get(c.as_str()))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_object)
                    .filter_map(|o| o.get(idm).and_then(Value::as_str).map(|id| (id, o)))
                    .collect()
            })
            .unwrap_or_default();
        let mut em = Map::new();
        for (e, ent) in ents {
            let row = snap_rows.get(e.as_str());
            let mut m = Map::new();
            if let Some(r) = &ent.presence {
                m.insert("presence".into(), register_json(r, None));
            }
            if let Some(r) = &ent.position {
                m.insert("position".into(), register_json(r, None));
            }
            let fields = ent.fields.iter().map(|(f, r)| (f.clone(), register_json(r, row.and_then(|o| o.get(f))))).collect();
            m.insert("fields".into(), Value::Object(fields));
            em.insert(e.clone(), Value::Object(m));
        }
        let mut cm = Map::new();
        cm.insert("entities".into(), Value::Object(em));
        cols.insert(c.clone(), Value::Object(cm));
    }
    out.insert("collections".into(), Value::Object(cols));

    let snap_settings = snapshot.and_then(|p| p.get("settings"));
    let settings = state
        .settings
        .iter()
        .map(|(k, r)| {
            let at = decode_setting_path(k).ok().and_then(|path| {
                let mut node = snap_settings?;
                for seg in &path {
                    node = node.as_object()?.get(seg)?;
                }
                Some(node)
            });
            (k.clone(), register_json(r, at))
        })
        .collect();
    out.insert("settings".into(), Value::Object(settings));

    let mut scols = Map::new();
    for (c, entries) in &state.string_collections {
        let mut em = Map::new();
        for (s, ent) in entries {
            let mut m = Map::new();
            if let Some(r) = &ent.presence {
                m.insert("presence".into(), register_json(r, None));
            }
            if let Some(r) = &ent.position {
                m.insert("position".into(), register_json(r, None));
            }
            em.insert(s.clone(), Value::Object(m));
        }
        let mut cm = Map::new();
        cm.insert("entries".into(), Value::Object(em));
        scols.insert(c.clone(), Value::Object(cm));
    }
    out.insert("stringCollections".into(), Value::Object(scols));
    out
}

/// The local replica form: every value inline.
pub fn state_to_local_json(state: &State) -> Value {
    let mut m = state_json(state, None);
    m.insert("schemaVersion".into(), Value::from(2));
    Value::Object(m)
}

/// A complete decrypted payload for upload: the materialized snapshot,
/// `syncedAt` and the envelope. With `compact`, winning field and setting
/// values already in the snapshot are written as `"materialized": true`.
pub fn build_payload(state: &State, synced_at: i64, compact: bool) -> Result<Map<String, Value>> {
    validate(state)?;
    let mut payload = materialize_payload(state, synced_at)?;
    let st = state_json(state, compact.then_some(&payload));
    let mut env = Map::new();
    env.insert("schemaVersion".into(), Value::from(2));
    env.insert("encoding".into(), Value::String(ENCODING.into()));
    env.insert("state".into(), Value::Object(st));
    payload.insert("convergentSync".into(), Value::Object(env));
    Ok(payload)
}
