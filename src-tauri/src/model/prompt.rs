//! Prompt assembly. AGENTS.md section 16: "base system prompt, project
//! `instructions`, the changeset JSON schema and format guidance (section 9),
//! the resolved context set from section 15, conversation history, and the
//! current user message." Context supplies deterministic seed files and the
//! bounded Agent may request additional read-only files on supported providers.
//!
//! Prompt text lives in `prompts/base.md` and `prompts/changeset.md`
//! (decision C7) — nothing here hardcodes prompt text.

use std::collections::HashMap;

use crate::changeset::schema::{self, TOOL_NAME};
use crate::model::{HistoryMessage, ToolSpec};
use crate::store::messages::{DeliveryStatus, Message, Role};

const BASE_PROMPT: &str = include_str!("prompts/base.md");
const CHANGESET_GUIDANCE: &str = include_str!("prompts/changeset.md");

/// One resolved context file, ready to be inlined into the prompt.
pub struct ContextFile<'a> {
    pub path: &'a str,
    pub content: &'a str,
}

/// What a past assistant turn's changeset is flattened to (decision C5).
/// Built by IPC from store rows; the model layer never sees a connection.
#[derive(Debug, Clone)]
pub struct ChangesetSummary {
    pub id: i64,
    pub status: &'static str,
    pub summary: String,
    pub paths: Vec<String>,
}

/// Builds the system prompt in section 16's order: base, project
/// instructions, changeset guidance, resolved context. History and the user
/// message are separate values on `ChatRequest`, so `openai.rs` can place
/// them as their own `messages[]` entries.
pub fn system_prompt(
    project_instructions: &str,
    symbol_map: Option<&str>,
    context: &[ContextFile<'_>],
) -> String {
    let mut out = String::from(BASE_PROMPT);

    if !project_instructions.trim().is_empty() {
        out.push_str("\n\n---\n\nProject-specific instructions:\n\n");
        out.push_str(&serde_json::to_string(project_instructions.trim()).unwrap_or_default());
    }

    out.push_str("\n\n---\n\n");
    out.push_str(CHANGESET_GUIDANCE.trim_end());

    // Section 15 mode 1: the outline exists so the model can name the file
    // it wants, not so it can read the whole repository.
    if let Some(map) = symbol_map {
        out.push_str(
            "\n\n---\n\nProject outline (file: line: symbol). These files are NOT included \
             below unless listed there; if you need one, say so rather than guessing its contents:\n\n",
        );
        out.push_str(&serde_json::to_string(map.trim_end()).unwrap_or_default());
    }

    if !context.is_empty() {
        out.push_str(
            "\n\n---\n\nThe following project files and code blocks are provided as context:\n",
        );
        for file in context {
            let block = serde_json::json!({
                "type": "project_context",
                "source": "resolved_context",
                "path": file.path,
                "content": file.content,
            });
            out.push('\n');
            out.push_str(&block.to_string());
        }
    }

    out
}

/// The one tool (decision C1), carrying section 9's schema with `strict`
/// set (decision C2).
pub fn changeset_tool() -> ToolSpec {
    ToolSpec {
        name: TOOL_NAME.to_owned(),
        description: "Propose a set of file edits for the user to review as a diff and apply. \
                      Use it whenever the user asks for a change to the project."
            .to_owned(),
        parameters: schema::json_schema(),
        strict: true,
    }
}

/// Turns the stored transcript (oldest first) into `HistoryMessage`s.
///
/// Decision C5: an assistant row that carried a changeset is replayed as its
/// prose followed by one line naming the proposal and its fate; tool-call
/// pairs are never replayed. `tool_result` rows pass through unchanged — the
/// model layer does not interpret roles, it only forwards them.
pub fn history_from_messages(
    messages: &[Message],
    changesets: &HashMap<i64, ChangesetSummary>,
) -> Vec<HistoryMessage> {
    messages
        .iter()
        .filter(|message| {
            message.role != Role::Assistant || message.delivery_status == DeliveryStatus::Completed
        })
        .map(|m| {
            let mut content = m.content.clone();
            if m.role == Role::Assistant {
                if let Some(summary) = m.changeset_id.and_then(|id| changesets.get(&id)) {
                    if !content.is_empty() {
                        content.push_str("\n\n");
                    }
                    content.push_str(&flatten(summary));
                }
            }
            HistoryMessage {
                role: m.role,
                content,
            }
        })
        .collect()
}

fn flatten(summary: &ChangesetSummary) -> String {
    let shown: Vec<&str> = summary.paths.iter().take(8).map(String::as_str).collect();
    let more = summary.paths.len().saturating_sub(shown.len());
    let mut files = shown.join(", ");
    if more > 0 {
        files.push_str(&format!(", +{more} more"));
    }
    format!(
        "[Proposed changeset #{} ({}): {} — {} files: {}]",
        summary.id,
        summary.status,
        summary.summary,
        summary.paths.len(),
        files
    )
}
