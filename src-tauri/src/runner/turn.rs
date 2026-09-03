//! One model turn, shared by the chat command and the repair loop
//! (Phase 5 W5). Streams a reply into an assistant row, parses a completed
//! `propose_changeset` call, validates it against disk, and — if invalid —
//! runs section 9's one reformat attempt.
//!
//! This lives under `runner/`, not `model/`, because it persists rows and
//! validates against disk: section 4 says the Model layer never writes to
//! disk and only returns a proposal. Recorded as a Phase 5 deviation.

use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

use tauri::{AppHandle, Emitter, Manager};
use tokio_util::sync::CancellationToken;

use crate::changeset::schema::TOOL_NAME;
use crate::changeset::{self, validate};
use crate::ipc::inflight::InflightMessages;
use crate::logging;
use crate::model::anthropic::AnthropicProvider;
use crate::model::history::{self, HistoryPolicy};
use crate::model::openai::OpenAiProvider;
use crate::model::prompt::{self, ChangesetSummary, ContextFile, PromptMode};
use crate::model::{
    ChatRequest, Completion, HistoryMessage, ImageAttachment, ModelError, Provider, Sink, ToolCall,
    ToolChoice,
};
use crate::store::changesets::{self as cs_store, ChangesetStatus, NewChangeset, Origin};
use crate::store::logs::Level;
use crate::store::messages::{self, DeliveryStatus, Message, Role};
use crate::store::projects::Project;
use crate::store::settings::Settings;
use crate::store::usage::{self, Usage as StoreUsage};
use crate::store::Db;

/// Where a turn belongs and what any proposal it yields is recorded as.
#[derive(Clone)]
pub struct TurnSpec {
    pub conversation_id: i64,
    pub project_id: i64,
    pub root: String,
    pub model_name: String,
    pub origin: Origin,
    pub repair_attempt: i64,
    pub run_id: Option<i64>,
}

/// What the whole turn came to.
#[derive(Debug, Clone)]
pub enum TurnResult {
    /// A valid changeset was recorded as `proposed`.
    Proposed {
        changeset_id: i64,
    },
    /// Both attempts failed validation (or parsing); rows are `invalid`.
    Invalid,
    /// The model answered in prose only.
    NoChangeset,
    Cancelled,
    /// The provider call failed; `message:error` was emitted.
    Failed(TurnFailure),
}

#[derive(Debug, Clone)]
pub struct TurnFailure {
    pub code: String,
    pub message: String,
    pub budget: bool,
}

/// Why assembling a request failed (V3 Phase 5). A store error, or the
/// mandatory current material alone exceeding the request budget — in which
/// case the bounding category is disclosed, never its content, and no provider
/// call is made.
#[derive(Debug)]
pub enum BuildRequestError {
    Store(crate::store::StoreError),
    ContextBudgetExceeded { category: String },
}

impl std::fmt::Display for BuildRequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BuildRequestError::Store(error) => write!(f, "{error}"),
            BuildRequestError::ContextBudgetExceeded { category } => write!(
                f,
                "context_budget_exceeded: the mandatory current {category} alone exceeds the request context budget. \
                 Reduce it or raise the context token guard in Settings."
            ),
        }
    }
}

impl From<crate::store::StoreError> for BuildRequestError {
    fn from(error: crate::store::StoreError) -> Self {
        BuildRequestError::Store(error)
    }
}

