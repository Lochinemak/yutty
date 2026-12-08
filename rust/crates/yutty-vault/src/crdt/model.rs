//! The convergent (schema 2) state: per-field multi-value registers with
//! dots, causal contexts and a hybrid logical clock.
//!
//! Behaviour follows `docs/protocol/crdt-state.md` and `merge.md`. Anything
//! that orders strings uses UTF-16 code units ([`cmp_utf16`]) because the
//! desktop peer decides winners and orders with JavaScript's `<`.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use serde_json::Value;

use crate::json::{cmp_utf16, js_eq};

/// `Number.MAX_SAFE_INTEGER`: every counter and clock component must fit.
pub const MAX_SAFE: u64 = 9_007_199_254_740_991;

/// Entity collections, in the order the desktop converts them into writes.
pub const ENTITY_COLLECTIONS: [&str; 10] = [
    "hosts",
    "keys",
    "identities",
    "proxyProfiles",
    "snippets",
    "notes",
    "portForwardingRules",
    "browserBookmarks",
    "groupConfigs",
    "monitorPanels",
];

pub const STRING_COLLECTIONS: [&str; 3] = ["customGroups", "snippetPackages", "noteGroups"];

pub fn is_entity_collection(name: &str) -> bool {
    ENTITY_COLLECTIONS.contains(&name)
}

pub fn is_string_collection(name: &str) -> bool {
    STRING_COLLECTIONS.contains(&name)
}

/// The member that names an entity: `path` for group configs, `id` otherwise.
pub fn identity_member(collection: &str) -> &'static str {
    if collection == "groupConfigs" { "path" } else { "id" }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CrdtError {
    /// The input breaks a structural or causal invariant; fail closed.
    #[error("invalid convergent state: {0}")]
    Invalid(String),
    /// Two replicas allocated one dot to different registers: a lineage fork.
    #[error("dot origin mismatch: {0}")]
    DotOriginMismatch(String),
    /// Two replicas hold different writes under one dot: a lineage fork.
    #[error("dot {0} has conflicting candidate payloads")]
    ConflictingPayload(String),
    /// A mutation the model refuses (bad identity, exhausted counter, …).
    #[error("{0}")]
    Mutation(String),
}

impl CrdtError {
    /// True for the errors that mean "these replicas belong to different
    /// lineages": never resolved by uploading over the other side.
    pub fn is_lineage_break(&self) -> bool {
        matches!(self, CrdtError::DotOriginMismatch(_) | CrdtError::ConflictingPayload(_))
    }
}

pub(crate) fn invalid(msg: impl Into<String>) -> CrdtError {
    CrdtError::Invalid(msg.into())
}

pub type Result<T> = std::result::Result<T, CrdtError>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Dot {
    pub device: String,
    pub counter: u64,
}

impl Dot {
    pub fn new(device: impl Into<String>, counter: u64) -> Self {
        Dot { device: device.into(), counter }
    }

    pub fn key(&self) -> String {
        format!("{}:{}", self.device, self.counter)
    }
}

pub fn cmp_dot(a: &Dot, b: &Dot) -> Ordering {
    cmp_utf16(&a.device, &b.device).then(a.counter.cmp(&b.counter))
}

/// Hybrid logical clock; derives the (wallTime, logical) lexicographic order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Hlc {
    pub wall: u64,
    pub logical: u64,
}

