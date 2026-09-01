//! Project registration business logic: path validation, Git detection, and
//! command suggestion.
//!
//! This is not `store/` (it does not touch the database) and not `ipc/` (it is
//! not a thin command handler) — AGENTS.md section 4 draws the layer boundary
//! at "business logic," and this is exactly that.

pub mod detect;
pub mod port;
pub mod setup;