/// Section 16's request, assembled from store rows: base + instructions +
/// changeset and typed mode guidance + pinned context, the flattened history
/// (decision C5) minus `exclude_message_id`, and the current user message.
#[allow(clippy::too_many_arguments)]
pub fn build_request(
    db: &Db,
    project: &Project,
    settings: &Settings,
    conversation_id: i64,
    exclude_message_id: Option<i64>,
    user_message: &str,
    user_images: Vec<ImageAttachment>,
    symbol_map: Option<&str>,
    context: &[ContextFile<'_>],
    prompt_mode: PromptMode,
    run_state: Option<prompt::RunPromptState>,
    tool_choice: ToolChoice,
) -> Result<ChatRequest, BuildRequestError> {
    let history = db.with(|conn| messages::list(conn, conversation_id))?;
    let history: Vec<Message> = history
        .into_iter()
        .filter(|m| Some(m.id) != exclude_message_id)
        .collect();
    let summaries = changeset_summaries(db, conversation_id)?;
    let agent = crate::agent::AgentConfig {
        enabled: settings.agent_enabled(),
        web_search_enabled: settings.web_search_enabled
            && (settings.provider == "anthropic" || settings.responses_enabled()),
        max_rounds: settings.guards.max_agent_rounds,
        max_local_tool_calls: settings.guards.max_local_tool_calls,
        max_web_search_calls: settings.guards.max_web_search_calls,
        max_tool_tokens: settings.guards.max_agent_tool_tokens,
        max_files_per_call: settings.guards.max_files_per_tool_call,
        max_search_results: settings.guards.max_search_results,
        timeout_seconds: settings.guards.discovery_timeout_seconds,
        max_excerpt_chars: settings.guards.max_excerpt_chars,
        max_verify_calls: settings.guards.max_verify_calls,
        verify_timeout_seconds: settings.guards.verify_timeout_seconds,
    };
    let agent_tools = crate::agent::tools::ToolRegistry::for_request(
        db,
        Path::new(&project.root_path),
        project.id,
        agent.enabled,
        agent.web_search_enabled && agent.max_web_search_calls > 0,
        true,
        prompt_mode == PromptMode::Interactive,
    );
    let runtime = prompt::runtime_contract(
        project,
        settings,
        &agent,
        &agent_tools,
        prompt_mode,
        run_state.clone(),
    );
    let mut reformat_agent = agent.clone();
    reformat_agent.enabled = false;
    reformat_agent.web_search_enabled = false;
    let reformat_tools = crate::agent::tools::ToolRegistry::proposal_only();
    let reformat_runtime = prompt::runtime_contract(
        project,
        settings,
        &reformat_agent,
        &reformat_tools,
        PromptMode::Reformat,
        run_state,
    );
    // V3 Phase 5: bound conversation history deterministically before
    // rendering. Older state becomes a compact ledger from Store facts; the
    // newest complete messages are kept verbatim within the derived budget.
    let policy = HistoryPolicy::from_context_ceiling(settings.guards.max_context_tokens);
    let ledger_facts = build_ledger_facts(db, project, conversation_id, &summaries)?;
    let compacted = history::compact(&history, &summaries, &ledger_facts, &policy);

    let mut prompt_bundle =
        prompt::build_bundle(&project.instructions, symbol_map, context, runtime);
    let history_manifest = prompt::HistoryManifest {
        total_messages: compacted.stats.total_messages,
        recent_included: compacted.stats.recent_included,
        ledger_represented: compacted.stats.ledger_represented,
        omitted: compacted.stats.omitted,
        ledger_tokens: compacted.stats.ledger_tokens,
        history_tokens: compacted.stats.history_tokens,
        cutoff_message_id: compacted.stats.cutoff_message_id,
    };
    prompt::set_history_manifest(&mut prompt_bundle, history_manifest);

    // Mandatory current material must fit on its own; if it does not, fail
    // before dispatch and disclose which category bound the request, not its
    // content (V3 Phase 5). History is compactable and therefore excluded here.
    if let Some(category) = over_mandatory_budget(
        &prompt_bundle,
        user_message,
        &user_images,
        settings.guards.max_context_tokens,
    ) {
        return Err(BuildRequestError::ContextBudgetExceeded { category });
    }

    Ok(ChatRequest {
        provider: settings.provider.clone(),
        provider_transport: settings.provider_transport.clone(),
        web_search_requested: settings.web_search_enabled,
        base_url: settings.provider_base_url.clone(),
        model: settings.model.clone(),
        utility_model: settings.utility_model().to_owned(),
        prompt_bundle,
        reformat_prompt_bundle: prompt::build_bundle(
            &project.instructions,
            symbol_map,
            context,
            reformat_runtime,
        ),
        history: compacted.messages,
        user_message: user_message.to_owned(),
        user_images,
        tools: vec![prompt::changeset_tool()],
        tool_choice,
        agent,
        agent_tools,
    })
}

/// Estimates whether the mandatory current material — system instructions,
/// current structured evidence, tool schemas, and the current user message
/// plus any images — exceeds the request context budget on its own. Returns
/// the bounding category name when it does. History is compactable and is not
/// counted here.
fn over_mandatory_budget(
    bundle: &prompt::PromptBundle,
    user_message: &str,
    user_images: &[ImageAttachment],
    max_context_tokens: i64,
) -> Option<String> {
    // A conservative ceiling for mandatory material: the retrieved-context
    // guard plus a fixed reserve for stable instructions and tool schemas.
    const INSTRUCTION_TOOL_RESERVE: i64 = 4_000;
    let ceiling = max_context_tokens + INSTRUCTION_TOOL_RESERVE;

    let system = prompt::render_system_instructions(bundle);
    let evidence_chars: usize = bundle
        .messages
        .iter()
        .map(|m| m.content.to_string().chars().count())
        .sum();
    let system_tokens = (system.chars().count() as i64 / 4).max(0);
    let evidence_tokens = (evidence_chars as i64 / 4).max(0);
    let user_tokens = (user_message.chars().count() as i64 / 4).max(0)
        + user_images.len() as i64 * crate::cost::ESTIMATED_TOKENS_PER_IMAGE;

    if system_tokens + evidence_tokens + user_tokens <= ceiling {
        return None;
    }
    // Disclose the single largest bounding category, not its content.
    let category = if evidence_tokens >= user_tokens && evidence_tokens >= system_tokens {
        "project evidence"
    } else if user_tokens >= system_tokens {
        "user request"
    } else {
        "system instructions"
    };
    Some(category.to_owned())
}

/// Assembles the ledger's authoritative Store facts for a conversation (V3
/// Phase 5): each changeset's id, summary, status, origin, attempt, and paths,
/// plus its run's terminal facts where one exists. Reuses the changeset paths
/// already gathered for `summaries`; adds only the changeset row metadata and
/// run lookup. No new table is introduced.
fn build_ledger_facts(
    db: &Db,
    project: &Project,
    conversation_id: i64,
    summaries: &HashMap<i64, ChangesetSummary>,
) -> Result<history::LedgerFacts, crate::store::StoreError> {
    let ids = db.with(|conn| messages::changeset_ids(conn, conversation_id))?;
    let mut changesets = Vec::new();
    for id in ids {
        let Some(changeset) = db.with(|conn| cs_store::get(conn, id))? else {
            continue;
        };
        let paths = summaries
            .get(&id)
            .map(|s| s.paths.clone())
            .unwrap_or_default();
        let run = match changeset.run_id {
            Some(run_id) => match db.with(|conn| crate::store::runs::get(conn, run_id))? {
                Some(run) => {
                    let failed_stage = db
                        .with(|conn| crate::store::runs::last_failed_stage(conn, run_id))?
                        .map(|stage| stage.as_str().to_owned());
                    Some(history::LedgerRun {
                        id: run.id,
                        status: run.status.as_str().to_owned(),
                        failed_stage,
                        attempts_used: run.attempts_used,
                        attempts_limit: run.attempts_limit,
                        cost_usd: run.cost_usd_total,
                    })
                }
                None => None,
            },
            None => None,
        };
        changesets.push(history::LedgerChangeset {
            id,
            summary: changeset.summary,
            status: changeset.status.as_str().to_owned(),
            origin: changeset.origin.as_str().to_owned(),
            attempt: changeset.repair_attempt,
            paths,
            run,
        });
    }
    Ok(history::LedgerFacts {
        project_name: project.name.clone(),
        conversation_id,
        changesets,
    })
}

struct EventSink {
    app: AppHandle,
    message_id: i64,
    buffer: String,
}

impl Sink for EventSink {
    fn on_delta(&mut self, text: &str) {
        self.buffer.push_str(text);
        self.app
            .emit(
                "message:delta",
                &serde_json::json!({ "messageId": self.message_id, "text": text }),
            )
            .ok();
    }
}

enum CallOutcome {
    /// Stopped or failed turns carry `salvaged`: the draft the agent had
    /// already staged, if any. It is still the user's work — they paid for it
    /// and they are the ones who decide whether to apply it — so it is
    /// recorded as a changeset even though the turn did not finish.
    Cancelled {
        salvaged: Option<ToolCall>,
    },
    Failed {
        failure: TurnFailure,
        salvaged: Option<ToolCall>,
    },
    Completed(Completion),
}

/// How an assistant row is announced as finished.
///
/// AGENTS.md section 4: exactly one terminal event per assistant row. That was
/// a rule written in prose and enforced by remembering it, and the moment an
/// outcome moved from the error channel to the outcome channel the emit was
/// left behind — the row stopped streaming in the database and kept streaming
/// on screen. Routing every ending through one function makes the rule
/// something the compiler helps with: a new outcome has to say how it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Terminal {
    /// `message:complete`, `stopped: false`.
    Completed,
    /// `message:complete`, `stopped: true`.
    Stopped,
    /// `message:error`.
    Failed,
}