impl Hlc {
    /// One tick for one register write at wall-clock time `now_ms`.
    pub fn tick(self, now_ms: i64) -> Result<Hlc> {
        let n = now_ms.max(0) as u64;
        if n > MAX_SAFE {
            return Err(CrdtError::Mutation("Hybrid logical clock wall time is out of range".into()));
        }
        if n > self.wall {
            return Ok(Hlc { wall: n, logical: 0 });
        }
        if self.logical >= MAX_SAFE {
            return Err(CrdtError::Mutation("Hybrid logical clock counter exhausted".into()));
        }
        Ok(Hlc { wall: self.wall, logical: self.logical + 1 })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Payload {
    Value(Value),
    Tombstone,
}

impl Payload {
    pub fn value(&self) -> Option<&Value> {
        match self {
            Payload::Value(v) => Some(v),
            Payload::Tombstone => None,
        }
    }

    /// Equal as the conflict test sees it: all tombstones are one value.
    fn same(&self, other: &Payload) -> bool {
        match (self, other) {
            (Payload::Tombstone, Payload::Tombstone) => true,
            (Payload::Value(a), Payload::Value(b)) => js_eq(a, b),
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Candidate {
    pub dot: Dot,
    /// Dots of the same register this write had observed; kept sorted.
    pub context: Vec<Dot>,
    pub hlc: Hlc,
    pub payload: Payload,
}

impl Candidate {
    pub fn is_tombstone(&self) -> bool {
        matches!(self.payload, Payload::Tombstone)
    }

    /// Same write: same dot, context set, clock, flag and JSON value.
    pub fn equivalent(&self, other: &Candidate) -> bool {
        if self.dot != other.dot || self.hlc != other.hlc || self.context.len() != other.context.len() {
            return false;
        }
        let mut a: Vec<&Dot> = self.context.iter().collect();
        let mut b: Vec<&Dot> = other.context.iter().collect();
        a.sort_by(|x, y| cmp_dot(x, y));
        b.sort_by(|x, y| cmp_dot(x, y));
        if a != b {
            return false;
        }
        match (&self.payload, &other.payload) {
            (Payload::Tombstone, Payload::Tombstone) => true,
            (Payload::Value(x), Payload::Value(y)) => js_eq(x, y),
            _ => false,
        }
    }
}

/// Winner order: any value beats any tombstone, then clock, then device ID
/// in code-unit order, then counter.
pub fn cmp_candidates(a: &Candidate, b: &Candidate) -> Ordering {
    (!a.is_tombstone())
        .cmp(&!b.is_tombstone())
        .then(a.hlc.cmp(&b.hlc))
        .then_with(|| cmp_utf16(&a.dot.device, &b.dot.device))
        .then(a.dot.counter.cmp(&b.dot.counter))
}

#[derive(Debug, Clone)]
pub struct Register {
    /// Mutually concurrent writes; never empty in a valid state. Sorted by dot.
    pub candidates: Vec<Candidate>,
}

impl Register {
    pub fn single(c: Candidate) -> Self {
        Register { candidates: vec![c] }
    }

    pub fn winner(&self) -> &Candidate {
        self.candidates
            .iter()
            .max_by(|a, b| cmp_candidates(a, b))
            .expect("register has candidates")
    }

    pub fn conflicted(&self) -> bool {
        let Some((first, rest)) = self.candidates.split_first() else { return false };
        rest.iter().any(|c| !c.payload.same(&first.payload))
    }

    pub fn sort(&mut self) {
        self.candidates.sort_by(|a, b| cmp_dot(&a.dot, &b.dot));
        for c in &mut self.candidates {
            c.context.sort_by(cmp_dot);
        }
    }
}

/// Every candidate dot plus every context dot, sorted and de-duplicated.
pub fn causal_context(reg: Option<&Register>) -> Vec<Dot> {
    let Some(reg) = reg else { return Vec::new() };
    let mut out: Vec<Dot> = Vec::new();
    for c in &reg.candidates {
        out.push(c.dot.clone());
        out.extend(c.context.iter().cloned());
    }
    out.sort_by(cmp_dot);
    out.dedup();
    out
}

pub fn winner_value(reg: Option<&Register>) -> Option<&Value> {
    reg.and_then(|r| r.winner().payload.value())
}

pub fn present(reg: Option<&Register>) -> bool {
    winner_value(reg).is_some()
}

pub fn equals(reg: Option<&Register>, v: &Value) -> bool {
    winner_value(reg).is_some_and(|w| js_eq(w, v))
}

pub fn conflicted(reg: Option<&Register>) -> bool {
    reg.is_some_and(Register::conflicted)
}

#[derive(Debug, Clone, Default)]
pub struct Entity {
    /// `None` only transiently inside a mutation batch.
    pub presence: Option<Register>,
    pub position: Option<Register>,
    pub fields: BTreeMap<String, Register>,
}

#[derive(Debug, Clone, Default)]
pub struct Entry {
    pub presence: Option<Register>,
    pub position: Option<Register>,
}

#[derive(Debug, Clone, Default)]
pub struct State {
    pub vector: BTreeMap<String, u64>,
    /// `dot_origins[d][k - 1]` is the register ID of dot `(d, k)`.
    pub dot_origins: BTreeMap<String, Vec<String>>,
    pub hlc: Hlc,
    pub collections: BTreeMap<String, BTreeMap<String, Entity>>,
    /// Keyed by encoded setting path.
    pub settings: BTreeMap<String, Register>,
    pub string_collections: BTreeMap<String, BTreeMap<String, Entry>>,
}

impl State {
    pub fn is_empty(&self) -> bool {
        self.vector.is_empty()
    }

    pub fn register(&self, addr: &Addr) -> Option<&Register> {
        match addr {
            Addr::Presence { collection, entity } => self.entity(collection, entity)?.presence.as_ref(),
            Addr::Position { collection, entity } => self.entity(collection, entity)?.position.as_ref(),
            Addr::Field { collection, entity, field } => self.entity(collection, entity)?.fields.get(field),
            Addr::Setting(path) => self.settings.get(&encode_setting_path(path).ok()?),
            Addr::EntryPresence { collection, value } => self.entry(collection, value)?.presence.as_ref(),
            Addr::EntryPosition { collection, value } => self.entry(collection, value)?.position.as_ref(),
        }
    }

    pub fn entity(&self, collection: &str, id: &str) -> Option<&Entity> {
        self.collections.get(collection)?.get(id)
    }

    pub fn entry(&self, collection: &str, value: &str) -> Option<&Entry> {
        self.string_collections.get(collection)?.get(value)
    }

    /// Visits every register with its ID; used by validation.
    pub fn for_each_register(&self, mut f: impl FnMut(String, &str, &Register) -> Result<()>) -> Result<()> {
        for (c, ents) in &self.collections {
            for (e, ent) in ents {
                if let Some(r) = &ent.presence {
                    f(Addr::presence(c, e).id(), "presence", r)?;
                }
                if let Some(r) = &ent.position {
                    f(Addr::position(c, e).id(), "position", r)?;
                }
                for (name, r) in &ent.fields {
                    f(Addr::field(c, e, name).id(), "field", r)?;
                }
            }
        }
        for (k, r) in &self.settings {
            let path = decode_setting_path(k)?;
            f(Addr::Setting(path).id(), "setting", r)?;
        }
        for (c, entries) in &self.string_collections {
            for (v, ent) in entries {
                if let Some(r) = &ent.presence {
                    f(Addr::entry_presence(c, v).id(), "presence", r)?;
                }
                if let Some(r) = &ent.position {
                    f(Addr::entry_position(c, v).id(), "position", r)?;
                }
            }
        }
        Ok(())
    }
}

/// Structural location of one register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Addr {
    Presence { collection: String, entity: String },
    Position { collection: String, entity: String },
    Field { collection: String, entity: String, field: String },
    Setting(Vec<String>),
    EntryPresence { collection: String, value: String },
    EntryPosition { collection: String, value: String },
}

impl Addr {
    pub fn presence(c: &str, e: &str) -> Self {
        Addr::Presence { collection: c.into(), entity: e.into() }
    }
    pub fn position(c: &str, e: &str) -> Self {
        Addr::Position { collection: c.into(), entity: e.into() }
    }
    pub fn field(c: &str, e: &str, f: &str) -> Self {
        Addr::Field { collection: c.into(), entity: e.into(), field: f.into() }
    }
    pub fn entry_presence(c: &str, v: &str) -> Self {
        Addr::EntryPresence { collection: c.into(), value: v.into() }
    }
    pub fn entry_position(c: &str, v: &str) -> Self {
        Addr::EntryPosition { collection: c.into(), value: v.into() }
    }

    /// The register ID: `JSON.stringify` of the address array, reproduced
    /// exactly (no spaces, lowercase `\u00xx`, `/` unescaped).
    pub fn id(&self) -> String {
        let parts: Vec<&str> = match self {
            Addr::Presence { collection, entity } => vec!["entity-presence", collection, entity],
            Addr::Position { collection, entity } => vec!["entity-position", collection, entity],
            Addr::Field { collection, entity, field } => vec!["entity-field", collection, entity, field],
            Addr::Setting(path) => std::iter::once("setting").chain(path.iter().map(String::as_str)).collect(),
            Addr::EntryPresence { collection, value } => vec!["string-entry-presence", collection, value],
            Addr::EntryPosition { collection, value } => vec!["string-entry-position", collection, value],
        };
        let mut out = String::from("[");
        for (i, p) in parts.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            push_js_string(&mut out, p);
        }
        out.push(']');
        out
    }
}

/// A JSON string literal exactly as `JSON.stringify` writes it.
pub fn push_js_string(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// RFC 6901-style pointer: `["a","b/c~d"]` → `/a/b~1c~0d`.
pub fn encode_setting_path(path: &[String]) -> Result<String> {
    if path.is_empty() || path.iter().any(String::is_empty) {
        return Err(invalid("Setting paths require non-empty segments"));
    }
    let mut out = String::new();
    for seg in path {
        out.push('/');
        out.push_str(&seg.replace('~', "~0").replace('/', "~1"));
    }
    Ok(out)
}

/// Inverse of [`encode_setting_path`]; only canonical encodings are accepted.
pub fn decode_setting_path(encoded: &str) -> Result<Vec<String>> {
    let Some(rest) = encoded.strip_prefix('/') else {
        return Err(invalid(format!("Invalid encoded setting path: {encoded}")));
    };
    if rest.is_empty() {
        return Err(invalid(format!("Invalid encoded setting path: {encoded}")));
    }
    let path: Vec<String> = rest.split('/').map(|s| s.replace("~1", "/").replace("~0", "~")).collect();
    if encode_setting_path(&path)? != encoded {
        return Err(invalid(format!("Non-canonical setting path: {encoded}")));
    }
    Ok(path)
}

/// Keys sorted the way JavaScript's default `sort()` orders strings.
pub fn sorted_utf16<'a>(keys: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let mut v: Vec<String> = keys.into_iter().cloned().collect();
    v.sort_by(|a, b| cmp_utf16(a, b));
    v.dedup();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_ids_match_json_stringify() {
        assert_eq!(Addr::Setting(vec!["theme".into()]).id(), r#"["setting","theme"]"#);
        assert_eq!(Addr::field("hosts", "h1", "label").id(), r#"["entity-field","hosts","h1","label"]"#);
        assert_eq!(
            Addr::field("hosts", "a\"b\\c\u{1}\u{1F600}", "x/y").id(),
            "[\"entity-field\",\"hosts\",\"a\\\"b\\\\c\\u0001\u{1F600}\",\"x/y\"]"
        );
        assert_eq!(Addr::entry_presence("customGroups", "\u{7f}\u{2028}\u{1b}").id(),
            "[\"string-entry-presence\",\"customGroups\",\"\u{7f}\u{2028}\\u001b\"]");
        // serde_json agrees for valid Unicode; pin it so a change is noticed.
        let via_serde = serde_json::to_string(&["entity-field", "hosts", "a\"b\\c\u{1}\u{1b}\u{8}/\u{7f}", "x"]).unwrap();
        assert_eq!(Addr::field("hosts", "a\"b\\c\u{1}\u{1b}\u{8}/\u{7f}", "x").id(), via_serde);
    }

    #[test]
    fn setting_paths_round_trip_and_reject_non_canonical() {
        let p = vec!["key/with~escapes".to_string()];
        assert_eq!(encode_setting_path(&p).unwrap(), "/key~1with~0escapes");
        assert_eq!(decode_setting_path("/key~1with~0escapes").unwrap(), p);
        assert_eq!(decode_setting_path("/~01").unwrap(), vec!["~1".to_string()]);
        for bad in ["/a~2", "/a~", "/a//b", "/a/", "//", "/", "", "a"] {
            assert!(decode_setting_path(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn hlc_ticks() {
        let h = Hlc { wall: 100, logical: 5 };
        assert_eq!(h.tick(50).unwrap(), Hlc { wall: 100, logical: 6 });
        assert_eq!(h.tick(200).unwrap(), Hlc { wall: 200, logical: 0 });
        assert_eq!(Hlc::default().tick(-5).unwrap(), Hlc { wall: 0, logical: 1 });
        assert!(Hlc { wall: 1, logical: MAX_SAFE }.tick(0).is_err());
    }

    fn cand(dev: &str, n: u64, hlc: (u64, u64), p: Payload) -> Candidate {
        Candidate { dot: Dot::new(dev, n), context: vec![], hlc: Hlc { wall: hlc.0, logical: hlc.1 }, payload: p }
    }

    #[test]
    fn winner_order() {
        let v = |x: i64| Payload::Value(Value::from(x));
        // Values beat newer tombstones.
        let r = Register { candidates: vec![cand("a", 1, (1, 0), v(1)), cand("b", 1, (9, 0), Payload::Tombstone)] };
        assert_eq!(r.winner().dot.device, "a");
        assert!(r.conflicted());
        // Device tie-break by code units: "a" > "B", "device-ä" > "device-z".
        let r = Register { candidates: vec![cand("a", 1, (1, 0), v(1)), cand("B", 1, (1, 0), v(2))] };
        assert_eq!(r.winner().dot.device, "a");
        let r = Register { candidates: vec![cand("device-z", 1, (1, 0), v(1)), cand("device-ä", 1, (1, 0), v(2))] };
        assert_eq!(r.winner().dot.device, "device-ä");
        let r = Register {
            candidates: vec![cand("\u{1F600}", 1, (1, 0), v(1)), cand("\u{FF61}", 1, (1, 0), v(2))],
        };
        assert_eq!(r.winner().dot.device, "\u{FF61}");
        // Equal values are not a conflict, and two tombstones aren't either.
        let r = Register {
            candidates: vec![cand("a", 1, (1, 0), Payload::Tombstone), cand("b", 1, (1, 0), Payload::Tombstone)],
        };
        assert!(!r.conflicted());
    }
}
