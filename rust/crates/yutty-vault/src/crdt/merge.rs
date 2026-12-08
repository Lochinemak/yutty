//! Join of two replicas (`docs/protocol/merge.md`). Commutative, associative
//! and idempotent for states of one lineage; refuses states of different
//! lineages instead of mixing them.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use super::model::*;
use super::validate::validate;

pub fn merge_register(l: Option<&Register>, r: Option<&Register>) -> Result<Option<Register>> {
    let cl: HashSet<Dot> = causal_context(l).into_iter().collect();
    let cr: HashSet<Dot> = causal_context(r).into_iter().collect();
    let empty = Vec::new();
    let lc = l.map_or(&empty, |x| &x.candidates);
    let rc = r.map_or(&empty, |x| &x.candidates);
    let mut out: Vec<Candidate> = Vec::new();
    for a in lc {
        match rc.iter().find(|b| b.dot == a.dot) {
            Some(b) if !a.equivalent(b) => return Err(CrdtError::ConflictingPayload(a.dot.key())),
            Some(_) => out.push(a.clone()),
            None if !cr.contains(&a.dot) => out.push(a.clone()),
            None => {}
        }
    }
    for b in rc {
        if !lc.iter().any(|a| a.dot == b.dot) && !cl.contains(&b.dot) {
            out.push(b.clone());
        }
    }
    let superseded: HashSet<Dot> = out.iter().flat_map(|c| c.context.iter().cloned()).collect();
    out.retain(|c| !superseded.contains(&c.dot));
    if out.is_empty() {
        return Ok(None);
    }
    let mut reg = Register { candidates: out };
    reg.sort();
    Ok(Some(reg))
}

pub fn merge_states(a: &State, b: &State) -> Result<State> {
    validate(a)?;
    validate(b)?;
    let mut out = State::default();

    let devices: BTreeSet<&String> = a.vector.keys().chain(b.vector.keys()).collect();
    for d in devices {
        let n = a.vector.get(d).copied().unwrap_or(0).max(b.vector.get(d).copied().unwrap_or(0));
        if n == 0 {
            continue;
        }
        out.vector.insert(d.clone(), n);
        let oa = a.dot_origins.get(d).map_or(&[][..], Vec::as_slice);
        let ob = b.dot_origins.get(d).map_or(&[][..], Vec::as_slice);
        let mut origins = Vec::with_capacity(n as usize);
        for k in 0..n as usize {
            match (oa.get(k), ob.get(k)) {
                (Some(x), Some(y)) if x != y => {
                    return Err(CrdtError::DotOriginMismatch(format!("{d}:{} {x} !== {y}", k + 1)));
                }
                (Some(x), _) | (None, Some(x)) => origins.push(x.clone()),
                (None, None) => return Err(invalid(format!("dotOrigins.{d} is missing counter {}", k + 1))),
            }
        }
        out.dot_origins.insert(d.clone(), origins);
    }
    out.hlc = a.hlc.max(b.hlc);

    let names: BTreeSet<&String> = a.collections.keys().chain(b.collections.keys()).collect();
    for c in names {
        let ea = a.collections.get(c);
        let eb = b.collections.get(c);
        let ids: BTreeSet<&String> = ea.into_iter().flat_map(|m| m.keys()).chain(eb.into_iter().flat_map(|m| m.keys())).collect();
        let mut ents = BTreeMap::new();
        for id in ids {
            let xa = ea.and_then(|m| m.get(id));
            let xb = eb.and_then(|m| m.get(id));
            let Some(presence) = merge_register(xa.and_then(|e| e.presence.as_ref()), xb.and_then(|e| e.presence.as_ref()))? else {
                continue;
            };
            let position = merge_register(xa.and_then(|e| e.position.as_ref()), xb.and_then(|e| e.position.as_ref()))?;
            let fnames: BTreeSet<&String> =
                xa.into_iter().flat_map(|e| e.fields.keys()).chain(xb.into_iter().flat_map(|e| e.fields.keys())).collect();
            let mut fields = BTreeMap::new();
            for f in fnames {
                if let Some(r) = merge_register(xa.and_then(|e| e.fields.get(f)), xb.and_then(|e| e.fields.get(f)))? {
                    fields.insert(f.clone(), r);
                }
            }
            ents.insert(id.clone(), Entity { presence: Some(presence), position, fields });
        }
        if !ents.is_empty() {
            out.collections.insert(c.clone(), ents);
        }
    }

    let keys: BTreeSet<&String> = a.settings.keys().chain(b.settings.keys()).collect();
    for k in keys {
        if let Some(r) = merge_register(a.settings.get(k), b.settings.get(k))? {
            out.settings.insert(k.clone(), r);
        }
    }

    let names: BTreeSet<&String> = a.string_collections.keys().chain(b.string_collections.keys()).collect();
    for c in names {
        let ea = a.string_collections.get(c);
        let eb = b.string_collections.get(c);
        let vals: BTreeSet<&String> = ea.into_iter().flat_map(|m| m.keys()).chain(eb.into_iter().flat_map(|m| m.keys())).collect();
        let mut entries = BTreeMap::new();
        for v in vals {
            let xa = ea.and_then(|m| m.get(v));
            let xb = eb.and_then(|m| m.get(v));
            let Some(presence) = merge_register(xa.and_then(|e| e.presence.as_ref()), xb.and_then(|e| e.presence.as_ref()))? else {
                continue;
            };
            let position = merge_register(xa.and_then(|e| e.position.as_ref()), xb.and_then(|e| e.position.as_ref()))?;
            entries.insert(v.clone(), Entry { presence: Some(presence), position });
        }
        if !entries.is_empty() {
            out.string_collections.insert(c.clone(), entries);
        }
    }

    validate(&out)?;
    Ok(out)
}

/// `x` has seen every dot `y` has.
pub fn dominates(x: &BTreeMap<String, u64>, y: &BTreeMap<String, u64>) -> bool {
    y.iter().all(|(d, &n)| x.get(d).copied().unwrap_or(0) >= n)
}
