//! Prompt assembly. AGENTS.md section 16: "base system prompt, project
//! `instructions`, the changeset JSON schema and format guidance (section 9),
//! the resolved context set from section 15, conversation history, and the
//! current user message." Context supplies deterministic seed files and the
//! bounded Agent may request additional read-only files on supported providers.
//!
//! Prompt text lives in the focused files under `prompts/` (decision C7) —
//! nothing here hardcodes behavioral prompt prose.

use std::collections::HashMap;

use serde::Serialize;

use crate::agent::tools::ToolRegistry;
use crate::agent::AgentConfig;
use crate::changeset::schema::{self, TOOL_NAME};
use crate::model::{HistoryMessage, ToolSpec};
use crate::store::messages::{DeliveryStatus, Message, Role};
use crate::store::projects::Project;
use crate::store::settings::Settings;

const BASE_PROMPT: &str = include_str!("prompts/base.md");
const CHANGESET_GUIDANCE: &str = include_str!("prompts/changeset.md");
const REPAIR_GUIDANCE: &str = include_str!("prompts/repair.md");
const REFORMAT_GUIDANCE: &str = include_str!("prompts/reformat.md");
pub const PROMPT_VERSION: &str = "devloop-agent-v3.1";

/// Selects task-specific system guidance without inferring intent from the
/// current message text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptMode {
    Interactive,
    Repair,
    Reformat,
    LimitFinalization,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptSectionKind {
    Core,
    TaskContract,
    ProposalContract,
    ProjectGuidance,
    RuntimeContract,
    ProjectOutline,
    ProjectEvidence,
}