/// The ending each agent outcome has.
fn terminal_for(outcome: &crate::agent::AgentTurnOutcome) -> Terminal {
    use crate::agent::AgentTurnOutcome as Outcome;
    match outcome {
        // A turn that answered or proposed is completed later, by the
        // changeset path, which owns the row until it knows what it holds.
        Outcome::Responded | Outcome::Proposed { .. } | Outcome::LimitReached { .. } => {
            Terminal::Completed
        }
        Outcome::Cancelled { .. } => Terminal::Stopped,
        Outcome::ProviderFailed { .. } => Terminal::Failed,
    }
}

/// Announce the end of an assistant row. The only emitter of either event on
/// the agent path.
fn announce<R: tauri::Runtime>(
    app: &AppHandle<R>,
    message_id: i64,
    terminal: Terminal,
    failure: Option<&TurnFailure>,
) {
    match terminal {
        Terminal::Completed | Terminal::Stopped => {
            app.emit(
                "message:complete",
                &serde_json::json!({
                    "messageId": message_id,
                    "usage": null,
                    "stopped": terminal == Terminal::Stopped,
                }),
            )
            .ok();
        }
        Terminal::Failed => {
            let (code, message) = failure
                .map(|failure| (failure.code.as_str(), failure.message.as_str()))
                .unwrap_or(("provider_error", "the turn failed"));
            app.emit(
                "message:error",
                &serde_json::json!({
                    "messageId": message_id,
                    "code": code,
                    "message": message,
                }),
            )
            .ok();
        }
    }
}

async fn stream_agent(
    app: &AppHandle,
    spec: &TurnSpec,
    message_id: i64,
    req: &ChatRequest,
    token: &CancellationToken,
) -> (CallOutcome, String) {
    let db = app.state::<Db>();
    let mut sink = EventSink {
        app: app.clone(),
        message_id,
        buffer: String::new(),
    };
    let result = crate::agent::orchestrator::run(
        app,
        crate::agent::orchestrator::AgentRunContext {
            provider: &req.provider,
            conversation_id: spec.conversation_id,
            project_id: spec.project_id,
            message_id,
            run_id: spec.run_id,
            attempt: spec.repair_attempt,
            root: Path::new(&spec.root),
            model: &spec.model_name,
        },
        req,
        &mut sink,
        token,
    )
    .await;
    let final_text = sink.buffer;
    if let Err(error) = db.with(|conn| messages::set_content(conn, message_id, &final_text)) {
        let failure = persistence_failure(app, message_id, &error.to_string());
        return (
            CallOutcome::Failed {
                failure,
                salvaged: None,
            },
            final_text,
        );
    }
    match result {
        Ok(done) => {
            if let Ok(json) = serde_json::to_string(&done.citations) {
                if let Err(error) =
                    db.with(|conn| messages::set_annotations(conn, message_id, &json))
                {
                    let failure = persistence_failure(app, message_id, &error.to_string());
                    return (
                        CallOutcome::Failed {
                            failure,
                            salvaged: None,
                        },
                        final_text,
                    );
                }
            }
            // V3 Phase 4: the factual runtime outcome drives persistence. The
            // durable text was already committed to the buffer by the
            // round-scoped sink; only a proposal carries a terminal tool call.
            // Asked of the real outcome, before it is taken apart.
            let terminal = terminal_for(&done.outcome);
            let completion = match done.outcome {
                crate::agent::AgentTurnOutcome::Responded => Completion::default(),
                // A ceiling stops the turn; it does not void the work. When the
                // turn had a draft open, it is sealed into the same changeset a
                // `propose_changeset` call would have produced, so the user
                // reviews the files instead of losing them to a retry.
                crate::agent::AgentTurnOutcome::LimitReached { changeset_call, .. } => Completion {
                    usage: Default::default(),
                    tool_calls: changeset_call.into_iter().collect(),
                },
                crate::agent::AgentTurnOutcome::Proposed { changeset_call } => Completion {
                    usage: Default::default(),
                    tool_calls: vec![changeset_call],
                },
                // A turn that failed or was stopped after staging files still
                // hands those files back; only the prose is missing.
                crate::agent::AgentTurnOutcome::ProviderFailed {
                    error,
                    changeset_call,
                } => {
                    let (code, message) = model_error_parts(&error);
                    let failure = TurnFailure {
                        budget: matches!(error, ModelError::Budget { .. }),
                        code,
                        message: message.clone(),
                    };
                    let _ = db.with(|conn| {
                        messages::set_delivery_status(conn, message_id, DeliveryStatus::Failed)
                    });
                    announce(app, message_id, terminal, Some(&failure));
                    return (
                        CallOutcome::Failed {
                            failure,
                            salvaged: changeset_call,
                        },
                        final_text,
                    );
                }
                crate::agent::AgentTurnOutcome::Cancelled { changeset_call } => {
                    let _ = db.with(|conn| {
                        messages::set_delivery_status(conn, message_id, DeliveryStatus::Cancelled)
                    });
                    announce(app, message_id, terminal, None);
                    return (
                        CallOutcome::Cancelled {
                            salvaged: changeset_call,
                        },
                        final_text,
                    );
                }
            };
            (CallOutcome::Completed(completion), final_text)
        }
        Err(ModelError::Cancelled) => {
            let _ = db.with(|conn| {
                messages::set_delivery_status(conn, message_id, DeliveryStatus::Cancelled)
            });
            app.emit(
                "message:complete",
                &serde_json::json!({"messageId":message_id,"usage":null,"stopped":true}),
            )
            .ok();
            (CallOutcome::Cancelled { salvaged: None }, final_text)
        }
        Err(err) => {
            let (code, message) = model_error_parts(&err);
            let failure = TurnFailure {
                budget: matches!(err, ModelError::Budget { .. }),
                code: code.to_owned(),
                message: message.clone(),
            };
            let _ = db.with(|conn| {
                messages::set_delivery_status(conn, message_id, DeliveryStatus::Failed)
            });
            app.emit(
                "message:error",
                &serde_json::json!({"messageId":message_id,"code":code,"message":message}),
            )
            .ok();
            (
                CallOutcome::Failed {
                    failure,
                    salvaged: None,
                },
                final_text,
            )
        }
    }
}

