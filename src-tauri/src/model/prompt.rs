//! Prompt assembly. AGENTS.md section 16: "base system prompt, project
//! `instructions`, the changeset JSON schema and format guidance (section 9),
//! the resolved context set from section 15, conversation history, and the
//! current user message." Phase 2 has no schema (Phase 3) and no automatic
//! discovery (Phase 6) — only pinned files reach "resolved context set."
//!
//! The base prompt lives in one file, `prompts/base.md` (section 16) —
//! nothing here hardcodes prompt text.

use crate::model::HistoryMessage;

const BASE_PROMPT: &str = include_str!("prompts/base.md");

/// One resolved context file, ready to be inlined into the prompt.
pub struct ContextFile<'a> {
    pub path: &'a str,
    pub content: &'a str,
}

/// Builds the system prompt: base, then project instructions, then the
/// resolved context set. History and the user message are separate
/// `HistoryMessage`/`String` values on `ChatRequest`, not part of this string,
/// so the OpenAI mapping in `openai.rs` can place them as their own
/// `messages[]` entries.
pub fn system_prompt(project_instructions: &str, context: &[ContextFile<'_>]) -> String {
    let mut out = String::from(BASE_PROMPT);

    if !project_instructions.trim().is_empty() {
        out.push_str("\n\n---\n\nProject-specific instructions:\n\n");
        out.push_str(project_instructions.trim());
    }

    if !context.is_empty() {
        out.push_str("\n\n---\n\nThe following project files were pinned by the user and are provided as context:\n");
        for file in context {
            out.push_str("\n### ");
            out.push_str(file.path);
            out.push_str("\n\n```\n");
            out.push_str(file.content);
            out.push_str("\n```\n");
        }
    }

    out
}

/// Turns the stored transcript (oldest first) into `HistoryMessage`s the
/// model layer sends. `tool_result` rows (Phase 5's repair feedback) are
/// passed through unchanged — the model layer does not interpret roles, it
/// only forwards them.
pub fn history_from_messages(messages: &[crate::store::messages::Message]) -> Vec<HistoryMessage> {
    messages
        .iter()
        .map(|m| HistoryMessage {
            role: m.role,
            content: m.content.clone(),
        })
        .collect()
}
