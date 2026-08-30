//! Assembling the real request, and judging what came back.
//!
//! The harness deliberately drives the same prompt assembly and the same
//! validator the app uses, so a scenario that passes here cannot pass for a
//! reason the app does not share. What it does not drive is the Tauri-coupled
//! round loop: the decisions that keep going wrong — which operation an edit
//! carries, whether a proposal is made at all — are visible in the terminal
//! call itself, and reproducing them needs the prompt and the tools, not the
//! event emitter.

use devloop_lib::agent::tools::{self, Availability, ToolRegistry};
use devloop_lib::agent::AgentConfig;
use devloop_lib::changeset::{schema, validate};
use devloop_lib::constants::{MAX_VERIFY_CALLS, VERIFY_TIMEOUT_SECONDS};
use devloop_lib::model::prompt::{self, PromptMode};
use devloop_lib::store::projects::Project;
use devloop_lib::store::settings::Settings;
use serde_json::Value;

/// Exactly what a request puts in front of the model.
pub struct Assembled {
    pub system: String,
    pub tools: Vec<Value>,
}

impl Assembled {
    pub fn tool_names(&self) -> Vec<String> {
        self.tools
            .iter()
            .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
            .collect()
    }
}

/// Builds the request the app would build for this project and mode.
pub fn assemble(project: &Project, mode: PromptMode) -> Assembled {
    let settings = Settings::default();
    let agent = AgentConfig {
        enabled: true,
        web_search_enabled: false,
        max_rounds: settings.guards.max_agent_rounds,
        max_local_tool_calls: settings.guards.max_local_tool_calls,
        max_web_search_calls: 0,
        max_tool_tokens: settings.guards.max_agent_tool_tokens,
        max_files_per_call: settings.guards.max_files_per_tool_call,
        max_search_results: settings.guards.max_search_results,
        timeout_seconds: settings.guards.discovery_timeout_seconds,
        max_excerpt_chars: settings.guards.max_excerpt_chars,
        max_verify_calls: MAX_VERIFY_CALLS,
        verify_timeout_seconds: VERIFY_TIMEOUT_SECONDS,
    };
    // Probe is off: the sidecar is not a fixture's business, and every scenario
    // must be answerable with the tools that are always present.
    let registry = ToolRegistry::from_parts(
        Availability {
            probe: false,
            git: true,
            diagnostics: false,
        },
        true,
        false,
        true,
        mode == PromptMode::Interactive,
    );
    let runtime = prompt::runtime_contract(project, &settings, &agent, &registry, mode, None);
    let bundle = prompt::build_bundle(&project.instructions, None, &[], runtime);

    let changeset = prompt::changeset_tool();
    let changeset_spec = serde_json::json!({
        "type": "function",
        "name": changeset.name,
        "description": changeset.description,
        "parameters": changeset.parameters,
        "strict": changeset.strict,
    });

    Assembled {
        system: prompt::render_system_instructions(&bundle),
        tools: registry.response_specs(changeset_spec),
    }
}

/// One turn's observable result, in the same terms the audit trail records.
#[derive(Debug, Default)]
pub struct Outcome {
    /// Local tools the model called before finishing, in order.
    pub tools_called: Vec<String>,
    /// `None` when the turn produced no proposal at all.
    pub proposal: Option<Proposal>,
}

#[derive(Debug)]
pub struct Proposal {
    pub summary: String,
    pub operations: Vec<String>,
    pub paths: Vec<String>,
    pub valid: bool,
    pub reasons: Vec<String>,
    /// Present when the arguments did not parse as a changeset at all.
    pub parse_error: Option<String>,
}

impl Outcome {
    /// `[(op, path), …]` for the proposal, or an empty slice when there was none.
    pub fn edits(&self) -> Vec<(String, String)> {
        self.proposal
            .as_ref()
            .map(|proposal| {
                proposal
                    .operations
                    .iter()
                    .cloned()
                    .zip(proposal.paths.iter().cloned())
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// Judges a terminal `propose_changeset` payload against the fixture on disk,
/// through the app's own parser and validator.
pub fn evaluate_proposal(root: &std::path::Path, arguments: &str) -> Proposal {
    let parsed = match schema::parse(arguments) {
        Ok(parsed) => parsed,
        Err(error) => {
            return Proposal {
                summary: String::new(),
                operations: Vec::new(),
                paths: Vec::new(),
                valid: false,
                reasons: vec![error.to_string()],
                parse_error: Some(error.to_string()),
            }
        }
    };
    let validation = validate::validate(root, &parsed);
    Proposal {
        summary: parsed.summary.clone(),
        operations: parsed
            .edits
            .iter()
            .map(|edit| edit.op().as_str().to_owned())
            .collect(),
        paths: parsed
            .edits
            .iter()
            .map(|edit| edit.path().to_owned())
            .collect(),
        valid: validation.all_valid,
        reasons: validation.reasons.clone(),
        parse_error: None,
    }
}

/// Whether the tool is one the model may call for retrieval, as the
/// orchestrator decides it.
pub fn is_retrieval_tool(name: &str) -> bool {
    tools::is_local(name) && name != schema::TOOL_NAME
}