/// The full turn: first call, then — if the changeset failed validation —
/// the one reformat call of section 9. Every exit writes the accumulated
/// text to its `messages` row and emits exactly one terminal event per
/// assistant row, so the transcript and the database never disagree.
pub async fn run_turn(
    app: AppHandle,
    spec: TurnSpec,
    message_id: i64,
    req: ChatRequest,
    token: CancellationToken,
) -> TurnResult {
    let inflight = app.state::<InflightMessages>();
    inflight.register_alias(message_id, &token);
    audit_prompt_manifest(&app, &spec, message_id, &req);

    let (outcome, prose) = if req.agent.enabled {
        stream_agent(&app, &spec, message_id, &req, &token).await
    } else {
        stream_one(&app, &spec, message_id, &req, &token).await
    };
    let completion = match outcome {
        CallOutcome::Completed(c) => c,
        CallOutcome::Cancelled { salvaged } => {
            salvage(&app, &spec, message_id, salvaged);
            inflight.finish(message_id);
            return TurnResult::Cancelled;
        }
        CallOutcome::Failed { failure, salvaged } => {
            salvage(&app, &spec, message_id, salvaged);
            inflight.finish(message_id);
            return TurnResult::Failed(failure);
        }
    };

    let Some(call) = completion.tool_calls.iter().find(|c| c.name == TOOL_NAME) else {
        if let Err(failure) = finish_completed(&app, message_id) {
            inflight.finish(message_id);
            return TurnResult::Failed(failure);
        }
        inflight.finish(message_id);
        return TurnResult::NoChangeset;
    };

    // First attempt: parse and validate.
    let (reasons, first_id, outcomes) = match evaluate(&app, &spec, message_id, &call.arguments) {
        Evaluated::Proposed { changeset_id } => {
            if let Err(failure) = finish_completed(&app, message_id) {
                inflight.finish(message_id);
                return TurnResult::Failed(failure);
            }
            inflight.finish(message_id);
            return TurnResult::Proposed { changeset_id };
        }
        Evaluated::Invalid {
            changeset_id,
            reasons,
            outcomes,
        } => (reasons, changeset_id, outcomes),
        Evaluated::Persistence(message) => {
            let failure = persistence_failure(&app, message_id, &message);
            inflight.finish(message_id);
            return TurnResult::Failed(failure);
        }
    };
    emit_invalid(&app, first_id, message_id, &reasons, true);

    // Section 9: one reformat attempt. The failures go back as a
    // `tool_result` row so the transcript shows exactly what was sent.
    let db = app.state::<Db>();
    let feedback = reformat_feedback(&reasons, &outcomes);
    let feedback_row = match db
        .with(|conn| messages::create(conn, spec.conversation_id, Role::ToolResult, &feedback))
    {
        Ok(row) => row,
        Err(error) => {
            let failure = persistence_failure(&app, message_id, &error.to_string());
            inflight.finish(message_id);
            return TurnResult::Failed(failure);
        }
    };
    app.emit(
        "message:created",
        &serde_json::json!({ "message": feedback_row }),
    )
    .ok();

    let second_row =
        match db.with(|conn| messages::create(conn, spec.conversation_id, Role::Assistant, "")) {
            Ok(row) => row,
            Err(error) => {
                let failure = persistence_failure(&app, message_id, &error.to_string());
                inflight.finish(message_id);
                return TurnResult::Failed(failure);
            }
        };
    app.emit(
        "message:created",
        &serde_json::json!({ "message": second_row }),
    )
    .ok();
    if let Err(failure) = finish_completed(&app, message_id) {
        persistence_failure(&app, second_row.id, &failure.message);
        inflight.finish(message_id);
        return TurnResult::Failed(failure);
    }
    inflight.register_alias(second_row.id, &token);

    let mut retry = req.clone();
    retry.history.push(HistoryMessage {
        role: Role::User,
        content: req.user_message.clone(),
    });
    let mut first_turn_text = prose;
    if !first_turn_text.is_empty() {
        first_turn_text.push_str("\n\n");
    }
    first_turn_text.push_str(&format!(
        "[Proposed changeset #{first_id} (invalid): rejected by validation]"
    ));
    retry.history.push(HistoryMessage {
        role: Role::Assistant,
        content: first_turn_text,
    });
    retry.user_message = feedback;
    retry.prompt_bundle = req.reformat_prompt_bundle.clone();
    retry.tool_choice = ToolChoice::Required(TOOL_NAME.to_owned());
    retry.agent.enabled = false;
    retry.agent.web_search_enabled = false;
    retry.agent_tools = crate::agent::tools::ToolRegistry::proposal_only();
    // The reformat returns every valid edit unchanged and drops the
    // inapplicable ones; there is no judgement in it, so it runs on the
    // utility model when one is configured. `spec` carries the name used for
    // pricing and the usage row, so both move together or the accounting
    // would name a model that was never called.
    retry.model = req.utility_model.clone();
    let mut retry_spec = spec.clone();
    retry_spec.model_name = req.utility_model.clone();

    audit_prompt_manifest(&app, &retry_spec, second_row.id, &retry);
    let (outcome, _) = stream_one(&app, &retry_spec, second_row.id, &retry, &token).await;
    let result = match outcome {
        CallOutcome::Cancelled { .. } => TurnResult::Cancelled,
        CallOutcome::Failed { failure, .. } => TurnResult::Failed(failure),
        CallOutcome::Completed(completion) => {
            match completion.tool_calls.iter().find(|c| c.name == TOOL_NAME) {
                Some(call) => match evaluate(&app, &spec, second_row.id, &call.arguments) {
                    Evaluated::Proposed { changeset_id } => TurnResult::Proposed { changeset_id },
                    Evaluated::Invalid {
                        changeset_id,
                        reasons,
                        ..
                    } => {
                        emit_invalid(&app, changeset_id, second_row.id, &reasons, false);
                        TurnResult::Invalid
                    }
                    Evaluated::Persistence(message) => {
                        persistence_failure(&app, second_row.id, &message);
                        TurnResult::Failed(TurnFailure {
                            code: "persistence_error".to_owned(),
                            message,
                            budget: false,
                        })
                    }
                },
                None => {
                    // Forced tool choice, yet no call came back. Surface it on
                    // the first changeset rather than inventing a second row.
                    emit_invalid(
                        &app,
                        first_id,
                        message_id,
                        &["the model did not return a corrected changeset".to_owned()],
                        false,
                    );
                    TurnResult::Invalid
                }
            }
        }
    };
    let result = if matches!(&result, TurnResult::Failed(_) | TurnResult::Cancelled) {
        result
    } else if let Err(failure) = finish_completed(&app, second_row.id) {
        TurnResult::Failed(failure)
    } else {
        result
    };

    inflight.finish(second_row.id);
    inflight.finish(message_id);
    result
}

