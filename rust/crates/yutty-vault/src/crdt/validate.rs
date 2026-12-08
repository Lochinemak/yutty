//! The invariants the desktop checks on every state it reads, merges or
//! writes (`docs/protocol/validation.md` §C). A state Yutty produces or
//! accepts must pass all of them.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::Value;

use super::model::*;

pub fn validate(state: &State) -> Result<()> {
    for (d, &n) in &state.vector {
        if d.is_empty() {
            return Err(invalid("vector device ID must not be empty"));
        }
        if n == 0 || n > MAX_SAFE {
            return Err(invalid(format!("vector.{d} must be a positive integer")));
        }
        match state.dot_origins.get(d) {
            Some(o) if o.len() as u64 == n => {
                if let Some(k) = o.iter().position(String::is_empty) {
                    return Err(invalid(format!("dotOrigins.{d}.{} must contain a register identity", k + 1)));
                }
            }
            _ => return Err(invalid(format!("dotOrigins.{d} must cover every counter in the state vector"))),
        }
    }
    for d in state.dot_origins.keys() {
        if !state.vector.contains_key(d) {
            return Err(invalid(format!("dotOrigins.{d} must cover every counter in the state vector")));
        }
    }
    if state.hlc.wall > MAX_SAFE || state.hlc.logical > MAX_SAFE {
        return Err(invalid("hlc must hold safe integers"));
    }

    for (c, ents) in &state.collections {
        if !is_entity_collection(c) {
            return Err(invalid(format!("Unsupported convergent entity collection: {c}")));
        }
        for (e, ent) in ents {
            if e.is_empty() {
                return Err(invalid(format!("Entity ID in {c} must not be empty")));
            }
            let presence = ent.presence.as_ref().ok_or_else(|| invalid(format!("{c}/{e} presence has no candidates")))?;
            check_presence(presence, &format!("{c}/{e}"))?;
            if let Some(p) = &ent.position {
                check_position(p, &format!("{c}/{e}"))?;
            }
            for f in ent.fields.keys() {
                if f.is_empty() {
                    return Err(invalid(format!("{c}/{e} field must not be empty")));
                }
                if f == "id" {
                    return Err(invalid(format!("{c}/{e} must not store structural ID as a field")));
                }
            }
        }
    }
    for k in state.settings.keys() {
        decode_setting_path(k)?;
    }
    for (c, entries) in &state.string_collections {
        if !is_string_collection(c) {
            return Err(invalid(format!("Unsupported convergent string collection: {c}")));
        }
        for (v, ent) in entries {
            if v.is_empty() {
                return Err(invalid(format!("Entry value in {c} must not be empty")));
            }
            let presence = ent.presence.as_ref().ok_or_else(|| invalid(format!("{c}/{v} presence has no candidates")))?;
            check_presence(presence, &format!("{c}/{v}"))?;
            if let Some(p) = &ent.position {
                check_position(p, &format!("{c}/{v}"))?;
            }
        }
    }

    // Candidate-level rules, dot uniqueness, and the witness set.
    let mut owners: HashMap<Dot, String> = HashMap::new();
    let mut context_refs: Vec<(Dot, String)> = Vec::new();
    let mut witnessed: BTreeMap<&str, BTreeSet<u64>> = BTreeMap::new();
    state.for_each_register(|rid, _, reg| {
        if reg.candidates.is_empty() {
            return Err(invalid(format!("{rid} must contain at least one candidate")));
        }
        for cand in &reg.candidates {
            check_dot(state, &cand.dot, &rid, "dot")?;
            let mut seen: BTreeSet<(&str, u64)> = BTreeSet::new();
            for (i, cx) in cand.context.iter().enumerate() {
                check_dot(state, cx, &rid, &format!("context[{i}]"))?;
                if !seen.insert((cx.device.as_str(), cx.counter)) {
                    return Err(invalid(format!("{rid} context contains duplicate dot {}", cx.key())));
                }
                if *cx == cand.dot {
                    return Err(invalid(format!("{rid} context must not contain its own dot")));
                }
                if cx.device == cand.dot.device && cx.counter > cand.dot.counter {
                    return Err(invalid(format!("{rid} context[{i}] must precede its own device dot")));
                }
                context_refs.push((cx.clone(), rid.clone()));
            }
            if cand.hlc.wall > MAX_SAFE || cand.hlc.logical > MAX_SAFE {
                return Err(invalid(format!("{rid} hlc must hold safe integers")));
            }
            if cand.hlc > state.hlc {
                return Err(invalid(format!("{rid} hlc exceeds the state clock")));
            }
            if let Payload::Value(v) = &cand.payload {
                check_json(v).map_err(|_| invalid(format!("{rid} value must be valid JSON")))?;
            }
            if let Some(prev) = owners.insert(cand.dot.clone(), rid.clone()) {
                return Err(invalid(format!("Dot {} is reused by {prev} and {rid}", cand.dot.key())));
            }
        }
        Ok(())
    })?;
    for (dot, rid) in &context_refs {
        if owners.contains_key(dot) {
            return Err(invalid(format!("{rid} references candidate dot {} that is still retained", dot.key())));
        }
    }
    for dot in owners.keys().chain(context_refs.iter().map(|(d, _)| d)) {
        witnessed.entry(dot.device.as_str()).or_default().insert(dot.counter);
    }
    for (d, &n) in &state.vector {
        let w = witnessed.get(d.as_str());
        if w.map_or(0, BTreeSet::len) as u64 != n || !w.is_some_and(|s| s.contains(&n)) {
            return Err(invalid(format!("vector.{d} is not witnessed by retained candidate dots and contexts")));
        }
    }
    Ok(())
}

fn check_dot(state: &State, dot: &Dot, rid: &str, label: &str) -> Result<()> {
    if dot.device.is_empty() {
        return Err(invalid(format!("{rid} {label}.deviceId must not be empty")));
    }
    if dot.counter == 0 || dot.counter > MAX_SAFE {
        return Err(invalid(format!("{rid} {label}.counter must be a positive integer")));
    }
    if state.vector.get(&dot.device).is_none_or(|&n| n < dot.counter) {
        return Err(invalid(format!("{rid} {label} is not covered by the state vector")));
    }
    let origin = state.dot_origins.get(&dot.device).and_then(|o| o.get(dot.counter as usize - 1));
    if origin.map(String::as_str) != Some(rid) {
        return Err(invalid(format!("{rid} {label} is assigned to a different register origin")));
    }
    Ok(())
}

fn check_presence(reg: &Register, label: &str) -> Result<()> {
    for c in &reg.candidates {
        if let Payload::Value(v) = &c.payload
            && v != &Value::Bool(true)
        {
            return Err(invalid(format!("{label} presence values must be true")));
        }
    }
    Ok(())
}

fn check_position(reg: &Register, label: &str) -> Result<()> {
    for c in &reg.candidates {
        if let Payload::Value(v) = &c.payload
            && !(v.is_string() || v.is_number())
        {
            return Err(invalid(format!("{label} position must be a string or number")));
        }
    }
    Ok(())
}

/// serde_json cannot hold NaN or infinities, so every parsed value is valid;
/// this only guards values built in code.
fn check_json(v: &Value) -> std::result::Result<(), ()> {
    match v {
        Value::Number(n) if !n.as_f64().is_some_and(f64::is_finite) => Err(()),
        Value::Array(a) => a.iter().try_for_each(check_json),
        Value::Object(o) => o.values().try_for_each(check_json),
        _ => Ok(()),
    }
}
