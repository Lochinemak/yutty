//! Convergent sync (schema 2). Pure logic: no I/O, no clocks; callers pass
//! the wall time in.

pub mod codec;
pub mod diff;
pub mod materialize;
pub mod merge;
pub mod model;
pub mod mutate;
pub mod validate;

pub use codec::{build_payload, read_local_state, read_payload_state, state_to_local_json};
pub use diff::{diff_snapshots, snapshot_mutations};
pub use materialize::materialize_payload;
pub use merge::{dominates, merge_states};
pub use model::{CrdtError, State};
pub use mutate::{Mutation, apply_batch};
pub use validate::validate;

#[cfg(test)]
mod tests;