fn audit_prompt_manifest(app: &AppHandle, spec: &TurnSpec, message_id: i64, req: &ChatRequest) {
    let db = app.state::<Db>();
    let manifest = &req.prompt_bundle.manifest;
    logging::audit(
        &db,
        Level::Debug,
        "prompt",
        "prompt bundle prepared",
        Some(
            &serde_json::json!({
                "conversationId": spec.conversation_id,
                "messageId": message_id,
                "runId": spec.run_id,
                "provider": req.provider,
                "model": req.model,
                "version": manifest.version,
                "rendererVersion": manifest.renderer_version,
                "mode": manifest.mode,
                "sections": manifest.sections,
                "messages": manifest.messages,
                "messageCounts": manifest.message_counts,
                "availableTools": manifest.available_tools,
                "agentEnabled": manifest.agent_enabled,
                "webSearchAvailable": manifest.web_search_available,
                "reducedCapabilities": manifest.reduced_capabilities,
                "estimatedTokens": manifest.estimated_tokens,
                "evidenceBlocks": manifest.evidence_blocks,
                "history": manifest.history,
                "historyMessages": req.history.len(),
            })
            .to_string(),
        ),
    );
}

/// One provider call for one assistant row. Persists the text, records
/// usage (with the run id when there is one — section 17), emits the
/// terminal event, and returns the completion plus the prose that streamed.
async fn stream_one(
    app: &AppHandle,
    spec: &TurnSpec,
    message_id: i64,
    req: &ChatRequest,
    token: &CancellationToken,
) -> (CallOutcome, String) {
    let db = app.state::<Db>();
    let started = Instant::now();
    logging::audit(
        &db,
        Level::Info,
        "chat",
        "model call started",
        Some(
            &serde_json::json!({
                "conversationId": spec.conversation_id,
                "runId": spec.run_id,
                "provider": req.provider,
                "model": spec.model_name,
                "historyMessages": req.history.len(),
            })
            .to_string(),
        ),
    );

    let mut sink = EventSink {
        app: app.clone(),
        message_id,
        buffer: String::new(),
    };

    let result = if req.provider == "anthropic" {
        let provider = AnthropicProvider::new(&req.provider);
        tokio::select! {
            biased;
            _ = token.cancelled() => None,
            result = provider.stream_chat(req, &mut sink) => Some(result),
        }
    } else {
        let provider = OpenAiProvider::new(&req.provider);
        tokio::select! {
            biased;
            _ = token.cancelled() => None,
            result = provider.stream_chat(req, &mut sink) => Some(result),
        }
    };

    let final_text = sink.buffer;
    if let Err(error) = db.with(|conn| messages::set_content(conn, message_id, &final_text)) {
        let failure = persistence_failure(app, message_id, &error.to_string());
        return (
            CallOutcome::Failed {
                failure,
                salvaged: None,
            },
            final_text,
        );
    }

    match result {
        None => {
            let _ = db.with(|conn| {
                messages::set_delivery_status(conn, message_id, DeliveryStatus::Cancelled)
            });
            app.emit(
                "message:complete",
                &serde_json::json!({ "messageId": message_id, "usage": null, "stopped": true }),
            )
            .ok();
            logging::audit(
                &db,
                Level::Info,
                "chat",
                "model call cancelled",
                Some(
                    &serde_json::json!({
                        "conversationId": spec.conversation_id,
                        "runId": spec.run_id,
                        "provider": req.provider,
                        "model": spec.model_name,
                        "durationMs": started.elapsed().as_millis(),
                        "usageAvailable": false,
                    })
                    .to_string(),
                ),
            );
            (CallOutcome::Cancelled { salvaged: None }, final_text)
        }
        Some(Ok(completion)) => {
            let usage = completion.usage;
            let store_usage = StoreUsage {
                prompt_tokens: usage.prompt_tokens,
                completion_tokens: usage.completion_tokens,
                cached_tokens: usage.cached_tokens,
                cache_write_tokens: usage.cache_write_tokens,
                reasoning_tokens: usage.reasoning_tokens,
            };
            // Section 17 / Phase 7 G3: priced at write time from the table;
            // unpriced stays NULL. A run's total is reconciled here too.
            let prices = app.state::<crate::cost::PriceTable>();
            let cost_usd = prices
                .price_for(&spec.model_name)
                .map(|price| crate::cost::cost_usd(&store_usage, &price));
            let persisted = db.with_mut(|conn| {
                let transaction = conn.transaction()?;
                usage::record(
                    &transaction,
                    spec.conversation_id,
                    spec.run_id,
                    &req.provider,
                    &spec.model_name,
                    &store_usage,
                    cost_usd,
                )?;
                if let (Some(run_id), Some(cost)) = (spec.run_id, cost_usd) {
                    crate::store::runs::add_cost(&transaction, run_id, cost)?;
                }
                transaction.commit()?;
                Ok(())
            });
            if let Err(error) = persisted {
                let failure = persistence_failure(app, message_id, &error.to_string());
                return (
                    CallOutcome::Failed {
                        failure,
                        salvaged: None,
                    },
                    final_text,
                );
            }
            // G4: the 80 % daily warning, once per local day.
            if let Ok(settings) = db.with(crate::store::settings::get) {
                if let Ok(Some((spent, limit))) =
                    db.with(|conn| crate::cost::budget::daily_warning_due(conn, &settings.guards))
                {
                    logging::audit(
                        &db,
                        Level::Warn,
                        "cost",
                        "budget warning: 80% of the daily budget spent",
                        Some(
                            &serde_json::json!({ "spentUsd": spent, "limitUsd": limit })
                                .to_string(),
                        ),
                    );
                    app.emit(
                        "budget:warning",
                        &serde_json::json!({ "spentUsd": spent, "limitUsd": limit }),
                    )
                    .ok();
                }
            }
            logging::audit(
                &db,
                Level::Info,
                "chat",
                "model call completed",
                Some(
                    &serde_json::json!({
                        "conversationId": spec.conversation_id,
                        "runId": spec.run_id,
                        "provider": req.provider,
                        "model": spec.model_name,
                        "promptTokens": usage.prompt_tokens,
                        "completionTokens": usage.completion_tokens,
                        "toolCalls": completion.tool_calls.len(),
                        "durationMs": started.elapsed().as_millis(),
                        "costUsd": cost_usd,
                    })
                    .to_string(),
                ),
            );
            app.emit("usage:updated", &spec.conversation_id).ok();
            (CallOutcome::Completed(completion), final_text)
        }
        Some(Err(err)) => {
            let (code, message) = model_error_parts(&err);
            let failure = TurnFailure {
                budget: matches!(err, ModelError::Budget { .. }),
                code: code.to_owned(),
                message: message.clone(),
            };
            let _ = db.with(|conn| {
                messages::set_delivery_status(conn, message_id, DeliveryStatus::Failed)
            });
            logging::audit(
                &db,
                Level::Error,
                "chat",
                "model call failed",
                Some(
                    &serde_json::json!({
                        "conversationId": spec.conversation_id,
                        "runId": spec.run_id,
                        "code": code,
                        "durationMs": started.elapsed().as_millis(),
                        "usageAvailable": false,
                    })
                    .to_string(),
                ),
            );
            app.emit(
                "message:error",
                &serde_json::json!({ "messageId": message_id, "code": code, "message": message }),
            )
            .ok();
            (
                CallOutcome::Failed {
                    failure,
                    salvaged: None,
                },
                final_text,
            )
        }
    }
}

