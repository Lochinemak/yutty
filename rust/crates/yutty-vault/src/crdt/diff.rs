//! Snapshot → mutations (`docs/protocol/mutations.md` §7 and §9): building a
//! state from a whole snapshot, and turning "baseline snapshot → edited
//! snapshot" into writes.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::model::*;
use super::mutate::Mutation;
use crate::json::{cmp_utf16, js_eq};

fn strip_last_connected(c: &str, v: &Map<String, Value>) -> Map<String, Value> {
    let mut v = v.clone();
    if c == "hosts" {
        v.remove("lastConnectedAt");
    }
    v
}

/// Leaves of a settings tree, keyed by encoded path. Non-empty plain objects
/// are descended into; everything else (arrays, `{}`, `null`, scalars) is a
/// leaf.
pub fn flatten_settings(v: Option<&Value>) -> BTreeMap<String, (Vec<String>, Value)> {
    fn walk(node: &Map<String, Value>, prefix: &mut Vec<String>, out: &mut BTreeMap<String, (Vec<String>, Value)>) {
        for (k, v) in node {
            if k.is_empty() {
                continue;
            }
            prefix.push(k.clone());
            match v {
                Value::Object(o) if !o.is_empty() => walk(o, prefix, out),
                _ => {
                    if let Ok(enc) = encode_setting_path(prefix) {
                        out.insert(enc, (prefix.clone(), v.clone()));
                    }
                }
            }
            prefix.pop();
        }
    }
    let mut out = BTreeMap::new();
    if let Some(Value::Object(o)) = v {
        walk(o, &mut Vec::new(), &mut out);
    }
    out
}

fn sorted_keys<V>(m: &BTreeMap<String, V>) -> Vec<String> {
    sorted_utf16(m.keys())
}

/// Whole-snapshot conversion, used to bootstrap a state from a plain
/// snapshot. Rejects entities without an identity.
pub fn snapshot_mutations(p: &Map<String, Value>) -> Result<Vec<Mutation>> {
    let mut out = Vec::new();
    for c in ENTITY_COLLECTIONS {
        let idm = identity_member(c);
        let Some(Value::Array(rows)) = p.get(c) else { continue };
        for (i, row) in rows.iter().enumerate() {
            let obj = row.as_object();
            let id = obj.and_then(|o| o.get(idm)).and_then(Value::as_str).filter(|s| !s.is_empty());
            let (Some(obj), Some(id)) = (obj, id) else {
                return Err(CrdtError::Mutation(format!("{c} contains an entity without a stable identifier")));
            };
            let mut v = strip_last_connected(c, obj);
            v.insert("id".into(), Value::String(id.to_string()));
            out.push(Mutation::EntityUpsert { collection: c.into(), entity_id: id.into(), value: v, position: Some(Value::from(i)) });
        }
    }
    for c in STRING_COLLECTIONS {
        let Some(Value::Array(rows)) = p.get(c) else { continue };
        for (i, s) in rows.iter().filter_map(Value::as_str).enumerate() {
            out.push(Mutation::StringEntryAdd { collection: c.into(), value: s.into(), position: Some(Value::from(i)) });
        }
    }
    let leaves = flatten_settings(p.get("settings"));
    for k in sorted_keys(&leaves) {
        let (path, v) = leaves[&k].clone();
        out.push(Mutation::SettingSet { path, value: v });
    }
    Ok(out)
}

/// Insertion-ordered identity map: a duplicate keeps its first position and
/// takes the last value. Invalid elements are skipped.
fn id_map<'a>(rows: Option<&'a Value>, idm: &str) -> (Vec<String>, BTreeMap<String, &'a Map<String, Value>>) {
    let mut order = Vec::new();
    let mut map = BTreeMap::new();
    if let Some(Value::Array(rows)) = rows {
        for row in rows {
            let Some(o) = row.as_object() else { continue };
            let Some(id) = o.get(idm).and_then(Value::as_str).filter(|s| !s.is_empty()) else { continue };
            if map.insert(id.to_string(), o).is_none() {
                order.push(id.to_string());
            }
        }
    }
    (order, map)
}

fn ordered_strings(rows: Option<&Value>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(Value::Array(rows)) = rows {
        for s in rows.iter().filter_map(Value::as_str) {
            if !out.iter().any(|x| x == s) {
                out.push(s.to_string());
            }
        }
    }
    out
}

/// Writes that turn `baseline` into `next`. A collection or `settings`
/// member absent from `next` is "unknown" and left alone; a present one is
/// authoritative.
pub fn diff_snapshots(baseline: &Map<String, Value>, next: &Map<String, Value>) -> Vec<Mutation> {
    let mut out = Vec::new();
    for c in ENTITY_COLLECTIONS {
        if !next.contains_key(c) {
            continue;
        }
        let idm = identity_member(c);
        let (order_b, before) = id_map(baseline.get(c), idm);
        let (order_a, after) = id_map(next.get(c), idm);
        let pos = |order: &Vec<String>, id: &str| order.iter().position(|x| x == id);
        let mut ids: Vec<&String> = before.keys().chain(after.keys()).collect();
        ids.sort_by(|a, b| cmp_utf16(a, b));
        ids.dedup();
        for id in ids {
            match (before.get(id), after.get(id)) {
                (Some(_), None) => out.push(Mutation::EntityDelete { collection: c.into(), entity_id: id.clone() }),
                (b, Some(a)) => {
                    let a = strip_last_connected(c, a);
                    let changed = match b {
                        None => true,
                        Some(b) => {
                            !js_eq(&Value::Object(strip_last_connected(c, b)), &Value::Object(a.clone()))
                                || pos(&order_b, id) != pos(&order_a, id)
                        }
                    };
                    if changed {
                        let mut v = a;
                        v.insert("id".into(), Value::String(id.clone()));
                        let p = pos(&order_a, id).map(Value::from);
                        out.push(Mutation::EntityUpsert { collection: c.into(), entity_id: id.clone(), value: v, position: p });
                    }
                }
                (None, None) => {}
            }
        }
    }
    for c in STRING_COLLECTIONS {
        if !next.contains_key(c) {
            continue;
        }
        let before = ordered_strings(baseline.get(c));
        let after = ordered_strings(next.get(c));
        let mut b_sorted = before.clone();
        b_sorted.sort_by(|x, y| cmp_utf16(x, y));
        for s in &b_sorted {
            if !after.contains(s) {
                out.push(Mutation::StringEntryDelete { collection: c.into(), value: s.clone() });
            }
        }
        let mut a_sorted = after.clone();
        a_sorted.sort_by(|x, y| cmp_utf16(x, y));
        for s in &a_sorted {
            let ia = after.iter().position(|x| x == s);
            let ib = before.iter().position(|x| x == s);
            if ib.is_none() || ib != ia {
                out.push(Mutation::StringEntryAdd { collection: c.into(), value: s.clone(), position: ia.map(Value::from) });
            }
        }
    }
    if next.contains_key("settings") {
        let lb = flatten_settings(baseline.get("settings"));
        let la = flatten_settings(next.get("settings"));
        let mut keys: Vec<&String> = lb.keys().chain(la.keys()).collect();
        keys.sort_by(|a, b| cmp_utf16(a, b));
        keys.dedup();
        for k in keys {
            match (lb.get(k), la.get(k)) {
                (Some((path, _)), None) => out.push(Mutation::SettingDelete { path: path.clone() }),
                (b, Some((path, v))) if b.is_none_or(|(_, bv)| !js_eq(bv, v)) => {
                    out.push(Mutation::SettingSet { path: path.clone(), value: v.clone() })
                }
                _ => {}
            }
        }
    }
    out
}
