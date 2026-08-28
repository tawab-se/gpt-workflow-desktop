//! Bounded read-only agent orchestration.

pub mod orchestrator;
pub mod tools;

use serde::{Deserialize, Serialize};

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
}
