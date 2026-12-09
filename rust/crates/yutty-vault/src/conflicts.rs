//! Concurrent writes the merge kept side by side (docs/protocol/conflicts.md).
//! The snapshot shows one winner per register; these lists let the user see
//! the others and pick one, which is an ordinary write that has observed
//! every candidate (`ResolveRegister`).

use std::cmp::Ordering;

use serde_json::Value;

use crate::crdt::materialize::active_settings;
use crate::crdt::model::{cmp_dot, encode_setting_path, present, Addr, Candidate, CrdtError, Register, State};
use crate::crdt::mutate::{AddrJson, Mutation};
use crate::json::cmp_utf16;

#[derive(Debug, Clone, PartialEq)]
pub enum ConflictAddr {
    Register(Addr),
    /// Values at overlapping setting paths (`a` and `a.b`): the snapshot
    /// can show only one of them.
    SettingStructure(Vec<Vec<String>>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConflictCandidate {
    /// `device:counter`: what [`resolve`] is given back.
    pub dot: String,
    pub device: String,
    pub wall_ms: u64,
    pub tombstone: bool,
    pub value: Option<Value>,
    /// For a [`ConflictAddr::SettingStructure`]: the path this value is at.
    pub setting_path: Option<Vec<String>>,
    /// The one the snapshot shows now.
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Conflict {
    /// Stable for this conflict; what [`resolve`] is given back.
    pub key: String,
    pub addr: ConflictAddr,
    pub candidates: Vec<ConflictCandidate>,
    /// Never show the values: the register may hold a secret.
    pub secret: bool,
}

fn candidate(c: &Candidate, winner: &str, path: Option<&[String]>) -> ConflictCandidate {
    let dot = c.dot.key();
    ConflictCandidate {
        selected: dot == winner,
        dot,
        device: c.dot.device.clone(),
        wall_ms: c.hlc.wall,
        tombstone: c.is_tombstone(),
        value: c.payload.value().cloned(),
        setting_path: path.map(<[String]>::to_vec),
    }
}

fn sorted(reg: &Register) -> Vec<&Candidate> {
    let mut cs: Vec<&Candidate> = reg.candidates.iter().collect();
    cs.sort_by(|a, b| cmp_dot(&a.dot, &b.dot));
    cs
}

fn record(out: &mut Vec<Conflict>, addr: Addr, reg: Option<&Register>) {
    let Some(reg) = reg.filter(|r| r.conflicted()) else { return };
    let winner = reg.winner().dot.key();
    let candidates = sorted(reg).into_iter().map(|c| candidate(c, &winner, None)).collect();
    out.push(Conflict { key: addr.id(), addr: ConflictAddr::Register(addr), candidates, secret: false });
}

/// The key the desktop sorts its list by: entities, then settings, then
/// string entries.
fn sort_key(a: &ConflictAddr) -> String {
    let enc = |p: &[String]| encode_setting_path(p).unwrap_or_default();
    match a {
        ConflictAddr::Register(Addr::Presence { collection, entity }) => format!("0:{collection}:{entity}:0"),
        ConflictAddr::Register(Addr::Position { collection, entity }) => format!("0:{collection}:{entity}:1"),
        ConflictAddr::Register(Addr::Field { collection, entity, field }) => format!("0:{collection}:{entity}:2:{field}"),
        ConflictAddr::Register(Addr::Setting(p)) => format!("1:0:{}", enc(p)),
        ConflictAddr::SettingStructure(ps) => {
            format!("1:1:{}", ps.iter().map(|p| enc(p)).collect::<Vec<_>>().join("|"))
        }
        ConflictAddr::Register(Addr::EntryPresence { collection, value }) => format!("2:{collection}:{value}:0"),
        ConflictAddr::Register(Addr::EntryPosition { collection, value }) => format!("2:{collection}:{value}:1"),
    }
}

/// Every conflict in the state, in the order the desktop lists them.
pub fn conflicts(state: &State) -> Result<Vec<Conflict>, CrdtError> {
    let mut out = Vec::new();
    for (c, ents) in &state.collections {
        for (e, ent) in ents {
            record(&mut out, Addr::presence(c, e), ent.presence.as_ref());
            if !present(ent.presence.as_ref()) {
                continue;
            }
            record(&mut out, Addr::position(c, e), ent.position.as_ref());
            for (f, reg) in &ent.fields {
                record(&mut out, Addr::field(c, e, f), Some(reg));
            }
        }
    }

    for (k, reg) in &state.settings {
        record(&mut out, Addr::Setting(crate::crdt::model::decode_setting_path(k)?), Some(reg));
    }
    // Leaves under the shortest live ancestor form one group; a group of
    // two or more is a structure conflict.
    let active = active_settings(&state.settings)?;
    let mut groups: Vec<(&String, Vec<usize>)> = Vec::new();
    for (i, e) in active.iter().enumerate() {
        let root = (1..e.path.len())
            .find_map(|n| active.iter().find(|a| a.path.as_slice() == &e.path[..n]).map(|a| a.key))
            .unwrap_or(e.key);
        match groups.iter_mut().find(|(r, _)| *r == root) {
            Some((_, g)) => g.push(i),
            None => groups.push((root, vec![i])),
        }
    }
    groups.sort_by(|a, b| cmp_utf16(a.0, b.0));
    for (_, mut g) in groups.into_iter().filter(|(_, g)| g.len() > 1) {
        g.sort_by(|&a, &b| cmp_utf16(active[a].key, active[b].key));
        let paths: Vec<Vec<String>> = g.iter().map(|&i| active[i].path.clone()).collect();
        let candidates = g
            .iter()
            .flat_map(|&i| {
                let e = &active[i];
                let winner = if e.selected { e.register.winner().dot.key() } else { String::new() };
                sorted(e.register).into_iter().map(move |c| candidate(c, &winner, Some(&e.path)))
            })
            .collect();
        // As the desktop keys it: `["setting-structure", path, …]`.
        let parts: Vec<Value> = std::iter::once(Value::from("setting-structure")).chain(paths.iter().map(|p| Value::from(p.clone()))).collect();
        let key = Value::Array(parts).to_string();
        let addr = ConflictAddr::SettingStructure(paths);
        out.push(Conflict { key, addr, candidates, secret: false });
    }

    for (c, entries) in &state.string_collections {
        for (v, ent) in entries {
            record(&mut out, Addr::entry_presence(c, v), ent.presence.as_ref());
            if !present(ent.presence.as_ref()) {
                continue;
            }
            record(&mut out, Addr::entry_position(c, v), ent.position.as_ref());
        }
    }

    out.sort_by(|a, b| cmp_utf16(&sort_key(&a.addr), &sort_key(&b.addr)).then(Ordering::Equal));
    for c in &mut out {
        c.secret = is_secret(c);
    }
    Ok(out)
}

/// Field and setting names that may hold a secret, and values holding a key
/// with such a name anywhere inside.
fn secret_name(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    ["password", "passphrase", "privatekey", "secret", "token", "apikey", "api_key", "api-key", "accesskey", "access_key", "access-key"]
        .iter()
        .any(|n| l.contains(n))
}

fn secret_value(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.iter().any(secret_value),
        Value::Object(o) => o.iter().any(|(k, v)| secret_name(k) || secret_value(v)),
        _ => false,
    }
}

fn is_secret(c: &Conflict) -> bool {
    let by_name = match &c.addr {
        ConflictAddr::Register(Addr::Field { field, .. }) => secret_name(field),
        ConflictAddr::Register(Addr::Setting(p)) => p.iter().any(|s| secret_name(s)),
        ConflictAddr::SettingStructure(ps) => ps.iter().flatten().any(|s| secret_name(s)),
        _ => false,
    };
    by_name || c.candidates.iter().any(|k| k.value.as_ref().is_some_and(secret_value))
}

fn addr_json(a: &Addr) -> AddrJson {
    match a.clone() {
        Addr::Presence { collection, entity } => AddrJson::EntityPresence { collection, entity_id: entity },
        Addr::Position { collection, entity } => AddrJson::EntityPosition { collection, entity_id: entity },
        Addr::Field { collection, entity, field } => AddrJson::EntityField { collection, entity_id: entity, field },
        Addr::Setting(path) => AddrJson::Setting { path },
        Addr::EntryPresence { collection, value } => AddrJson::StringEntryPresence { collection, value },
        Addr::EntryPosition { collection, value } => AddrJson::StringEntryPosition { collection, value },
    }
}

/// The write that keeps `dot`'s value for the conflict `key`. Fails when
/// the conflict or the candidate is gone (a sync came in meanwhile).
pub fn resolve(state: &State, key: &str, dot: &str) -> Result<Mutation, CrdtError> {
    let gone = || CrdtError::Mutation("this conflict changed; look at it again".into());
    let list = conflicts(state)?;
    let c = list.iter().find(|c| c.key == key).ok_or_else(gone)?;
    let k = c.candidates.iter().find(|k| k.dot == dot).ok_or_else(gone)?;
    let addr = match (&c.addr, &k.setting_path) {
        (ConflictAddr::Register(a), _) => addr_json(a),
        (ConflictAddr::SettingStructure(_), Some(p)) => AddrJson::Setting { path: p.clone() },
        (ConflictAddr::SettingStructure(_), None) => return Err(gone()),
    };
    Ok(if k.tombstone {
        Mutation::ResolveRegister { address: addr, value: None, tombstone: Some(true) }
    } else {
        Mutation::ResolveRegister { address: addr, value: Some(k.value.clone().ok_or_else(gone)?), tombstone: None }
    })
}
