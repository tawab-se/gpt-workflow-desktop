//! Bounded read-only agent orchestration.

pub mod catalog;
pub mod orchestrator;
pub mod proposal;
pub mod tools;
pub mod transport;
pub mod user_input;
pub mod verify;

use serde::{Deserialize, Serialize};

use crate::model::ToolCall;

/// The safe runtime ceilings that can end an agent turn (V3 Phase 4). Each maps
/// to a stable code shared with the audit trail and the limit-error path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentLimitKind {
    LocalToolCalls,
    ToolResultTokens,
    AgentRounds,
    WebSearch,
    RepeatedProtocolCorrection,
}

impl AgentLimitKind {
    /// The stable code, matching the strings the loop already used for
    /// `ModelError::AgentLimit` so existing error mapping keeps working.
    pub fn code(self) -> &'static str {
        match self {
            AgentLimitKind::LocalToolCalls => "local_tool_call_limit",
            AgentLimitKind::ToolResultTokens => "tool_token_limit",
            AgentLimitKind::AgentRounds => "agent_round_limit",
            AgentLimitKind::WebSearch => "web_search_limit",
            AgentLimitKind::RepeatedProtocolCorrection => "repeated_protocol_correction",
        }
    }

    /// A short human-readable description of the ceiling for the finalization
    /// prompt's structured limit data.
    pub fn description(self) -> &'static str {
        match self {
            AgentLimitKind::LocalToolCalls => "the local tool-call limit",
            AgentLimitKind::ToolResultTokens => "the tool-result token limit",
            AgentLimitKind::AgentRounds => "the agent round limit",
            AgentLimitKind::WebSearch => "the hosted web-search limit",
            AgentLimitKind::RepeatedProtocolCorrection => {
                "repeated invalid mixing of the terminal proposal with retrieval"
            }
        }
    }
}

/// The factual outcome of one agent turn (V3 Phase 4). These are facts the
/// harness knows reliably — never a semantic classification of the model's
/// prose (answer vs clarification vs blocker are task-contract behaviors, not
/// runtime outcomes).
#[derive(Debug)]
pub enum AgentTurnOutcome {
    /// A terminal round produced user-facing prose and no tool call.
    Responded,
    /// A terminal round produced exactly one `propose_changeset` call.
    Proposed { changeset_call: ToolCall },
    /// A safe ceiling was reached; `final_message` is the finalization prose.
    /// `changeset_call` carries any draft the turn had already built, so
    /// stopping at a ceiling does not throw the work away.
    LimitReached {
        kind: AgentLimitKind,
        final_message: String,
        changeset_call: Option<ToolCall>,
    },
    /// The provider call failed before a terminal outcome. `changeset_call`
    /// carries any draft the turn had already built: a turn that fails on its
    /// twelfth round has as much to lose as one that hits a ceiling there, and
    /// discarding the work was never part of reporting the failure.
    ProviderFailed {
        error: crate::model::ModelError,
        changeset_call: Option<ToolCall>,
    },
    /// The user cancelled the turn, keeping any draft it had staged so far.
    Cancelled { changeset_call: Option<ToolCall> },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentConfig {
    pub enabled: bool,
    pub web_search_enabled: bool,
    pub max_rounds: i64,
    pub max_local_tool_calls: i64,
    pub max_web_search_calls: i64,
    pub max_tool_tokens: i64,
    pub max_files_per_call: i64,
    pub max_search_results: i64,
    pub timeout_seconds: i64,
    pub max_excerpt_chars: i64,
    pub max_verify_calls: i64,
    pub verify_timeout_seconds: i64,
}