#[derive(Debug, Clone)]
pub struct PromptSection {
    pub kind: PromptSectionKind,
    pub content: String,
    pub trusted: bool,
    pub cache_stable: bool,
    pub reason: &'static str,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeLimits {
    pub max_rounds: i64,
    pub max_local_tool_calls: i64,
    pub max_web_search_calls: i64,
    pub max_tool_tokens: i64,
    pub max_files_per_call: i64,
    pub max_search_results: i64,
    pub timeout_seconds: i64,
    pub max_excerpt_chars: i64,
    pub run_budget_usd: f64,
    pub daily_budget_usd: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPromptState {
    pub id: i64,
    pub name: String,
    pub is_git: bool,
    pub discovery_enabled: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunPromptState {
    pub run_id: i64,
    pub repair_attempt: i64,
    pub failed_stage: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeContract {
    pub mode: PromptMode,
    pub agent_enabled: bool,
    pub may_read_project: bool,
    pub may_search_web: bool,
    pub may_propose_changes: bool,
    pub may_write_project: bool,
    pub may_execute_commands: bool,
    pub available_tools: Vec<String>,
    pub limits: RuntimeLimits,
    pub project_state: ProjectPromptState,
    pub run_state: Option<RunPromptState>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptSectionManifest {
    pub kind: PromptSectionKind,
    pub reason: &'static str,
    pub trusted: bool,
    pub cache_stable: bool,
    pub rendered: bool,
    pub characters: usize,
    pub estimated_tokens: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptManifest {
    pub version: &'static str,
    pub mode: PromptMode,
    pub sections: Vec<PromptSectionManifest>,
    pub available_tools: Vec<String>,
    pub estimated_tokens: i64,
    pub evidence_blocks: usize,
}

#[derive(Debug, Clone)]
pub struct PromptBundle {
    pub sections: Vec<PromptSection>,
    pub runtime: RuntimeContract,
    pub manifest: PromptManifest,
}

pub fn runtime_contract(
    project: &Project,
    settings: &Settings,
    agent: &AgentConfig,
    registry: &ToolRegistry,
    mode: PromptMode,
    run_state: Option<RunPromptState>,
) -> RuntimeContract {
    RuntimeContract {
        mode,
        agent_enabled: agent.enabled,
        may_read_project: agent.enabled,
        may_search_web: registry.web_search_enabled(),
        may_propose_changes: registry
            .available_names()
            .iter()
            .any(|name| name == TOOL_NAME),
        may_write_project: false,
        may_execute_commands: false,
        available_tools: registry.available_names(),
        limits: RuntimeLimits {
            max_rounds: agent.max_rounds,
            max_local_tool_calls: agent.max_local_tool_calls,
            max_web_search_calls: agent.max_web_search_calls,
            max_tool_tokens: agent.max_tool_tokens,
            max_files_per_call: agent.max_files_per_call,
            max_search_results: agent.max_search_results,
            timeout_seconds: agent.timeout_seconds,
            max_excerpt_chars: agent.max_excerpt_chars,
            run_budget_usd: settings.guards.run_budget_usd,
            daily_budget_usd: settings.guards.daily_budget_usd,
        },
        project_state: ProjectPromptState {
            id: project.id,
            name: project.name.clone(),
            is_git: project.is_git,
            discovery_enabled: project.discovery_enabled,
        },
        run_state,
    }
}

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

/// Selects typed prompt sections without deciding how a provider renders them.
/// Phase 1 still uses `render_legacy_system` to preserve the existing wire text.
pub fn build_bundle(
    project_instructions: &str,
    symbol_map: Option<&str>,
    context: &[ContextFile<'_>],
    runtime: RuntimeContract,
) -> PromptBundle {
    let mut sections = vec![PromptSection {
        kind: PromptSectionKind::Core,
        content: BASE_PROMPT.to_owned(),
        trusted: true,
        cache_stable: true,
        reason: "included on every request",
    }];

    if !project_instructions.trim().is_empty() {
        sections.push(PromptSection {
            kind: PromptSectionKind::ProjectGuidance,
            content: project_instructions.trim().to_owned(),
            trusted: true,
            cache_stable: false,
            reason: "the registered project has saved instructions",
        });
    }

    sections.push(PromptSection {
        kind: PromptSectionKind::ProposalContract,
        content: CHANGESET_GUIDANCE.trim_end().to_owned(),
        trusted: true,
        cache_stable: true,
        reason: "propose_changeset is available",
    });

    let mode_guidance = match runtime.mode {
        PromptMode::Interactive => None,
        PromptMode::Repair => Some(REPAIR_GUIDANCE),
        PromptMode::Reformat => Some(REFORMAT_GUIDANCE),
        PromptMode::LimitFinalization => None,
    };
    if let Some(guidance) = mode_guidance {
        sections.push(PromptSection {
            kind: PromptSectionKind::TaskContract,
            content: guidance.trim_end().to_owned(),
            trusted: true,
            cache_stable: true,
            reason: "selected by the typed prompt mode",
        });
    }

    sections.push(PromptSection {
        kind: PromptSectionKind::RuntimeContract,
        content: serde_json::to_string(&runtime).unwrap_or_default(),
        trusted: true,
        cache_stable: false,
        reason: "records current permissions, availability, limits, and state",
    });

    // Section 15 mode 1: the outline exists so the model can name the file
    // it wants, not so it can read the whole repository.
    if let Some(map) = symbol_map {
        sections.push(PromptSection {
            kind: PromptSectionKind::ProjectOutline,
            content: map.trim_end().to_owned(),
            trusted: false,
            cache_stable: false,
            reason: "context discovery supplied a project outline",
        });
    }

    for file in context {
        let block = serde_json::json!({
            "type": "project_context",
            "source": "resolved_context",
            "path": file.path,
            "content": file.content,
        });
        sections.push(PromptSection {
            kind: PromptSectionKind::ProjectEvidence,
            content: block.to_string(),
            trusted: false,
            cache_stable: false,
            reason: "context discovery selected a project block",
        });
    }

    let mut bundle = PromptBundle {
        sections,
        runtime,
        manifest: PromptManifest {
            version: PROMPT_VERSION,
            mode: PromptMode::Interactive,
            sections: Vec::new(),
            available_tools: Vec::new(),
            estimated_tokens: 0,
            evidence_blocks: 0,
        },
    };
    bundle.manifest = manifest(&bundle);
    bundle
}

/// Reproduces Phase 2's provider-visible system string. Runtime state is typed
/// and inspectable in Phase 1 but intentionally not rendered until the later
/// prompt-contract migration is approved.
pub fn render_legacy_system(bundle: &PromptBundle) -> String {
    let mut out = String::new();
    let mut evidence_header_written = false;
    for section in &bundle.sections {
        match section.kind {
            PromptSectionKind::Core => out.push_str(&section.content),
            PromptSectionKind::ProjectGuidance => {
                out.push_str("\n\n---\n\nProject-specific instructions:\n\n");
                out.push_str(&serde_json::to_string(section.content.trim()).unwrap_or_default());
            }
            PromptSectionKind::ProposalContract | PromptSectionKind::TaskContract => {
                out.push_str("\n\n---\n\n");
                out.push_str(section.content.trim_end());
            }
            PromptSectionKind::RuntimeContract => {}
            PromptSectionKind::ProjectOutline => {
                out.push_str(
                    "\n\n---\n\nProject outline (file: line: symbol). These files are NOT included \
                     below unless listed there; if you need one, say so rather than guessing its contents:\n\n",
                );
                out.push_str(
                    &serde_json::to_string(section.content.trim_end()).unwrap_or_default(),
                );
            }
            PromptSectionKind::ProjectEvidence => {
                if !evidence_header_written {
                    out.push_str(
                        "\n\n---\n\nThe following project files and code blocks are provided as context:\n",
                    );
                    evidence_header_written = true;
                }
                out.push('\n');
                out.push_str(&section.content);
            }
        }
    }
    out
}

fn manifest(bundle: &PromptBundle) -> PromptManifest {
    let rendered = render_legacy_system(bundle);
    PromptManifest {
        version: PROMPT_VERSION,
        mode: bundle.runtime.mode,
        sections: bundle
            .sections
            .iter()
            .map(|section| PromptSectionManifest {
                kind: section.kind,
                reason: section.reason,
                trusted: section.trusted,
                cache_stable: section.cache_stable,
                rendered: section.kind != PromptSectionKind::RuntimeContract,
                characters: section.content.chars().count(),
                estimated_tokens: (section.content.chars().count() as i64 / 4).max(1),
            })
            .collect(),
        available_tools: bundle.runtime.available_tools.clone(),
        estimated_tokens: (rendered.chars().count() as i64 / 4).max(1),
        evidence_blocks: bundle
            .sections
            .iter()
            .filter(|section| section.kind == PromptSectionKind::ProjectEvidence)
            .count(),
    }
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
