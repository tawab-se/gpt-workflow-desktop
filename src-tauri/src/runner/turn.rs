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
use crate::model::openai::OpenAiProvider;
use crate::model::prompt::{self, ChangesetSummary, ContextFile, PromptMode};
use crate::model::{
    ChatRequest, Completion, HistoryMessage, ImageAttachment, ModelError, Provider, Sink,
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
) -> Result<ChatRequest, crate::store::StoreError> {
    let history = db.with(|conn| messages::list(conn, conversation_id))?;
    let history: Vec<Message> = history
        .into_iter()
        .filter(|m| Some(m.id) != exclude_message_id)
        .collect();
    let summaries = changeset_summaries(db, conversation_id)?;
    let agent = crate::agent::AgentConfig {
        enabled: settings.agent_enabled(),
        web_search_enabled: settings.web_search_enabled,
        max_rounds: settings.guards.max_agent_rounds,
        max_local_tool_calls: settings.guards.max_local_tool_calls,
        max_web_search_calls: settings.guards.max_web_search_calls,
        max_tool_tokens: settings.guards.max_agent_tool_tokens,
        max_files_per_call: settings.guards.max_files_per_tool_call,
        max_search_results: settings.guards.max_search_results,
        timeout_seconds: settings.guards.discovery_timeout_seconds,
        max_excerpt_chars: settings.guards.max_excerpt_chars,
    };
    let agent_tools = crate::agent::tools::ToolRegistry::for_request(
        db,
        Path::new(&project.root_path),
        project.id,
        agent.enabled,
        agent.web_search_enabled && agent.max_web_search_calls > 0,
        true,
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
    Ok(ChatRequest {
        provider: settings.provider.clone(),
        base_url: settings.provider_base_url.clone(),
        model: settings.model.clone(),
        prompt_bundle: prompt::build_bundle(&project.instructions, symbol_map, context, runtime),
        reformat_prompt_bundle: prompt::build_bundle(
            &project.instructions,
            symbol_map,
            context,
            reformat_runtime,
        ),
        history: prompt::history_from_messages(&history, &summaries),
        user_message: user_message.to_owned(),
        user_images,
        tools: vec![prompt::changeset_tool()],
        tool_choice,
        agent,
        agent_tools,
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
    Cancelled,
    Failed(TurnFailure),
    Completed(Completion),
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
        return (CallOutcome::Failed(failure), final_text);
    }
    match result {
        Ok(done) => {
            if let Ok(json) = serde_json::to_string(&done.citations) {
                if let Err(error) =
                    db.with(|conn| messages::set_annotations(conn, message_id, &json))
                {
                    let failure = persistence_failure(app, message_id, &error.to_string());
                    return (CallOutcome::Failed(failure), final_text);
                }
            }
            (CallOutcome::Completed(done.completion), final_text)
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
            (CallOutcome::Cancelled, final_text)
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
            (CallOutcome::Failed(failure), final_text)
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
        CallOutcome::Cancelled => {
            inflight.finish(message_id);
            return TurnResult::Cancelled;
        }
        CallOutcome::Failed(failure) => {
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
    let (reasons, first_id) = match evaluate(&app, &spec, message_id, &call.arguments) {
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
        } => (reasons, changeset_id),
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
    let feedback = reformat_feedback(&reasons);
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

    audit_prompt_manifest(&app, &spec, second_row.id, &retry);
    let (outcome, _) = stream_one(&app, &spec, second_row.id, &retry, &token).await;
    let result = match outcome {
        CallOutcome::Cancelled => TurnResult::Cancelled,
        CallOutcome::Failed(failure) => TurnResult::Failed(failure),
        CallOutcome::Completed(completion) => {
            match completion.tool_calls.iter().find(|c| c.name == TOOL_NAME) {
                Some(call) => match evaluate(&app, &spec, second_row.id, &call.arguments) {
                    Evaluated::Proposed { changeset_id } => TurnResult::Proposed { changeset_id },
                    Evaluated::Invalid {
                        changeset_id,
                        reasons,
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
                "mode": manifest.mode,
                "sections": manifest.sections,
                "availableTools": manifest.available_tools,
                "estimatedTokens": manifest.estimated_tokens,
                "evidenceBlocks": manifest.evidence_blocks,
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
        return (CallOutcome::Failed(failure), final_text);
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
            (CallOutcome::Cancelled, final_text)
        }
        Some(Ok(completion)) => {
            let usage = completion.usage;
            let store_usage = StoreUsage {
                prompt_tokens: usage.prompt_tokens,
                completion_tokens: usage.completion_tokens,
                cached_tokens: usage.cached_tokens,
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
                return (CallOutcome::Failed(failure), final_text);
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
            (CallOutcome::Failed(failure), final_text)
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
    },
    Persistence(String),
}

/// Parses the tool arguments, validates against disk, and records the
/// result: a `proposed` row (superseding any earlier proposal — section 10)
/// or an `invalid` one. Emits `changeset:proposed` on success.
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

/// Section 9's "specific validation failures", in the words sent back.
fn reformat_feedback(reasons: &[String]) -> String {
    let data = serde_json::json!({
        "type": "changeset_validation_failure",
        "reasons": reasons,
        "request": "Return one corrected proposal for only these validation failures."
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
        ModelError::Cancelled => ("cancelled".to_owned(), err.to_string()),
        ModelError::Budget { code, message } | ModelError::AgentLimit { code, message } => {
            (code.clone(), message.clone())
        }
        ModelError::Persistence(_) => ("persistence_error".to_owned(), err.to_string()),
        ModelError::Transport(_) => ("transport_error".to_owned(), err.to_string()),
        ModelError::Parse(_) => ("parse_error".to_owned(), err.to_string()),
        ModelError::InvalidBaseUrl(_) => ("invalid_base_url".to_owned(), err.to_string()),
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
