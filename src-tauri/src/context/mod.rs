//! Context: which files reach a prompt. AGENTS.md section 4's Context
//! layer; section 15 is the spec.
//!
//! Phase 2 shipped the denylist and manual pinning (`pins`). Phase 6 adds
//! discovery: the Probe sidecar client (`sidecar`), query construction
//! (`query`), error-trace extraction (`error_trace`), the symbol map
//! (`symbol_map`), and the precedence assembly that merges them
//! (`assemble`). The Runner and the chat command call `assemble::resolve`
//! before a request is dispatched — never the Model layer.

pub mod assemble;
pub mod denylist;
pub mod discover;
pub mod error_trace;
pub mod git_context;
pub mod pins;
pub mod query;
pub mod sidecar;
pub mod skip;
pub mod symbol_map;