enum Evaluated {
    Proposed {
        changeset_id: i64,
    },
    Invalid {
        changeset_id: i64,
        reasons: Vec<String>,
        /// One entry per submitted edit, in order, so the reformat round can
        /// tell which edits were already valid. Without it the model sees only
        /// a list of complaints and reshapes the whole proposal around them —
        /// including dropping the edits that were correct.
        outcomes: Vec<EditVerdict>,
    },
    Persistence(String),
}

/// Parses the tool arguments, validates against disk, and records the
/// result: a `proposed` row (superseding any earlier proposal — section 10)
/// or an `invalid` one. Emits `changeset:proposed` on success.
/// Record the draft a stopped or failed turn had already staged.
///
/// The turn does not become a success — the error or the cancellation still
/// stands — but the files it wrote are recorded as a changeset the user can
/// review, apply, or discard. Losing them was never part of reporting the
/// failure: they cost real tokens and real minutes, and a retry pays for both
/// again.
fn salvage(app: &AppHandle, spec: &TurnSpec, message_id: i64, call: Option<ToolCall>) {
    let Some(call) = call else {
        return;
    };
    match evaluate(app, spec, message_id, &call.arguments) {
        Evaluated::Proposed { changeset_id } => {
            let db = app.state::<Db>();
            logging::audit(
                &db,
                Level::Warn,
                "changeset",
                "kept the draft an unfinished turn had staged",
                Some(
                    &serde_json::json!({
                        "changesetId": changeset_id,
                        "conversationId": spec.conversation_id,
                        "messageId": message_id,
                    })
                    .to_string(),
                ),
            );
        }
        Evaluated::Invalid {
            changeset_id,
            reasons,
            ..
        } => emit_invalid(app, changeset_id, message_id, &reasons, false),
        Evaluated::Persistence(message) => {
            persistence_failure(app, message_id, &message);
        }
    }
}

