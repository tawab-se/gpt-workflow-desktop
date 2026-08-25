//! Git operations. AGENTS.md section 4's Git layer; section 11 is the spec.
//!
//! Phase 3 shipped checkpoint creation (decision C3); Phase 4 adds revert.
//! Nothing here ever touches a remote, a branch, or any ref other than
//! `HEAD`.

pub mod checkpoint;
pub mod revert;

pub use checkpoint::{create_checkpoint, Checkpoint, CheckpointError, CheckpointRequest};
pub use revert::{restore_snapshot, revert_to_commit, RevertError};
