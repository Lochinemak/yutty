//! Host groups: the tree the desktop shows, and renaming or moving a group
//! the way the desktop does (see docs/protocol/groups.md).
//!
//! A group is a `/`-separated path. It exists when a `customGroups` entry, a
//! `groupConfigs` entity (keyed by path) or a host's `group` names it, and
//! every ancestor of such a path exists too.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use crate::crdt::materialize::{materialize_entities, materialize_strings};
use crate::crdt::model::{Addr, State, winner_value};
use crate::crdt::Mutation;

/// One group of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupInfo {
    pub path: String,
    /// The last segment.
    pub name: String,
    /// `None` at the top level.
    pub parent: Option<String>,
    /// Hosts placed directly in this group.
    pub hosts: usize,
    /// Hosts in this group and every group under it.
    pub total_hosts: usize,
}

/// Why a rename or move cannot be done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupProblem {
    /// The name is empty after trimming.
    EmptyName,
    /// The name holds `/` or `\`.
    InvalidName,
    /// No such group.
    NotFound,
    /// The new parent is the group itself or one of its subgroups.
    IntoItself,
    /// A group already has the new path; groups are never merged.
    Exists(String),
}

impl std::fmt::Display for GroupProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GroupProblem::EmptyName => write!(f, "a group needs a name"),
            GroupProblem::InvalidName => write!(f, "a group name cannot contain / or \\"),
            GroupProblem::NotFound => write!(f, "the group no longer exists"),
            GroupProblem::IntoItself => write!(f, "a group cannot be moved inside itself"),
            GroupProblem::Exists(p) => write!(f, "group \"{p}\" already exists"),
        }
    }
}

fn present_rows(state: &State, collection: &str) -> Vec<Map<String, Value>> {
    materialize_entities(state.collections.get(collection))
}

fn host_group(row: &Map<String, Value>) -> Option<&str> {
    row.get("group").and_then(Value::as_str).map(str::trim).filter(|g| !g.is_empty())
}

/// Every path a part of the vault names, without its ancestors.
fn named_paths(state: &State) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    out.extend(materialize_strings(state.string_collections.get("customGroups")));
    for row in present_rows(state, "groupConfigs") {
        if let Some(p) = row.get("path").and_then(Value::as_str) {
            out.insert(p.to_string());
        }
    }
    for row in present_rows(state, "hosts") {
        if let Some(g) = host_group(&row) {
            out.insert(g.to_string());
        }
    }
    out.retain(|p| !p.is_empty());
    out
}

/// The path and all its ancestors, built from non-empty segments.
fn with_ancestors(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for seg in path.split('/').filter(|s| !s.is_empty()) {
        if !cur.is_empty() {
            cur.push('/');
        }
        cur.push_str(seg);
        out.push(cur.clone());
    }
    out
}

/// The canonical form the desktop's tree gives a path: empty segments dropped.
fn tree_path(path: &str) -> String {
    with_ancestors(path).pop().unwrap_or_default()
}

/// Every group, sorted by path.
pub fn groups(state: &State) -> Vec<GroupInfo> {
    let mut all: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for p in named_paths(state) {
        for a in with_ancestors(&p) {
            all.entry(a).or_default();
        }
    }
    for row in present_rows(state, "hosts") {
        let Some(g) = host_group(&row) else { continue };
        let g = tree_path(g);
        let chain = with_ancestors(&g);
        for a in &chain {
            all.entry(a.clone()).or_default().1 += 1;
        }
        if let Some(last) = chain.last() {
            all.entry(last.clone()).or_default().0 += 1;
        }
    }
    all.into_iter()
        .map(|(path, (hosts, total_hosts))| {
            let (parent, name) = match path.rsplit_once('/') {
                Some((p, n)) => (Some(p.to_string()), n.to_string()),
                None => (None, path.clone()),
            };
            GroupInfo { path, name, parent, hosts, total_hosts }
        })
        .collect()
}

fn in_subtree(path: &str, root: &str) -> bool {
    path == root || path.strip_prefix(root).is_some_and(|rest| rest.starts_with('/'))
}

fn renamed(path: &str, from: &str, to: &str) -> String {
    format!("{to}{}", &path[from.len()..])
}

/// The new path for `from` named `name` under `parent`, or why not.
pub fn check_move(state: &State, from: &str, name: &str, parent: Option<&str>) -> Result<String, GroupProblem> {
    let name = name.trim();
    if name.is_empty() {
        return Err(GroupProblem::EmptyName);
    }
    if name.contains('/') || name.contains('\\') {
        return Err(GroupProblem::InvalidName);
    }
    let existing: BTreeSet<String> = groups(state).into_iter().map(|g| g.path).collect();
    if !existing.contains(from) {
        return Err(GroupProblem::NotFound);
    }
    let parent = parent.map(str::trim).filter(|p| !p.is_empty());
    if let Some(p) = parent {
        if in_subtree(p, from) {
            return Err(GroupProblem::IntoItself);
        }
        if !existing.contains(p) {
            return Err(GroupProblem::NotFound);
        }
    }
    let to = match parent {
        Some(p) => format!("{p}/{name}"),
        None => name.to_string(),
    };
    if to == from {
        return Ok(to);
    }
    // Stricter than the desktop: a path that exists only through hosts
    // counts too, so a move never silently merges two groups.
    for p in existing.iter().filter(|p| in_subtree(p, from)) {
        let next = renamed(p, from, &to);
        if existing.contains(&next) && !in_subtree(&next, from) {
            return Err(GroupProblem::Exists(next));
        }
    }
    Ok(to)
}