fn evaluate(app: &AppHandle, spec: &TurnSpec, message_id: i64, arguments: &str) -> Evaluated {
    let db = app.state::<Db>();
    let db: &Db = &db;
    let root = Path::new(&spec.root);

    let (summary, validation, parse_error) = match changeset::schema::parse(arguments) {
        Ok(parsed) => {
            let validation = validate::validate(root, &parsed);
            (parsed.summary, Some(validation), None)
        }
        Err(err) => (String::new(), None, Some(err.to_string())),
    };

    let all_valid = validation.as_ref().is_some_and(|v| v.all_valid);
    let status = if all_valid {
        ChangesetStatus::Proposed
    } else {
        ChangesetStatus::Invalid
    };
    let edits = validation
        .as_ref()
        .map(changeset::to_new_edits)
        .unwrap_or_default();

    if all_valid {
        if let Err(error) = db.with(|conn| cs_store::supersede_proposed(conn, spec.conversation_id))
        {
            return Evaluated::Persistence(error.to_string());
        }
    }

    let created = db.with_mut(|conn| {
        cs_store::create(
            conn,
            NewChangeset {
                conversation_id: spec.conversation_id,
                project_id: spec.project_id,
                status,
                summary: &summary,
                origin: spec.origin,
                repair_attempt: spec.repair_attempt,
                run_id: spec.run_id,
                edits: &edits,
            },
        )
    });
    let changeset = match created {
        Ok(c) => c,
        Err(err) => {
            return Evaluated::Persistence(err.to_string());
        }
    };
    if let Err(error) = db.with(|conn| messages::set_changeset_id(conn, message_id, changeset.id)) {
        return Evaluated::Persistence(error.to_string());
    }

    let reasons: Vec<String> = match (&validation, parse_error) {
        (_, Some(err)) => vec![err],
        (Some(v), None) => v.reasons.clone(),
        (None, None) => Vec::new(),
    };

    logging::audit(
        db,
        if all_valid { Level::Info } else { Level::Warn },
        "changeset",
        if all_valid {
            "changeset proposed"
        } else {
            "changeset failed validation"
        },
        Some(
            &serde_json::json!({
                "changesetId": changeset.id,
                "conversationId": spec.conversation_id,
                "projectId": spec.project_id,
                "runId": spec.run_id,
                "origin": spec.origin,
                "repairAttempt": spec.repair_attempt,
                "files": edits.len(),
                "reasons": reasons,
            })
            .to_string(),
        ),
    );

    if all_valid {
        app.emit(
            "changeset:proposed",
            &serde_json::json!({
                "changesetId": changeset.id,
                "messageId": message_id,
                "summary": summary,
                "fileCount": edits.len(),
            }),
        )
        .ok();
        Evaluated::Proposed {
            changeset_id: changeset.id,
        }
    } else {
        Evaluated::Invalid {
            changeset_id: changeset.id,
            outcomes: verdicts(validation.as_ref()),
            reasons,
        }
    }
}

/// `changeset:invalid`, with `reformatting` true when the section 9 retry
/// is about to follow — so the card can say a corrected version is coming.
fn emit_invalid(
    app: &AppHandle,
    changeset_id: i64,
    message_id: i64,
    reasons: &[String],
    reformatting: bool,
) {
    app.emit(
        "changeset:invalid",
        &serde_json::json!({
            "changesetId": changeset_id,
            "messageId": message_id,
            "reasons": reasons,
            "reformatting": reformatting,
        }),
    )
    .ok();
}

/// One submitted edit as the reformat round sees it: what it was, and whether
/// it passed. Metadata only — never the edit's content.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditVerdict {
    pub index: usize,
    pub op: &'static str,
    pub path: String,
    pub status: &'static str,
    pub reason: Option<String>,
}

