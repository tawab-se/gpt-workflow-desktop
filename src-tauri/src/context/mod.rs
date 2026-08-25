//! Manual context: pinning, the denylist, and Phase 2's context resolution.
//! AGENTS.md section 15. Automatic discovery (Probe, search, symbol map,
//! error-trace extraction) is Phase 6 — this module only ever resolves
//! pinned files.

pub mod denylist;
pub mod pins;
