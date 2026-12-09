//! State → plain snapshot (`docs/protocol/materialize.md`). The desktop
//! rejects a file whose snapshot differs from this function's output, array
//! order included.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::model::*;
use crate::json::{as_f64, cmp_utf16, js_eq};

/// Numbers before strings, missing positions last.
pub fn cmp_position(a: Option<&Value>, b: Option<&Value>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(Value::Number(x)), Some(Value::Number(y))) => {
            as_f64(x).partial_cmp(&as_f64(y)).unwrap_or(Ordering::Equal)
        }
        (Some(Value::Number(_)), Some(_)) => Ordering::Less,
        (Some(_), Some(Value::Number(_))) => Ordering::Greater,
        (Some(Value::String(x)), Some(Value::String(y))) => cmp_utf16(x, y),
        _ => Ordering::Equal,
    }
}

fn position_value(reg: Option<&Register>) -> Option<&Value> {
    winner_value(reg).filter(|v| v.is_string() || v.is_number())
}

pub fn materialize_entities(entities: Option<&BTreeMap<String, Entity>>) -> Vec<Map<String, Value>> {
    let Some(entities) = entities else { return Vec::new() };
    let mut rows: Vec<(&String, Option<&Value>, Map<String, Value>)> = Vec::new();
    for (id, ent) in entities {
        if !present(ent.presence.as_ref()) {
            continue;
        }
        let mut obj = Map::new();
        obj.insert("id".into(), Value::String(id.clone()));
        for (f, reg) in &ent.fields {
            if let Some(v) = reg.winner().payload.value() {
                obj.insert(f.clone(), v.clone());
            }
        }
        rows.push((id, position_value(ent.position.as_ref()), obj));
    }
    rows.sort_by(|a, b| cmp_position(a.1, b.1).then_with(|| cmp_utf16(a.0, b.0)));
    rows.into_iter().map(|r| r.2).collect()
}

pub fn materialize_strings(entries: Option<&BTreeMap<String, Entry>>) -> Vec<String> {
    let Some(entries) = entries else { return Vec::new() };
    let mut rows: Vec<(&String, Option<&Value>)> = entries
        .iter()
        .filter(|(_, e)| present(e.presence.as_ref()))
        .map(|(s, e)| (s, position_value(e.position.as_ref())))
        .collect();
    rows.sort_by(|a, b| cmp_position(a.1, b.1).then_with(|| cmp_utf16(a.0, b.0)));
    rows.into_iter().map(|r| r.0.clone()).collect()
}

/// One setting leaf whose winner is a value, and whether the snapshot shows
/// it (of overlapping paths only the highest-ranked winner is shown).
pub struct ActiveSetting<'a> {
    pub key: &'a String,
    pub path: Vec<String>,
    pub register: &'a Register,
    pub selected: bool,
}

/// The live setting leaves in encoded-key order, with the selection rule
/// of materialize.md applied.
pub fn active_settings(settings: &BTreeMap<String, Register>) -> Result<Vec<ActiveSetting<'_>>> {
    let mut active: Vec<ActiveSetting> = Vec::new();
    for (k, reg) in settings {
        if !reg.winner().is_tombstone() {
            active.push(ActiveSetting { key: k, path: decode_setting_path(k)?, register: reg, selected: false });
        }
    }
    active.sort_by(|a, b| cmp_utf16(a.key, b.key));

    let mut ranked: Vec<usize> = (0..active.len()).collect();
    ranked.sort_by(|&a, &b| {
        cmp_candidates(active[b].register.winner(), active[a].register.winner()).then_with(|| cmp_utf16(active[a].key, active[b].key))
    });
    let mut chosen: Vec<usize> = Vec::new();
    for i in ranked {
        let p = &active[i].path;
        let overlaps = chosen.iter().any(|&j| {
            let s = &active[j].path;
            (s.len() < p.len() && p.starts_with(s)) || (p.len() < s.len() && s.starts_with(p))
        });
        if !overlaps {
            chosen.push(i);
        }
    }
    for i in chosen {
        active[i].selected = true;
    }
    Ok(active)
}

pub fn materialize_settings(settings: &BTreeMap<String, Register>) -> Result<Map<String, Value>> {
    let mut out = Map::new();
    for e in active_settings(settings)?.iter().filter(|e| e.selected) {
        let value = e.register.winner().payload.value().cloned().unwrap_or(Value::Null);
        insert_path(&mut out, &e.path, value)?;
    }
    Ok(out)
}

fn insert_path(root: &mut Map<String, Value>, path: &[String], value: Value) -> Result<()> {
    let (last, parents) = path.split_last().expect("non-empty path");
    let mut node = root;
    for seg in parents {
        let next = node.entry(seg.clone()).or_insert_with(|| Value::Object(Map::new()));
        node = next
            .as_object_mut()
            .ok_or_else(|| invalid(format!("Setting path {path:?} overlaps an atomic parent value")))?;
    }
    node.insert(last.clone(), value);
    Ok(())
}

/// The snapshot part of a payload: all thirteen collections, `settings`
/// (omitted when empty) and `syncedAt`.
pub fn materialize_payload(state: &State, synced_at: i64) -> Result<Map<String, Value>> {
    for c in state.collections.keys() {
        if !is_entity_collection(c) {
            return Err(invalid(format!("Unsupported convergent entity collection: {c}")));
        }
    }
    for c in state.string_collections.keys() {
        if !is_string_collection(c) {
            return Err(invalid(format!("Unsupported convergent string collection: {c}")));
        }
    }
    let mut out = Map::new();
    for c in ENTITY_COLLECTIONS {
        let mut rows = materialize_entities(state.collections.get(c));
        if c == "groupConfigs" {
            for r in &mut rows {
                r.remove("id");
            }
        }
        out.insert(c.into(), Value::Array(rows.into_iter().map(Value::Object).collect()));
    }
    for c in STRING_COLLECTIONS {
        let rows = materialize_strings(state.string_collections.get(c));
        out.insert(c.into(), Value::Array(rows.into_iter().map(Value::String).collect()));
    }
    let settings = materialize_settings(&state.settings)?;
    if !settings.is_empty() {
        out.insert("settings".into(), Value::Object(settings));
    }
    out.insert("syncedAt".into(), Value::from(synced_at));
    Ok(out)
}

/// The desktop's snapshot check: compares only the thirteen collections and
/// `settings`, with absent/null/non-array collections read as `[]`,
/// non-strings dropped from string collections, and absent/null settings
/// read as `{}`.
pub fn snapshot_matches(payload: &Map<String, Value>, expected: &Map<String, Value>) -> bool {
    fn coll(p: &Map<String, Value>, c: &str, strings: bool) -> Vec<Value> {
        match p.get(c) {
            Some(Value::Array(a)) if strings => a.iter().filter(|v| v.is_string()).cloned().collect(),
            Some(Value::Array(a)) => a.clone(),
            _ => Vec::new(),
        }
    }
    fn settings(p: &Map<String, Value>) -> Value {
        match p.get("settings") {
            None | Some(Value::Null) => Value::Object(Map::new()),
            Some(v) => v.clone(),
        }
    }
    ENTITY_COLLECTIONS.iter().all(|c| {
        let (a, b) = (coll(payload, c, false), coll(expected, c, false));
        a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| js_eq(x, y))
    }) && STRING_COLLECTIONS.iter().all(|c| coll(payload, c, true) == coll(expected, c, true))
        && js_eq(&settings(payload), &settings(expected))
}