fn verdicts(validation: Option<&validate::Validation>) -> Vec<EditVerdict> {
    validation
        .map(|validation| {
            validation
                .edits
                .iter()
                .enumerate()
                .map(|(index, outcome)| EditVerdict {
                    index,
                    op: outcome.edit.op().as_str(),
                    path: outcome.relative.clone(),
                    status: outcome.status.as_str(),
                    reason: outcome.reason.clone(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Section 9's "specific validation failures", in the words sent back.
fn reformat_feedback(reasons: &[String], outcomes: &[EditVerdict]) -> String {
    let data = serde_json::json!({
        "type": "changeset_validation_failure",
        "reasons": reasons,
        "edits": outcomes,
        "request": "Return one corrected proposal. Drop each edit whose status is not `valid`; return every edit whose status is `valid` unchanged."
    });
    format!("The proposed changeset failed local validation.\n\n{data}")
}

/// Decision C5: what each earlier assistant turn's changeset is flattened
/// to. Built here, from store rows, so the model layer never sees the
/// database.
pub fn changeset_summaries(
    db: &Db,
    conversation_id: i64,
) -> Result<HashMap<i64, ChangesetSummary>, crate::store::StoreError> {
    let ids = db.with(|conn| messages::changeset_ids(conn, conversation_id))?;
    let mut map = HashMap::with_capacity(ids.len());
    for id in ids {
        let Some(changeset) = db.with(|conn| cs_store::get(conn, id))? else {
            continue;
        };
        let edits = db.with(|conn| cs_store::list_edits(conn, id))?;
        map.insert(
            id,
            ChangesetSummary {
                id,
                status: changeset.status.as_str(),
                summary: changeset.summary,
                paths: edits.into_iter().map(|e| e.path).collect(),
            },
        );
    }
    Ok(map)
}

pub fn model_error_parts(err: &ModelError) -> (String, String) {
    match err {
        ModelError::MissingApiKey => ("missing_api_key".to_owned(), err.to_string()),
        ModelError::Provider(_) => ("provider_error".to_owned(), err.to_string()),
        ModelError::IncompleteStream => ("incomplete_stream".to_owned(), err.to_string()),
        ModelError::Truncated(_) => ("output_truncated".to_owned(), err.to_string()),
        ModelError::Cancelled => ("cancelled".to_owned(), err.to_string()),
        ModelError::Budget { code, message } | ModelError::AgentLimit { code, message } => {
            (code.clone(), message.clone())
        }
        ModelError::Persistence(_) => ("persistence_error".to_owned(), err.to_string()),
        ModelError::Transport(_) => ("transport_error".to_owned(), err.to_string()),
        ModelError::Parse(_) => ("parse_error".to_owned(), err.to_string()),
        ModelError::InvalidBaseUrl(_) => ("invalid_base_url".to_owned(), err.to_string()),
        ModelError::ContextOverflow(_) => ("context_overflow".to_owned(), err.to_string()),
    }
}

fn finish_completed(app: &AppHandle, message_id: i64) -> Result<(), TurnFailure> {
    let db = app.state::<Db>();
    if let Err(error) =
        db.with(|conn| messages::set_delivery_status(conn, message_id, DeliveryStatus::Completed))
    {
        return Err(persistence_failure(app, message_id, &error.to_string()));
    }
    app.emit(
        "message:complete",
        &serde_json::json!({"messageId":message_id,"usage":null,"stopped":false}),
    )
    .ok();
    Ok(())
}

fn persistence_failure(app: &AppHandle, message_id: i64, message: &str) -> TurnFailure {
    let db = app.state::<Db>();
    let _ = db.with(|conn| messages::set_delivery_status(conn, message_id, DeliveryStatus::Failed));
    logging::audit(
        &db,
        Level::Error,
        "chat",
        "assistant turn persistence failed",
        Some(
            &serde_json::json!({
                "messageId": message_id,
                "code": "persistence_error",
                "error": message,
            })
            .to_string(),
        ),
    );
    app.emit(
        "message:error",
        &serde_json::json!({"messageId":message_id,"code":"persistence_error","message":message}),
    )
    .ok();
    TurnFailure {
        code: "persistence_error".to_owned(),
        message: message.to_owned(),
        budget: false,
    }
}

#[cfg(test)]
mod reformat_feedback_tests {
    use super::*;

    fn verdict(index: usize, op: &'static str, status: &'static str) -> EditVerdict {
        EditVerdict {
            index,
            op,
            path: "app/routes/ping.ts".to_owned(),
            status,
            reason: (status != "valid")
                .then(|| "app/routes/ping.ts: cannot delete — the file does not exist".to_owned()),
        }
    }

    /// The observed failure: the model proposed `[delete, delete, create]` for
    /// a path that did not exist. The reformat round saw only two complaints
    /// about that path, concluded the whole proposal was a mistaken delete, and
    /// returned a single delete — throwing away the one edit that was correct.
    /// The feedback has to name the valid edit, or that is a reasonable read.
    #[test]
    fn the_feedback_marks_which_edits_were_valid() {
        let reasons = vec![
            "app/routes/ping.ts: cannot delete — the file does not exist".to_owned(),
            "app/routes/ping.ts: cannot delete — the file does not exist".to_owned(),
        ];
        let outcomes = vec![
            verdict(0, "delete", "file_missing"),
            verdict(1, "delete", "file_missing"),
            verdict(2, "create", "valid"),
        ];
        let feedback = reformat_feedback(&reasons, &outcomes);
        let json: serde_json::Value =
            serde_json::from_str(feedback.split_once("\n\n").expect("payload").1)
                .expect("the payload must be valid JSON");

        let edits = json["edits"].as_array().expect("edits");
        assert_eq!(edits.len(), 3, "every submitted edit is accounted for");
        assert_eq!(edits[2]["status"], "valid");
        assert_eq!(edits[2]["op"], "create");
        assert_eq!(edits[0]["status"], "file_missing");
        assert!(
            json["request"].as_str().unwrap().contains("unchanged"),
            "the request must say to keep the valid edits"
        );
    }

    /// Metadata only: the feedback names operations and paths, never content.
    #[test]
    fn the_feedback_carries_no_file_content() {
        let outcomes = vec![verdict(0, "create", "valid")];
        let feedback = reformat_feedback(&[], &outcomes);
        assert!(!feedback.contains("content"));
    }

    #[test]
    fn a_parse_failure_has_no_edits_to_report() {
        assert!(verdicts(None).is_empty());
        let feedback = reformat_feedback(&["not valid JSON".to_owned()], &[]);
        let json: serde_json::Value =
            serde_json::from_str(feedback.split_once("\n\n").unwrap().1).unwrap();
        assert_eq!(json["edits"].as_array().unwrap().len(), 0);
    }
}

#[cfg(test)]
mod terminal_tests {
    use super::{announce, terminal_for, Terminal};

    /// Every way an agent turn can end has to say how the row is announced.
    ///
    /// The regression this exists for: cancellation moved from the error
    /// channel to the outcome channel, and its `message:complete` was left
    /// behind. The row was marked cancelled in the database while the
    /// interface kept showing a spinner and a "stopping" composer, because
    /// clearing those is what the event does. Adding an outcome now means
    /// answering this question — the match in `terminal_for` will not compile
    /// until it is.
    #[test]
    fn every_outcome_announces_the_end_of_its_row() {
        use crate::agent::AgentTurnOutcome as Outcome;
        use crate::model::{ModelError, ToolCall};

        let call = || ToolCall {
            call_id: "c1".to_owned(),
            name: "propose_changeset".to_owned(),
            arguments: "{}".to_owned(),
        };
        let cases = [
            (Outcome::Responded, Terminal::Completed),
            (
                Outcome::Proposed {
                    changeset_call: call(),
                },
                Terminal::Completed,
            ),
            (
                Outcome::LimitReached {
                    kind: crate::agent::AgentLimitKind::AgentRounds,
                    final_message: String::new(),
                    changeset_call: None,
                },
                Terminal::Completed,
            ),
            (
                Outcome::Cancelled {
                    changeset_call: Some(call()),
                },
                Terminal::Stopped,
            ),
            (
                Outcome::ProviderFailed {
                    error: ModelError::Provider("502".to_owned()),
                    changeset_call: None,
                },
                Terminal::Failed,
            ),
        ];
        for (outcome, expected) in cases {
            assert_eq!(
                terminal_for(&outcome),
                expected,
                "{outcome:?} announces the wrong ending"
            );
        }
    }

    /// A stop and a completion are the same event carrying different meaning,
    /// and the interface reads `stopped` to tell them apart.
    #[test]
    fn a_stop_is_announced_once_and_as_a_stop() {
        use tauri::Listener;

        let app = crate::test_support::app();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = std::sync::Arc::clone(&seen);
        app.listen("message:complete", move |event| {
            recorder.lock().unwrap().push(event.payload().to_owned());
        });

        announce(&app, 7, Terminal::Stopped, None);
        // The event bus delivers on its own schedule; give it a moment.
        std::thread::sleep(std::time::Duration::from_millis(50));

        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "exactly one terminal event per row");
        assert!(seen[0].contains("\"stopped\":true"), "{}", seen[0]);
        assert!(seen[0].contains("\"messageId\":7"), "{}", seen[0]);
    }
}
