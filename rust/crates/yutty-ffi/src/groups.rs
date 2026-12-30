//! Host groups: the tree, and renaming or moving a group.

use yutty_vault::groups::{self, GroupDefaultsInput as VaultGroupDefaultsInput, GroupProblem};

use crate::FfiError;
use crate::vault::Vault;

#[derive(Debug, Clone, uniffi::Record)]
pub struct GroupDefaultsRecord {
    pub path: String,
    pub username: Option<String>,
    pub port: Option<u16>,
    pub identity_id: Option<String>,
    pub direct_proxy: bool,
    pub proxy: Option<String>,
    pub startup_command: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct GroupDefaultsInput {
    pub username: Option<String>,
    pub port: Option<u16>,
    pub identity_id: Option<String>,
    pub direct_proxy: bool,
    pub startup_command: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct GroupRecord {
    pub path: String,
    pub name: String,
    pub parent: Option<String>,
    /// Hosts directly in the group.
    pub hosts: u32,
    /// Hosts in the group and all its subgroups.
    pub total_hosts: u32,
}

/// Why a group cannot be renamed or moved as asked.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum GroupEditProblem {
    EmptyName,
    InvalidName,
    NotFound,
    IntoItself,
    Exists { path: String },
}

fn problem(p: GroupProblem) -> GroupEditProblem {
    match p {
        GroupProblem::EmptyName => GroupEditProblem::EmptyName,
        GroupProblem::InvalidName => GroupEditProblem::InvalidName,
        GroupProblem::NotFound => GroupEditProblem::NotFound,
        GroupProblem::IntoItself => GroupEditProblem::IntoItself,
        GroupProblem::Exists(path) => GroupEditProblem::Exists { path },
    }
}

#[uniffi::export]
impl Vault {
    /// Every group, sorted by path, ancestors of named groups included.
    pub fn groups(&self) -> Vec<GroupRecord> {
        self.with_state(groups::groups)
            .into_iter()
            .map(|g| GroupRecord {
                path: g.path,
                name: g.name,
                parent: g.parent,
                hosts: g.hosts as u32,
                total_hosts: g.total_hosts as u32,
            })
            .collect()
    }

    /// What is wrong with renaming `path` to `name` under `parent`, if anything.
    pub fn check_group_edit(&self, path: String, name: String, parent: Option<String>) -> Option<GroupEditProblem> {
        self.with_state(|s| groups::check_move(s, &path, &name, parent.as_deref()).err().map(problem))
    }

    /// Renames or moves a group with everything under it, as the desktop
    /// does; returns the new path.
    pub fn edit_group(&self, path: String, name: String, parent: Option<String>) -> Result<String, FfiError> {
        let mut to = String::new();
        self.apply(|s| {
            let (next, ms) = groups::move_group(s, &path, &name, parent.as_deref())
                .map_err(|e| yutty_vault::crdt::CrdtError::Mutation(e.to_string()))?;
            to = next;
            Ok(ms)
        })?;
        Ok(to)
    }

    /// SSH defaults configured directly on `path`.
    pub fn group_defaults(&self, path: String) -> GroupDefaultsRecord {
        let d = self.with_state(|s| groups::group_defaults_view(s, &path));
        GroupDefaultsRecord {
            path: d.path,
            username: d.username,
            port: d.port,
            identity_id: d.identity_id,
            direct_proxy: d.direct_proxy,
            proxy: d.proxy,
            startup_command: d.startup_command,
        }
    }

    /// Saves per-field edits to a group's SSH defaults, leaving desktop-only
    /// fields untouched.
    pub fn save_group_defaults(&self, path: String, input: GroupDefaultsInput) -> Result<(), FfiError> {
        let input = VaultGroupDefaultsInput {
            username: input.username,
            port: input.port,
            identity_id: input.identity_id,
            direct_proxy: input.direct_proxy,
            startup_command: input.startup_command,
        };
        self.apply(|s| groups::save_group_defaults(s, &path, &input))
    }
}