/// A snippet's target groups with the subtree renamed, normalized and
/// de-duplicated as the desktop does.
fn remap_targets(targets: &[Value], from: &str, to: &str) -> Vec<Value> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for t in targets {
        let Some(s) = t.as_str() else {
            out.push(t.clone());
            continue;
        };
        let norm = s
            .replace('\\', "/")
            .split('/')
            .map(str::trim)
            .filter(|seg| !seg.is_empty())
            .collect::<Vec<_>>()
            .join("/");
        if norm.is_empty() {
            continue;
        }
        let next = if in_subtree(&norm, from) { renamed(&norm, from, to) } else { norm };
        if seen.insert(next.clone()) {
            out.push(Value::String(next));
        }
    }
    out
}

/// Renames or moves group `from` (and everything under it) to `name` under
/// `parent`. Returns the new path and the writes, which are what the
/// desktop's own rename produces: each host's `group`; delete-old plus
/// add-new for `customGroups` entries, at the old position; delete-old plus
/// create-new for `groupConfigs` (keyed by path), every field kept; and
/// snippets' `targetGroups`.
pub fn move_group(
    state: &State,
    from: &str,
    name: &str,
    parent: Option<&str>,
) -> Result<(String, Vec<Mutation>), GroupProblem> {
    let to = check_move(state, from, name, parent)?;
    let mut out = Vec::new();
    if to == from {
        return Ok((to, out));
    }

    for p in materialize_strings(state.string_collections.get("customGroups")) {
        if !in_subtree(&p, from) {
            continue;
        }
        let position = winner_value(state.register(&Addr::entry_position("customGroups", &p))).cloned();
        out.push(Mutation::StringEntryDelete { collection: "customGroups".into(), value: p.clone() });
        out.push(Mutation::StringEntryAdd { collection: "customGroups".into(), value: renamed(&p, from, &to), position });
    }

    for row in present_rows(state, "groupConfigs") {
        let Some(id) = row.get("id").and_then(Value::as_str).map(String::from) else { continue };
        if !in_subtree(&id, from) {
            continue;
        }
        let next = renamed(&id, from, &to);
        let mut value = row.clone();
        value.insert("id".into(), json!(next));
        value.insert("path".into(), json!(next));
        let position = winner_value(state.register(&Addr::position("groupConfigs", &id))).cloned();
        out.push(Mutation::EntityDelete { collection: "groupConfigs".into(), entity_id: id });
        out.push(Mutation::EntityUpsert { collection: "groupConfigs".into(), entity_id: next, value, position });
    }

    for row in present_rows(state, "hosts") {
        let (Some(id), Some(g)) = (row.get("id").and_then(Value::as_str), row.get("group").and_then(Value::as_str)) else {
            continue;
        };
        if in_subtree(g, from) {
            out.push(Mutation::EntityFieldSet {
                collection: "hosts".into(),
                entity_id: id.into(),
                field: "group".into(),
                value: json!(renamed(g, from, &to)),
            });
        }
    }

    for row in present_rows(state, "snippets") {
        let (Some(id), Some(targets)) = (row.get("id").and_then(Value::as_str), row.get("targetGroups").and_then(Value::as_array))
        else {
            continue;
        };
        let next = remap_targets(targets, from, &to);
        if &next != targets {
            out.push(Mutation::EntityFieldSet {
                collection: "snippets".into(),
                entity_id: id.into(),
                field: "targetGroups".into(),
                value: Value::Array(next),
            });
        }
    }
    Ok((to, out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crdt::{apply_batch, materialize_payload};

    fn state() -> State {
        let ms = vec![
            Mutation::StringEntryAdd { collection: "customGroups".into(), value: "prod".into(), position: Some(json!(1)) },
            Mutation::StringEntryAdd { collection: "customGroups".into(), value: "prod/web".into(), position: Some(json!(2)) },
            Mutation::StringEntryAdd { collection: "customGroups".into(), value: "lab".into(), position: Some(json!(3)) },
            Mutation::EntityUpsert {
                collection: "groupConfigs".into(),
                entity_id: "prod/web".into(),
                value: json!({"id": "prod/web", "path": "prod/web", "order": 2000, "username": "deploy"}).as_object().unwrap().clone(),
                position: Some(json!(0)),
            },
            Mutation::EntityUpsert {
                collection: "hosts".into(),
                entity_id: "h1".into(),
                value: json!({"id": "h1", "hostname": "a", "group": "prod/web"}).as_object().unwrap().clone(),
                position: None,
            },
            Mutation::EntityUpsert {
                collection: "hosts".into(),
                entity_id: "h2".into(),
                value: json!({"id": "h2", "hostname": "b", "group": "prod"}).as_object().unwrap().clone(),
                position: None,
            },
            Mutation::EntityUpsert {
                collection: "hosts".into(),
                entity_id: "h3".into(),
                value: json!({"id": "h3", "hostname": "c", "group": "imported/x"}).as_object().unwrap().clone(),
                position: None,
            },
            Mutation::EntityUpsert {
                collection: "snippets".into(),
                entity_id: "s".into(),
                value: json!({"id": "s", "label": "s", "command": "ls", "targetGroups": ["prod/web", "lab", " prod / web "]})
                    .as_object()
                    .unwrap()
                    .clone(),
                position: None,
            },
        ];
        apply_batch(&State::default(), "dev", 1_000, &ms).unwrap()
    }

    #[test]
    fn lists_the_tree_with_counts() {
        let g = groups(&state());
        let by: BTreeMap<_, _> = g.iter().map(|x| (x.path.as_str(), (x.hosts, x.total_hosts))).collect();
        assert_eq!(by["prod"], (1, 2));
        assert_eq!(by["prod/web"], (1, 1));
        assert_eq!(by["lab"], (0, 0));
        assert_eq!(by["imported"], (0, 1), "an ancestor known only through a host");
        assert_eq!(by["imported/x"], (1, 1));
        let web = g.iter().find(|x| x.path == "prod/web").unwrap();
        assert_eq!((web.name.as_str(), web.parent.as_deref()), ("web", Some("prod")));
    }

    #[test]
    fn rename_moves_the_whole_subtree() {
        let s = state();
        let (to, ms) = move_group(&s, "prod", "live", None).unwrap();
        assert_eq!(to, "live");
        let after = apply_batch(&s, "dev", 2_000, &ms).unwrap();
        let p = materialize_payload(&after, 0).unwrap();
        assert_eq!(p["customGroups"], json!(["live", "live/web", "lab"]), "same order as before");
        assert_eq!(p["groupConfigs"], json!([{"path": "live/web", "order": 2000, "username": "deploy"}]));
        let groups_of: BTreeMap<_, _> =
            p["hosts"].as_array().unwrap().iter().map(|h| (h["id"].as_str().unwrap(), h["group"].as_str().unwrap())).collect();
        assert_eq!(groups_of["h1"], "live/web");
        assert_eq!(groups_of["h2"], "live");
        assert_eq!(groups_of["h3"], "imported/x");
        assert_eq!(p["snippets"][0]["targetGroups"], json!(["live/web", "lab"]));
    }

    #[test]
    fn move_under_another_parent() {
        let s = state();
        let (to, ms) = move_group(&s, "prod/web", "web", Some("lab")).unwrap();
        assert_eq!(to, "lab/web");
        let p = materialize_payload(&apply_batch(&s, "dev", 2_000, &ms).unwrap(), 0).unwrap();
        assert_eq!(p["customGroups"], json!(["prod", "lab/web", "lab"]));
        assert_eq!(p["groupConfigs"][0]["path"], "lab/web");
    }

    #[test]
    fn refuses_what_the_desktop_refuses() {
        let s = state();
        assert_eq!(move_group(&s, "prod", "  ", None).unwrap_err(), GroupProblem::EmptyName);
        assert_eq!(move_group(&s, "prod", "a/b", None).unwrap_err(), GroupProblem::InvalidName);
        assert_eq!(move_group(&s, "prod", "a\\b", None).unwrap_err(), GroupProblem::InvalidName);
        assert_eq!(move_group(&s, "nope", "x", None).unwrap_err(), GroupProblem::NotFound);
        assert_eq!(move_group(&s, "prod", "prod", Some("prod/web")).unwrap_err(), GroupProblem::IntoItself);
        assert_eq!(move_group(&s, "lab", "prod", None).unwrap_err(), GroupProblem::Exists("prod".into()));
        // A path that exists only through a host is taken as well.
        assert_eq!(move_group(&s, "lab", "imported", None).unwrap_err(), GroupProblem::Exists("imported".into()));
    }

    #[test]
    fn unchanged_writes_nothing() {
        let (to, ms) = move_group(&state(), "prod/web", " web ", Some("prod")).unwrap();
        assert_eq!(to, "prod/web");
        assert!(ms.is_empty());
    }

    #[test]
    fn an_implicit_group_can_be_renamed() {
        let s = state();
        let (_, ms) = move_group(&s, "imported", "ssh", None).unwrap();
        let p = materialize_payload(&apply_batch(&s, "dev", 2_000, &ms).unwrap(), 0).unwrap();
        let h3 = p["hosts"].as_array().unwrap().iter().find(|h| h["id"] == "h3").unwrap();
        assert_eq!(h3["group"], "ssh/x");
        assert_eq!(p["customGroups"], json!(["prod", "prod/web", "lab"]));
    }
}
