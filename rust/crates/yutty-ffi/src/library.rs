//! Snippets and sync conflicts.

use serde_json::Value;
use yutty_vault::conflicts::{self, ConflictAddr};
use yutty_vault::crdt::model::Addr;
use yutty_vault::snippets;

use crate::FfiError;
use crate::vault::Vault;

#[derive(Debug, Clone, uniffi::Record)]
pub struct SnippetRecord {
    pub id: String,
    pub label: String,
    pub command: String,
    pub package: Option<String>,
    pub tags: Vec<String>,
    pub description: Option<String>,
    pub no_auto_run: bool,
    pub line_delay: bool,
    /// A desktop automation script: Yutty cannot run it.
    pub script: bool,
}

/// The text to type for a snippet, in order; pause [`SNIPPET_LINE_DELAY_MS`]
/// between writes. `bracketed`: the terminal has bracketed paste on.
#[uniffi::export]
pub fn snippet_writes(snippet: SnippetRecord, bracketed: bool) -> Vec<String> {
    snippets::run_writes(&from_record(snippet), bracketed)
}

/// The pause between lines of a snippet typed line by line, as on the desktop.
#[uniffi::export]
pub fn snippet_line_delay_ms() -> u32 {
    250
}

fn from_record(r: SnippetRecord) -> snippets::Snippet {
    snippets::Snippet {
        id: r.id,
        label: r.label,
        command: r.command,
        package: r.package,
        tags: r.tags,
        description: r.description,
        no_auto_run: r.no_auto_run,
        line_delay: r.line_delay,
        script: r.script,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ConflictKind {
    /// Kept on one device, deleted on another.
    Presence,
    /// Moved to different places in a list.
    Position,
    Field,
    Setting,
    /// Values at overlapping setting paths.
    SettingStructure,
    /// A group (or other name list) added and removed.
    EntryPresence,
    EntryPosition,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ConflictChoice {
    pub dot: String,
    pub device: String,
    pub this_device: bool,
    pub wall_ms: u64,
    pub deleted: bool,
    /// The value as JSON text; `None` when deleted, and always for a
    /// [`ConflictRecord::secret`] conflict.
    pub value_json: Option<String>,
    /// For a setting-structure conflict: the setting this value is at.
    pub setting_path: Option<Vec<String>>,
    pub selected: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ConflictRecord {
    pub key: String,
    pub kind: ConflictKind,
    /// `hosts`, `keys`, … for entity and name-list conflicts.
    pub collection: Option<String>,
    /// The entity ID, or the name for a name-list conflict.
    pub item: Option<String>,
    /// The entity's label when it has one.
    pub item_label: Option<String>,
    pub field: Option<String>,
    /// Setting path(s), dot-joined.
    pub setting: Option<String>,
    pub secret: bool,
    pub choices: Vec<ConflictChoice>,
}

#[uniffi::export]
impl Vault {
    /// Every snippet, in the vault's order.
    pub fn snippets(&self) -> Vec<SnippetRecord> {
        self.with_state(|st| {
            snippets::snippets(st)
                .into_iter()
                .map(|s| SnippetRecord {
                    id: s.id,
                    label: s.label,
                    command: s.command,
                    package: s.package,
                    tags: s.tags,
                    description: s.description,
                    no_auto_run: s.no_auto_run,
                    line_delay: s.line_delay,
                    script: s.script,
                })
                .collect()
        })
    }

    /// Fields where devices wrote different values concurrently, in the
    /// desktop's order.
    pub fn conflicts(&self) -> Result<Vec<ConflictRecord>, FfiError> {
        let me = self.device_id();
        self.with_state(|st| {
            let list = conflicts::conflicts(st).map_err(crate::vault::vault_err)?;
            Ok(list.into_iter().map(|c| record(st, &me, c)).collect())
        })
    }

    /// Keeps the choice `dot` of conflict `key` everywhere (after the next
    /// upload). Fails when a sync changed the conflict meanwhile.
    pub fn resolve_conflict(&self, key: String, dot: String) -> Result<(), FfiError> {
        self.apply(|st| conflicts::resolve(st, &key, &dot).map(|m| vec![m]))
    }
}

fn record(st: &yutty_vault::crdt::State, me: &str, c: conflicts::Conflict) -> ConflictRecord {
    let joined = |p: &[String]| p.join(".");
    let (kind, collection, item, field, setting) = match &c.addr {
        ConflictAddr::Register(Addr::Presence { collection, entity }) => (ConflictKind::Presence, Some(collection), Some(entity), None, None),
        ConflictAddr::Register(Addr::Position { collection, entity }) => (ConflictKind::Position, Some(collection), Some(entity), None, None),
        ConflictAddr::Register(Addr::Field { collection, entity, field }) => {
            (ConflictKind::Field, Some(collection), Some(entity), Some(field.clone()), None)
        }
        ConflictAddr::Register(Addr::Setting(p)) => (ConflictKind::Setting, None, None, None, Some(joined(p))),
        ConflictAddr::SettingStructure(ps) => {
            (ConflictKind::SettingStructure, None, None, None, Some(ps.iter().map(|p| joined(p)).collect::<Vec<_>>().join(", ")))
        }
        ConflictAddr::Register(Addr::EntryPresence { collection, value }) => {
            (ConflictKind::EntryPresence, Some(collection), Some(value), None, None)
        }
        ConflictAddr::Register(Addr::EntryPosition { collection, value }) => {
            (ConflictKind::EntryPosition, Some(collection), Some(value), None, None)
        }
    };
    let entity_kind = matches!(kind, ConflictKind::Presence | ConflictKind::Position | ConflictKind::Field);
    let item_label = match (collection, item) {
        (Some(col), Some(id)) if entity_kind => label_of(st, col, id),
        _ => None,
    };
    ConflictRecord {
        key: c.key,
        kind,
        collection: collection.cloned(),
        item: item.cloned(),
        item_label,
        field,
        setting,
        secret: c.secret,
        choices: c
            .candidates
            .into_iter()
            .map(|k| ConflictChoice {
                this_device: k.device == me,
                value_json: if c.secret { None } else { k.value.as_ref().map(Value::to_string) },
                dot: k.dot,
                device: k.device,
                wall_ms: k.wall_ms,
                deleted: k.tombstone,
                setting_path: k.setting_path,
                selected: k.selected,
            })
            .collect(),
    }
}

/// What the desktop shows an entity as, if anything: even a deleted one
/// keeps its fields.
fn label_of(st: &yutty_vault::crdt::State, collection: &str, id: &str) -> Option<String> {
    let ent = st.entity(collection, id)?;
    ["label", "name", "hostname"].iter().find_map(|f| {
        let v = ent.fields.get(*f)?.winner().payload.value()?.as_str()?.trim();
        (!v.is_empty()).then(|| v.to_string())
    })
}
