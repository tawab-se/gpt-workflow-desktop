//! Bounded stateless Responses loop. Each provider round is budget-checked,
//! metered, and followed only by audited read-only local tool execution.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

use base64::Engine;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};
use tokio_util::sync::CancellationToken;

use super::tools::{self, ToolExecution};
use super::{AgentLimitKind, AgentTurnOutcome};
use crate::model::anthropic::{
    anthropic_tool, initial_messages, AnthropicProvider, AnthropicRequest,
};
use crate::model::responses::{Citation, ResponsesProvider, ResponsesRequest};
use crate::model::{ChatRequest, ModelError, Provider, Sink, ToolCall};
use crate::store::agent_tools::{self, NewAgentToolCall};
use crate::store::messages::Role;
use crate::store::settings;
use crate::store::usage::{self, Usage as StoreUsage};
use crate::store::Db;

pub struct AgentRunContext<'a> {
    pub provider: &'a str,
    pub conversation_id: i64,
    pub project_id: i64,
    pub message_id: i64,
    pub run_id: Option<i64>,
    pub attempt: i64,
    pub root: &'a Path,
    pub model: &'a str,
}

pub struct AgentCompletion {
    /// The factual runtime outcome of the turn (V3 Phase 4).
    pub outcome: AgentTurnOutcome,
    /// Citations from completed hosted web-search results only.
    pub citations: Vec<Citation>,
}

/// A round-scoped sink (V3 Phase 4). Each provider round streams into it, but
/// its text is only forwarded to the real sink — and thereby into the durable
/// assistant message — once the round is known to be terminal. Intermediate
/// retrieval narration is discarded, never persisted or shown as the answer.
/// Sits between the model and the durable sink for the length of one round.
///
/// Two different questions get two different answers here. *What is persisted*
/// is only the terminal round's prose — retrieval narration is working-out, not
/// the answer, and it would pollute the saved transcript. *What is shown* is
/// every delta as it arrives, because a turn that spends four rounds reading
/// files with a blank screen in front of the user looks indistinguishable from
/// one that has hung.
///
/// So deltas are buffered for the durable sink and simultaneously emitted live
/// as `agent:thinking`. The UI renders those in a transient area it clears when
/// the durable message lands.
struct RoundSink<'a> {
    inner: &'a mut dyn Sink,
    round_text: String,
    app: AppHandle,
    conversation_id: i64,
    message_id: i64,
    round: i64,
}

impl<'a> RoundSink<'a> {
    fn new(inner: &'a mut dyn Sink, app: &AppHandle, ctx: &AgentRunContext<'_>) -> Self {
        Self {
            inner,
            round_text: String::new(),
            app: app.clone(),
            conversation_id: ctx.conversation_id,
            message_id: ctx.message_id,
            round: 0,
        }
    }

    /// Announces a round so the UI can say which one is running and why the
    /// turn is still going.
    fn begin_round(&mut self, round: i64, of: i64) {
        self.round = round;
        self.round_text.clear();
        self.app
            .emit(
                "agent:round_started",
                json!({
                    "conversationId": self.conversation_id,
                    "messageId": self.message_id,
                    "round": round,
                    "maxRounds": of,
                }),
            )
            .ok();
    }

    /// Forward the current round's text to the durable sink because the round
    /// is terminal, then clear the round buffer.
    fn commit(&mut self) {
        if !self.round_text.is_empty() {
            self.inner.on_delta(&self.round_text);
        }
        self.round_text.clear();
    }

    /// Discard the current round's text because the round was intermediate or
    /// an invalid mixed round; nothing reaches the durable message. The live
    /// narration stays on screen until the round that replaces it, so the user
    /// keeps seeing what happened rather than watching text vanish.
    fn discard(&mut self) {
        self.round_text.clear();
    }

    /// Commit the accumulated finalization prose to the durable sink and return
    /// it, so the caller can carry it in the `LimitReached` outcome.
    fn take_final(&mut self) -> String {
        let text = std::mem::take(&mut self.round_text);
        if !text.is_empty() {
            self.inner.on_delta(&text);
        }
        text
    }
}

/// Conservative OpenAI-compatible tool loop. Hosted provider tools are not
/// advertised on this transport; every local call is still guarded and
/// audited by the same executor used by native Responses and Anthropic.
async fn run_chat_completions(
    app: &AppHandle,
    ctx: AgentRunContext<'_>,
    req: &ChatRequest,
    sink: &mut dyn Sink,
    token: &CancellationToken,
) -> Result<AgentCompletion, ModelError> {
    let db = app.state::<Db>();
    let provider = crate::model::openai::OpenAiProvider::new(ctx.provider);
    let mut round_sink = RoundSink::new(sink, app, &ctx);
    let mut messages = crate::model::openai::initial_messages(req)?;
    let changeset = req
        .provider_tools()
        .find(|tool| tool.name == crate::changeset::schema::TOOL_NAME)
        .map(response_function)
        .unwrap_or_else(|| json!({}));
    let tools = req
        .agent_tools
        .response_specs(changeset)
        .into_iter()
        .map(|tool| {
            json!({
                "type":"function",
                "function":{
                    "name":tool.get("name"),
                    "description":tool.get("description"),
                    "parameters":tool.get("parameters")
                }
            })
        })
        .collect::<Vec<_>>();
    let mut local_calls = 0i64;
    let mut tool_tokens = 0i64;
    let mut seen = HashSet::new();
    // See the Responses site: which files this turn has actually read.
    let mut files_read: HashSet<String> = HashSet::new();
    let seen_revisions = tools::seed_revisions(req);
    let proposal = Mutex::new(super::proposal::ProposalWorkspace::default());
    let plan = Mutex::new(tools::TurnPlan::default());
    let verify_budget = Mutex::new(super::verify::VerifyBudget::default());
    let mut corrected_unsupported = false;

    if req.web_search_requested {
        app.emit("agent:fallback", json!({
            "conversationId":ctx.conversation_id,
            "message":"Hosted web search is not available through Custom Chat Completions. Local project tools remain enabled; use OpenAI Responses or Anthropic for hosted search."
        })).ok();
    }

    for round in 1..=req.agent.max_rounds {
        round_sink.begin_round(round, req.agent.max_rounds);
        if token.is_cancelled() {
            return Err(ModelError::Cancelled);
        }
        enforce_budget(&db, app, &ctx, req, &messages)?;
        app.emit(
            "agent:round",
            json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"round":round}),
        )
        .ok();
        let started = Instant::now();
        audit_round_started(&db, &ctx, round);
        let response = tokio::select! {
            biased;
            _ = token.cancelled() => return Err(ModelError::Cancelled),
            result = provider.stream_messages(&req.base_url, &req.model, &messages, &tools, json!("auto"), &mut round_sink) => result,
        };
        let completed = match response {
            Ok(value) => value,
            Err(error) => {
                if round == 1 && chat_tools_unsupported(&error) {
                    app.emit("agent:fallback", json!({
                        "conversationId":ctx.conversation_id,
                        "message":"This custom provider rejected function tools. DevLoop is continuing once with proposal-only Chat Completions; project exploration tools are unavailable for this turn."
                    })).ok();
                    round_sink.discard();
                    let fallback = provider.stream_chat(req, &mut round_sink).await?;
                    let cost = record_usage(app, &db, &ctx, fallback.usage)?;
                    audit_round_completed(&db, &ctx, round, started, fallback.usage, cost);
                    if let Some(change) = fallback
                        .tool_calls
                        .iter()
                        .find(|call| call.name == crate::changeset::schema::TOOL_NAME)
                    {
                        round_sink.commit();
                        let arguments = audit_terminal_proposal(
                            app,
                            &db,
                            &ctx,
                            ctx.root,
                            &proposal,
                            round,
                            &change.call_id,
                            &change.name,
                            &change.arguments,
                        )?;
                        return Ok(AgentCompletion {
                            outcome: AgentTurnOutcome::Proposed {
                                changeset_call: ToolCall {
                                    call_id: change.call_id.clone(),
                                    name: change.name.clone(),
                                    arguments,
                                },
                            },
                            citations: Vec::new(),
                        });
                    }
                    round_sink.commit();
                    return Ok(AgentCompletion {
                        outcome: AgentTurnOutcome::Responded,
                        citations: Vec::new(),
                    });
                }
                audit_round_failed(&db, &ctx, round, started, &error);
                return Err(error);
            }
        };
        let cost = record_usage(app, &db, &ctx, completed.usage)?;
        audit_round_completed(&db, &ctx, round, started, completed.usage, cost);
        if completed.tool_calls.is_empty() {
            let prose = round_sink.round_text.clone();
            round_sink.commit();
            if let Some(changeset_call) = seal_unsubmitted_draft(&proposal, ctx.root, &prose) {
                audit_auto_seal(&db, &ctx, round);
                return Ok(AgentCompletion {
                    outcome: AgentTurnOutcome::Proposed { changeset_call },
                    citations: Vec::new(),
                });
            }
            return Ok(AgentCompletion {
                outcome: AgentTurnOutcome::Responded,
                citations: Vec::new(),
            });
        }
        if let Some(change) = completed
            .tool_calls
            .iter()
            .find(|call| call.name == crate::changeset::schema::TOOL_NAME)
        {
            if completed.tool_calls.len() != 1 {
                return Err(ModelError::Parse(
                    "propose_changeset must be the only tool call in its terminal round".into(),
                ));
            }
            round_sink.commit();
            let arguments = audit_terminal_proposal(
                app,
                &db,
                &ctx,
                ctx.root,
                &proposal,
                round,
                &change.call_id,
                &change.name,
                &change.arguments,
            )?;
            return Ok(AgentCompletion {
                outcome: AgentTurnOutcome::Proposed {
                    changeset_call: ToolCall {
                        call_id: change.call_id.clone(),
                        name: change.name.clone(),
                        arguments,
                    },
                },
                citations: Vec::new(),
            });
        }

        round_sink.discard();
        messages.push(json!({
            "role":"assistant",
            "content": Value::Null,
            "tool_calls": completed.tool_calls.iter().map(|call| json!({
                "id":call.call_id,"type":"function","function":{"name":call.name,"arguments":call.arguments}
            })).collect::<Vec<_>>()
        }));
        for (index, call) in completed.tool_calls.into_iter().enumerate() {
            let output = if !tools::is_local(&call.name) {
                if corrected_unsupported {
                    return Err(ModelError::Parse(format!(
                        "unsupported function call `{}` repeated after correction",
                        call.name
                    )));
                }
                corrected_unsupported = true;
                protocol_error("unsupported_tool", tools::supported_names())
            } else {
                local_calls += 1;
                let sanitized = sanitize_arguments(&call.name, &call.arguments);
                let audit_id = db
                    .with(|connection| {
                        agent_tools::create(
                            connection,
                            &NewAgentToolCall {
                                conversation_id: ctx.conversation_id,
                                message_id: ctx.message_id,
                                run_id: ctx.run_id,
                                attempt: ctx.attempt,
                                round_index: round,
                                call_index: index as i64 + 1,
                                provider_call_id: &call.call_id,
                                tool_name: &call.name,
                                arguments_json: &sanitized,
                            },
                        )
                    })
                    .map_err(|error| ModelError::Persistence(error.to_string()))?;
                // See the note at the Responses site: the key is claimed on
                // success, not on dispatch, so a failed call stays retryable.
                let duplicate_key = format!("{}:{sanitized}", call.name);
                let duplicate = seen.contains(&duplicate_key);
                if duplicate || local_calls > req.agent.max_local_tool_calls {
                    let (code, message) = if duplicate {
                        (
                            "duplicate_tool_call",
                            "This unchanged tool call already ran in this turn",
                        )
                    } else {
                        ("tool_call_limit", "Local tool call limit reached")
                    };
                    db.with(|connection| {
                        agent_tools::finish(
                            connection,
                            audit_id,
                            "blocked",
                            None,
                            Some(code),
                            Some(message),
                            0,
                        )
                    })
                    .ok();
                    app.emit("agent:tool_completed",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":audit_id,"toolName":call.name,"status":"blocked","durationMs":0})).ok();
                    protocol_error(code, message)
                } else {
                    db.with(|connection| agent_tools::set_running(connection, audit_id))
                        .map_err(|error| ModelError::Persistence(error.to_string()))?;
                    app.emit("agent:tool_started",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":audit_id,"toolName":call.name})).ok();
                    let tool_started = Instant::now();
                    let executor = ToolExecution {
                        app,
                        call_id: &call.call_id,
                        cancellation: token,
                        db: &db,
                        root: ctx.root,
                        project_id: ctx.project_id,
                        conversation_id: ctx.conversation_id,
                        message_id: ctx.message_id,
                        run_id: ctx.run_id,
                        attempt: ctx.attempt,
                        max_results: req.agent.max_search_results,
                        max_files: req.agent.max_files_per_call,
                        timeout_seconds: req.agent.timeout_seconds,
                        remaining_tokens: (req.agent.max_tool_tokens - tool_tokens).max(0),
                        max_excerpt_chars: req.agent.max_excerpt_chars,
                        rounds_remaining: req.agent.max_rounds - round,
                        local_calls_remaining: req.agent.max_local_tool_calls - local_calls,
                        web_calls_remaining: 0,
                        proposal: &proposal,
                        plan: &plan,
                        verify_budget: &verify_budget,
                        max_verify_calls: req.agent.max_verify_calls,
                        verify_timeout_seconds: req.agent.verify_timeout_seconds,
                        seen_revisions: &seen_revisions,
                    };
                    let result = executor.execute(&call.name, &call.arguments).await;
                    let duration = tool_started.elapsed().as_millis().min(i64::MAX as u128) as i64;
                    match result {
                        Ok(value) => {
                            tool_tokens += value.tokens;
                            let meta = value.result_meta.to_string();
                            db.with(|connection| {
                                agent_tools::finish(
                                    connection,
                                    audit_id,
                                    "completed",
                                    Some(&meta),
                                    None,
                                    None,
                                    duration,
                                )
                            })
                            .ok();
                            app.emit("agent:tool_completed",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":audit_id,"toolName":call.name,"status":"completed","durationMs":duration,"resultMeta":value.result_meta})).ok();
                            files_read
                                .extend(read_paths_from_arguments(&call.name, &call.arguments));
                            seen.insert(duplicate_key);
                            value.provider_output
                        }
                        Err(error) => {
                            let audit_error = audit_error_message(&error);
                            db.with(|connection| {
                                agent_tools::finish(
                                    connection,
                                    audit_id,
                                    "failed",
                                    None,
                                    Some(tool_error_code(&error)),
                                    Some(&audit_error),
                                    duration,
                                )
                            })
                            .ok();
                            app.emit("agent:tool_completed",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":audit_id,"toolName":call.name,"status":"failed","durationMs":duration})).ok();
                            // See the Responses site: `no_effect` is the one
                            // failure an identical retry cannot fix.
                            if tool_error_code(&error) == "no_effect" {
                                seen.insert(duplicate_key.clone());
                            }
                            tool_failure_output_with_reads(&error, &files_read)
                        }
                    }
                }
            };
            messages.push(json!({"role":"tool","tool_call_id":call.call_id,"content":output}));
        }
        if local_calls >= req.agent.max_local_tool_calls || tool_tokens >= req.agent.max_tool_tokens
        {
            let kind = if tool_tokens >= req.agent.max_tool_tokens {
                AgentLimitKind::ToolResultTokens
            } else {
                AgentLimitKind::LocalToolCalls
            };
            // Sealing decides the wording, so the completion is built first
            // and its own message is what streams to the user.
            let completion = limit_reached(
                &proposal,
                ctx.root,
                kind,
                LimitProse::Describe,
                "",
                Vec::new(),
            );
            if let AgentTurnOutcome::LimitReached { final_message, .. } = &completion.outcome {
                round_sink.inner.on_delta(final_message);
            }
            return Ok(completion);
        }
    }
    let kind = AgentLimitKind::AgentRounds;
    let completion = limit_reached(
        &proposal,
        ctx.root,
        kind,
        LimitProse::Describe,
        "",
        Vec::new(),
    );
    if let AgentTurnOutcome::LimitReached { final_message, .. } = &completion.outcome {
        round_sink.inner.on_delta(final_message);
    }
    Ok(completion)
}

fn chat_tools_unsupported(error: &ModelError) -> bool {
    let text = error.to_string().to_ascii_lowercase();
    text.contains("tool")
        && (text.contains("unsupported")
            || text.contains("not support")
            || text.contains("unknown"))
        || text.contains("function calling") && text.contains("not")
        || text.contains("parallel_tool_calls")
}

impl Sink for RoundSink<'_> {
    fn on_delta(&mut self, text: &str) {
        self.round_text.push_str(text);
        // Live and ephemeral: this is what the user watches. Whether it also
        // becomes part of the saved message is decided later, by commit or
        // discard, and does not change what is shown now.
        self.app
            .emit(
                "agent:thinking",
                json!({
                    "conversationId": self.conversation_id,
                    "messageId": self.message_id,
                    "round": self.round,
                    "text": text,
                }),
            )
            .ok();
    }

    fn on_status(&mut self, status: &str) {
        // A separate event from `agent:thinking`, which appends: the retry
        // message is a state, not a stream, and twenty-four appended copies
        // would be a wall of near-identical text. This one replaces.
        //
        // Not added to `round_text` either — it is not model output and must
        // not end up in the saved message.
        self.app
            .emit(
                "agent:status",
                json!({
                    "conversationId": self.conversation_id,
                    "messageId": self.message_id,
                    "round": self.round,
                    "text": status,
                }),
            )
            .ok();
    }
}

/// Sent once when a turn tries to end on a promise. It states a fact about the
/// harness the model cannot observe: there is no later turn to finish in.
const CONTINUE_NUDGE: &str = "This turn ends the moment you stop calling tools, and the proposal draft is discarded with it — there is no later turn to finish in. Do the work you just described now, in this turn, and end with propose_changeset. If you genuinely cannot continue, say what is blocking you instead.";

fn audit_continuation(db: &Db, ctx: &AgentRunContext<'_>, round: i64) {
    crate::logging::audit(
        db,
        crate::store::logs::Level::Warn,
        "agent",
        "turn tried to end on a promise; asked it to finish",
        Some(
            &json!({
                "conversationId": ctx.conversation_id,
                "messageId": ctx.message_id,
                "round": round,
            })
            .to_string(),
        ),
    );
}

/// Whether prose ends by promising work rather than delivering it.
///
/// A round with no tool calls ends the turn, so a model that signs off with
/// "next I will implement the page" has silently abandoned the task — there is
/// no next round to do it in. Recorded turns ended exactly that way, after a
/// single `list_project_files`, with nothing built.
///
/// Deliberately conservative and last-line only: a false negative leaves the
/// old behaviour untouched, while a false positive costs one extra round.
fn announces_unfinished_work(prose: &str) -> bool {
    let Some(tail) = prose.lines().rfind(|line| !line.trim().is_empty()) else {
        return false;
    };
    let tail = tail.to_ascii_lowercase();
    const PROMISES: [&str; 10] = [
        "i will ",
        "i'll ",
        "next, i",
        "next i ",
        "let me ",
        "let's ",
        "proceeding",
        "proceed with",
        "i am going to",
        "i'm going to",
    ];
    PROMISES.iter().any(|promise| tail.contains(promise))
}

fn audit_auto_seal(db: &Db, ctx: &AgentRunContext<'_>, round: i64) {
    crate::logging::audit(
        db,
        crate::store::logs::Level::Warn,
        "agent",
        "sealed a draft the turn built but never submitted",
        Some(
            &json!({
                "conversationId": ctx.conversation_id,
                "messageId": ctx.message_id,
                "round": round,
            })
            .to_string(),
        ),
    );
}

/// Seals a draft the turn built but never submitted.
///
/// A turn can reach an ending — terminal prose, or a runtime ceiling — with
/// files sitting in the proposal workspace and no `propose_changeset` call. The
/// draft is turn-local, so it was silently discarded and the user saw an answer
/// about work that no longer existed. Two recorded turns lost a three-file and
/// a ten-file scaffold that way.
///
/// Every `apply` validates the whole draft, so a non-empty draft is already
/// applicable; sealing it changes nothing about safety, because the user still
/// reviews the diff and still clicks Apply. `summary` is the prose the turn
/// produced, which is what the model was writing *about* the draft.
fn seal_unsubmitted_draft(
    proposal: &Mutex<super::proposal::ProposalWorkspace>,
    root: &Path,
    summary: &str,
) -> Option<ToolCall> {
    let guard = proposal.lock().ok()?;
    if !guard.is_active() {
        return None;
    }
    let changeset = guard.finalize(root, guard.revision()?).ok()?;
    let summary = summary.trim();
    let summary = if summary.is_empty() {
        changeset.summary.clone()
    } else {
        summary.lines().next().unwrap_or(summary).trim().to_owned()
    };
    let arguments = serde_json::to_string(&json!({
        "summary": summary,
        "draft_revision": null,
        "edits": changeset.edits,
    }))
    .ok()?;
    Some(ToolCall {
        call_id: format!("devloop-auto-seal-{}", changeset.edits.len()),
        name: crate::changeset::schema::TOOL_NAME.to_owned(),
        arguments,
    })
}

/// The completion for a turn that stopped at a runtime ceiling, carrying any
/// draft the turn had already built.
///
/// Hitting a ceiling is the *worst* moment to discard a draft: a turn that
/// spent its entire round budget writing files is exactly the one with the
/// most to lose. Two recorded turns did precisely that — sixteen rounds each,
/// a full landing page written into the draft, and an empty message delivered
/// — and the work was re-done from scratch in a new conversation. Sealing
/// changes nothing about safety: `apply` validates the whole draft and the
/// user still reviews the diff.
fn limit_reached(
    proposal: &Mutex<super::proposal::ProposalWorkspace>,
    root: &Path,
    kind: AgentLimitKind,
    final_message: LimitProse,
    summary: &str,
    citations: Vec<Citation>,
) -> AgentCompletion {
    // Sealed before the message is chosen, so a message that describes the
    // kept work cannot disagree with whether any was kept.
    let changeset_call = seal_unsubmitted_draft(proposal, root, summary);
    let final_message = match final_message {
        LimitProse::Model(text) => text,
        LimitProse::Describe => limit_message(changeset_call.is_some()),
    };
    AgentCompletion {
        outcome: AgentTurnOutcome::LimitReached {
            kind,
            changeset_call,
            final_message,
        },
        citations,
    }
}

/// What a limit turn says. Finalization prose is the model's own; without it
/// the message is derived from whether a draft was sealed, which is only known
/// after sealing.
enum LimitProse {
    Model(String),
    Describe,
}

/// What a finalization call that could not run returns.
///
/// The call is a courtesy — it turns a ceiling into readable prose — so its
/// failure should cost the user the prose, not the draft. Only when there is
/// no draft to save does this stay the deterministic limit error it was.
fn limit_fallback(
    proposal: &Mutex<super::proposal::ProposalWorkspace>,
    root: &Path,
    kind: AgentLimitKind,
    citations: Vec<Citation>,
) -> Result<AgentCompletion, ModelError> {
    match seal_unsubmitted_draft(proposal, root, "") {
        Some(changeset_call) => Ok(AgentCompletion {
            outcome: AgentTurnOutcome::LimitReached {
                kind,
                final_message: limit_message(true),
                changeset_call: Some(changeset_call),
            },
            citations,
        }),
        // The kind stays on the error for the log; the sentence does not
        // name it, because an implementation detail suggests no next step.
        None => Err(limit_error(kind.code(), &limit_message(false))),
    }
}

pub async fn run(
    app: &AppHandle,
    ctx: AgentRunContext<'_>,
    req: &ChatRequest,
    sink: &mut dyn Sink,
    token: &CancellationToken,
) -> Result<AgentCompletion, ModelError> {
    if ctx.provider == "anthropic" {
        return run_anthropic(app, ctx, req, sink, token).await;
    }
    if req.provider_transport == "chat_completions" {
        return run_chat_completions(app, ctx, req, sink, token).await;
    }
    let db = app.state::<Db>();
    let provider = ResponsesProvider::new(ctx.provider);
    let mut round_sink = RoundSink::new(sink, app, &ctx);
    let mut input = initial_input(req)?;
    let system_prompt = req.system_prompt();
    let changeset = req
        .provider_tools()
        .find(|t| t.name == crate::changeset::schema::TOOL_NAME)
        .map(response_function)
        .unwrap_or_else(|| json!({}));
    let base_tool_specs = req.agent_tools.response_specs(changeset);
    let mut local_calls = 0i64;
    let mut web_calls = 0i64;
    let mut tool_tokens = 0i64;
    let mut citations = Vec::new();
    let mut protocol_correction_used = false;
    let mut continuation_used = false;
    let mut seen_local_calls = HashSet::new();
    // Which files this turn has actually read, so a patch that misses on a
    // file never opened can be told so instead of being sent away with
    // generic advice.
    let mut files_read: HashSet<String> = HashSet::new();
    let seen_revisions = tools::seed_revisions(req);
    let proposal = Mutex::new(super::proposal::ProposalWorkspace::default());
    let plan = Mutex::new(tools::TurnPlan::default());
    let verify_budget = Mutex::new(super::verify::VerifyBudget::default());
    let mut pending_limit: Option<AgentLimitKind> = None;

    for round in 1..=req.agent.max_rounds {
        round_sink.begin_round(round, req.agent.max_rounds);
        if token.is_cancelled() {
            return Err(ModelError::Cancelled);
        }
        if local_calls > 0 && tool_tokens >= req.agent.max_tool_tokens {
            return finalize_responses(
                app,
                &db,
                &ctx,
                req,
                &proposal,
                &input,
                AgentLimitKind::ToolResultTokens,
                citations,
                &mut round_sink,
                token,
            )
            .await;
        }
        enforce_budget(&db, app, &ctx, req, &input)?;
        let remaining_web = (req.agent.max_web_search_calls - web_calls).max(0);
        let mut tool_specs = base_tool_specs.clone();
        if req.agent_tools.web_search_enabled() && remaining_web > 0 {
            tool_specs.push(json!({"type":"web_search"}));
        }
        app.emit(
            "agent:round",
            json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"round":round}),
        )
        .ok();
        let round_started = Instant::now();
        audit_round_started(&db, &ctx, round);
        let request = ResponsesRequest {
            base_url: req.base_url.clone(),
            model: req.model.clone(),
            instructions: system_prompt.clone(),
            input: input.clone(),
            tools: tool_specs.clone(),
            // Repair turns may be constructed as Required for the legacy
            // one-call transport. The agent must first be free to retrieve;
            // its prompt still requires propose_changeset as the terminal call.
            tool_choice: json!("auto"),
            max_tool_calls: (req.agent_tools.web_search_enabled() && remaining_web > 0)
                .then_some(remaining_web),
            cache_key: Some(cache_key(&ctx)),
        };
        let response = tokio::select! {
            biased;
            _ = token.cancelled() => return Err(ModelError::Cancelled),
            result = provider.stream(&request, &mut round_sink) => result,
        };
        let completed = match response {
            Ok(completed) => completed,
            Err(error) => {
                audit_round_failed(&db, &ctx, round, round_started, &error);
                return Err(error);
            }
        };
        let cost = match record_usage(app, &db, &ctx, completed.usage) {
            Ok(cost) => cost,
            Err(error) => {
                audit_round_failed(&db, &ctx, round, round_started, &error);
                return Err(error);
            }
        };
        audit_round_completed(&db, &ctx, round, round_started, completed.usage, cost);
        web_calls += completed.web_search_calls as i64;
        if web_calls > req.agent.max_web_search_calls {
            round_sink.discard();
            return finalize_responses(
                app,
                &db,
                &ctx,
                req,
                &proposal,
                &input,
                AgentLimitKind::WebSearch,
                citations,
                &mut round_sink,
                token,
            )
            .await;
        }
        citations.extend(completed.citations.clone());
        record_web_calls(app, &db, &ctx, round, &completed.output);

        let function_calls = completed.function_calls;
        if function_calls.is_empty() {
            // Terminal prose: this round's text is the durable answer.
            let prose = round_sink.round_text.clone();
            // A model that signed off with "next I will…" has not finished:
            // stopping here is what ends the turn. Give it one round to do the
            // work it just promised, rather than shipping the promise.
            if !continuation_used
                && round < req.agent.max_rounds
                && announces_unfinished_work(&prose)
            {
                continuation_used = true;
                round_sink.discard();
                audit_continuation(&db, &ctx, round);
                input.extend(completed.output);
                input.push(json!({
                    "role": "user",
                    "content": [{"type": "input_text", "text": CONTINUE_NUDGE}]
                }));
                continue;
            }
            round_sink.commit();
            // A draft built this turn and never submitted would otherwise be
            // discarded with the workspace, leaving prose that describes work
            // the user never gets to review.
            if let Some(changeset_call) = seal_unsubmitted_draft(&proposal, ctx.root, &prose) {
                audit_auto_seal(&db, &ctx, round);
                return Ok(AgentCompletion {
                    outcome: AgentTurnOutcome::Proposed { changeset_call },
                    citations,
                });
            }
            return Ok(AgentCompletion {
                outcome: AgentTurnOutcome::Responded,
                citations,
            });
        }
        if let Some(change) = function_calls
            .iter()
            .find(|c| c.name == crate::changeset::schema::TOOL_NAME)
        {
            if function_calls.len() != 1 {
                if protocol_correction_used {
                    round_sink.discard();
                    return finalize_responses(
                        app,
                        &db,
                        &ctx,
                        req,
                        &proposal,
                        &input,
                        AgentLimitKind::RepeatedProtocolCorrection,
                        citations,
                        &mut round_sink,
                        token,
                    )
                    .await;
                }
                // Invalid mixed round: its prose is not persisted.
                round_sink.discard();
                protocol_correction_used = true;
                audit_protocol_error(&db, &ctx, round, "mixed_terminal_call");
                input.extend(completed.output);
                for call in function_calls {
                    input.push(json!({"type":"function_call_output","call_id":call.call_id,
                        "output":protocol_error("mixed_terminal_call", "propose_changeset must be the only call in its terminal round")}));
                }
                continue;
            }
            // Terminal proposal round: keep any concise prose it emitted.
            round_sink.commit();
            let arguments = match audit_terminal_proposal(
                app,
                &db,
                &ctx,
                ctx.root,
                &proposal,
                round,
                &change.call_id,
                &change.name,
                &change.arguments,
            ) {
                Ok(arguments) => arguments,
                // A malformed terminal call is the same class of mistake as a
                // malformed retrieval call, and every other tool gets to see
                // its error and correct it. Ending the turn here discarded a
                // finished draft over an argument shape — the one moment there
                // is most to lose. One correction, then it stands as before.
                Err(error) if !protocol_correction_used => {
                    protocol_correction_used = true;
                    audit_protocol_error(&db, &ctx, round, "invalid_proposal_arguments");
                    input.extend(completed.output);
                    input.push(
                        json!({"type":"function_call_output","call_id":change.call_id,
                        "output":tool_failure_output(&error.to_string())}),
                    );
                    continue;
                }
                Err(error) => return Err(error),
            };
            return Ok(AgentCompletion {
                outcome: AgentTurnOutcome::Proposed {
                    changeset_call: ToolCall {
                        call_id: change.call_id.clone(),
                        name: change.name.clone(),
                        arguments,
                    },
                },
                citations,
            });
        }
        // Retrieval round: its narration is intermediate and never persisted.
        round_sink.discard();
        input.extend(completed.output);
        for (index, call) in function_calls.into_iter().enumerate() {
            if !tools::is_local(&call.name) {
                if protocol_correction_used {
                    return Err(ModelError::Parse(format!(
                        "unsupported function call `{}` repeated after correction",
                        call.name
                    )));
                }
                protocol_correction_used = true;
                audit_protocol_error(&db, &ctx, round, "unsupported_tool");
                input.push(json!({"type":"function_call_output","call_id":call.call_id,
                    "output":protocol_error("unsupported_tool", tools::supported_names())}));
                continue;
            }
            local_calls += 1;
            let sanitized = sanitize_arguments(&call.name, &call.arguments);
            let audit_id = db
                .with(|c| {
                    agent_tools::create(
                        c,
                        &NewAgentToolCall {
                            conversation_id: ctx.conversation_id,
                            message_id: ctx.message_id,
                            run_id: ctx.run_id,
                            attempt: ctx.attempt,
                            round_index: round,
                            call_index: index as i64 + 1,
                            provider_call_id: &call.call_id,
                            tool_name: &call.name,
                            arguments_json: &sanitized,
                        },
                    )
                })
                .map_err(|e| ModelError::Persistence(e.to_string()))?;
            // A call is only "already ran" once it actually produced a result.
            // Claiming the key up front made a failed call unrepeatable: the
            // identical corrected retry came back `duplicate_tool_call`, which
            // is how a recoverable `invalid_arguments` turned terminal.
            let duplicate_key = format!("{}:{sanitized}", call.name);
            if seen_local_calls.contains(&duplicate_key) {
                db.with(|c| {
                    agent_tools::finish(
                        c,
                        audit_id,
                        "blocked",
                        None,
                        Some("duplicate_tool_call"),
                        Some("This unchanged tool call already ran in the current turn"),
                        0,
                    )
                })
                .ok();
                app.emit("agent:tool_completed",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":audit_id,"toolName":call.name,"status":"blocked","durationMs":0})).ok();
                input.push(json!({"type":"function_call_output","call_id":call.call_id,"output":protocol_error("duplicate_tool_call","The identical result is already available earlier in this turn")}));
                continue;
            }
            if local_calls > req.agent.max_local_tool_calls {
                db.with(|c| {
                    agent_tools::finish(
                        c,
                        audit_id,
                        "blocked",
                        None,
                        Some("tool_call_limit"),
                        Some("Local tool call limit reached"),
                        0,
                    )
                })
                .ok();
                app.emit(
                    "agent:tool_completed",
                    json!({"conversationId":ctx.conversation_id,
                    "messageId":ctx.message_id,"toolCallId":audit_id,"toolName":call.name,
                    "status":"blocked","durationMs":0}),
                )
                .ok();
                pending_limit = Some(AgentLimitKind::LocalToolCalls);
                break;
            }
            db.with(|c| agent_tools::set_running(c, audit_id))
                .map_err(|e| ModelError::Persistence(e.to_string()))?;
            app.emit("agent:tool_started",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":audit_id,"toolName":call.name})).ok();
            let started = Instant::now();
            let executor = ToolExecution {
                app,
                call_id: &call.call_id,
                cancellation: token,
                db: &db,
                root: ctx.root,
                project_id: ctx.project_id,
                conversation_id: ctx.conversation_id,
                message_id: ctx.message_id,
                run_id: ctx.run_id,
                attempt: ctx.attempt,
                max_results: req.agent.max_search_results,
                max_files: req.agent.max_files_per_call,
                timeout_seconds: req.agent.timeout_seconds,
                remaining_tokens: (req.agent.max_tool_tokens - tool_tokens).max(0),
                max_excerpt_chars: req.agent.max_excerpt_chars,
                rounds_remaining: req.agent.max_rounds - round,
                local_calls_remaining: req.agent.max_local_tool_calls - local_calls,
                web_calls_remaining: req.agent.max_web_search_calls - web_calls,
                proposal: &proposal,
                plan: &plan,
                verify_budget: &verify_budget,
                max_verify_calls: req.agent.max_verify_calls,
                verify_timeout_seconds: req.agent.verify_timeout_seconds,
                seen_revisions: &seen_revisions,
            };
            let result = tokio::select! {
                biased;
                _ = token.cancelled() => {
                    let duration=started.elapsed().as_millis().min(i64::MAX as u128) as i64;
                    db.with(|c|agent_tools::finish(c,audit_id,"cancelled",None,Some("cancelled"),Some("Tool execution cancelled"),duration)).ok();
                    return Err(ModelError::Cancelled);
                }
                result = executor.execute(&call.name, &call.arguments) => result,
            };
            let duration = started.elapsed().as_millis().min(i64::MAX as u128) as i64;
            let output = match result {
                Ok(out) => {
                    tool_tokens += out.tokens;
                    if tool_tokens > req.agent.max_tool_tokens {
                        db.with(|c| {
                            agent_tools::finish(
                                c,
                                audit_id,
                                "blocked",
                                None,
                                Some("tool_token_limit"),
                                Some("Agent tool token limit reached"),
                                duration,
                            )
                        })
                        .ok();
                        app.emit("agent:tool_completed",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":audit_id,"toolName":call.name,"status":"blocked","durationMs":duration})).ok();
                        pending_limit = Some(AgentLimitKind::ToolResultTokens);
                        break;
                    }
                    let meta = out.result_meta.to_string();
                    db.with(|c| {
                        agent_tools::finish(
                            c,
                            audit_id,
                            "completed",
                            Some(&meta),
                            None,
                            None,
                            duration,
                        )
                    })
                    .ok();
                    app.emit("agent:tool_completed",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":audit_id,"toolName":call.name,"status":"completed","durationMs":duration,"resultMeta":out.result_meta})).ok();
                    files_read.extend(read_paths_from_arguments(&call.name, &call.arguments));
                    seen_local_calls.insert(duplicate_key);
                    out.provider_output
                }
                Err(error) => {
                    let audit_error = audit_error_message(&error);
                    db.with(|c| {
                        agent_tools::finish(
                            c,
                            audit_id,
                            "failed",
                            None,
                            Some(tool_error_code(&error)),
                            Some(&audit_error),
                            duration,
                        )
                    })
                    .ok();
                    app.emit("agent:tool_completed",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":audit_id,"toolName":call.name,"status":"failed","durationMs":duration,"error":error})).ok();
                    // A failed call normally stays retryable, because most
                    // failures are worth a corrected second attempt. `no_effect`
                    // is the exception: the call was well formed and simply
                    // changed nothing, so re-sending these exact arguments can
                    // only fail the same way. Claim the key so the identical
                    // retry is refused as a duplicate and the model has to
                    // read the file or change its edit instead of burning
                    // rounds on a no-op.
                    if tool_error_code(&error) == "no_effect" {
                        seen_local_calls.insert(duplicate_key.clone());
                    }
                    tool_failure_output_with_reads(&error, &files_read)
                }
            };
            input.push(
                json!({"type":"function_call_output","call_id":call.call_id,"output":output}),
            );
        }
        if let Some(kind) = pending_limit {
            return finalize_responses(
                app,
                &db,
                &ctx,
                req,
                &proposal,
                &input,
                kind,
                citations,
                &mut round_sink,
                token,
            )
            .await;
        }
    }
    finalize_responses(
        app,
        &db,
        &ctx,
        req,
        &proposal,
        &input,
        AgentLimitKind::AgentRounds,
        citations,
        &mut round_sink,
        token,
    )
    .await
}

/// The compact structured limit data included in the finalization request.
fn limit_data(kind: AgentLimitKind) -> Value {
    json!({
        "type": "runtime_limit",
        "limit": kind.code(),
        "description": kind.description(),
        "note": "No further retrieval or tool calls can run. State established findings, the exact blocker, and the smallest next action.",
    })
}

/// At most one finalization provider call for the Responses loop when a safe
/// ceiling is reached (V3 Phase 4). It exposes no tools, includes the evidence
/// already in the conversation plus compact limit data, records usage, and
/// enforces budgets first. If it cannot run — cancellation, budget rejection,
/// missing credentials, or provider transport failure — it returns the
/// deterministic limit error naming the specific ceiling, never a generic
/// model failure.
#[allow(clippy::too_many_arguments)]
async fn finalize_responses(
    app: &AppHandle,
    db: &Db,
    ctx: &AgentRunContext<'_>,
    req: &ChatRequest,
    proposal: &Mutex<super::proposal::ProposalWorkspace>,
    input: &[Value],
    kind: AgentLimitKind,
    citations: Vec<Citation>,
    round_sink: &mut RoundSink<'_>,
    token: &CancellationToken,
) -> Result<AgentCompletion, ModelError> {
    if token.is_cancelled() {
        return Err(ModelError::Cancelled);
    }
    audit_limit_reached(db, ctx, kind);
    let mut final_input = input.to_vec();
    final_input.push(json!({"role":"user","content":limit_data(kind).to_string()}));
    // Budget must pass before the finalization dispatch, like any other call.
    if enforce_budget(db, app, ctx, req, &final_input).is_err() {
        return limit_fallback(proposal, ctx.root, kind, citations);
    }
    let provider = ResponsesProvider::new(ctx.provider);
    let request = ResponsesRequest {
        base_url: req.base_url.clone(),
        // Finalization turns a structured ceiling into readable prose. It
        // decides nothing, so it runs on the utility model when one is set.
        model: req.utility_model.clone(),
        instructions: crate::model::prompt::finalization_system(),
        input: final_input,
        tools: Vec::new(),
        tool_choice: json!("none"),
        max_tool_calls: Some(0),
        // The same conversation key: finalization shares the Core contract
        // with the loop it follows, so it should share the routing too.
        cache_key: Some(cache_key(ctx)),
    };
    let started = Instant::now();
    let response = tokio::select! {
        biased;
        _ = token.cancelled() => return Err(ModelError::Cancelled),
        result = provider.stream(&request, round_sink) => result,
    };
    let completed = match response {
        Ok(completed) => completed,
        Err(_) => return limit_fallback(proposal, ctx.root, kind, citations),
    };
    // One usage event for the finalization call, like any provider call.
    // Finalization ran on the utility model, so the usage row names it.
    let cost = record_usage_for(app, db, ctx, &req.utility_model, completed.usage)
        .ok()
        .flatten();
    audit_round_completed(db, ctx, 0, started, completed.usage, cost);
    let final_message = round_sink.take_final();
    Ok(limit_reached(
        proposal,
        ctx.root,
        kind,
        LimitProse::Model(final_message.clone()),
        &final_message,
        citations,
    ))
}

/// A structured tool-failure result with a stable code and a short recovery
/// hint pointing at a different safe call when one could succeed (V3 Phase 4).
/// Audit the terminal `propose_changeset` call and resolve it into the
/// changeset arguments the turn will persist.
///
/// Every other call the model makes has an `agent_tool_calls` row; the one
/// that decides what lands on disk did not, because its name was not legal in
/// the table's CHECK constraint (fixed by migration 0015). That gap made a
/// malformed proposal impossible to diagnose from the audit trail alone.
///
/// The recorded metadata deliberately carries the operations **twice**:
/// `submitted` is what came off the wire, `resolved` is what survived
/// `resolve_proposal_submission`. When a proposal comes out wrong, the pair
/// localizes the fault without a reproduction — matching ops indict the model
/// or the request schema, differing ops indict the resolution step.
///
/// A failure here is still returned to the caller; the audit row is a
/// by-product and never changes the outcome of the turn.
#[allow(clippy::too_many_arguments)]
fn audit_terminal_proposal(
    app: &AppHandle,
    db: &Db,
    ctx: &AgentRunContext<'_>,
    root: &Path,
    proposal: &Mutex<super::proposal::ProposalWorkspace>,
    round: i64,
    call_id: &str,
    name: &str,
    arguments: &str,
) -> Result<String, ModelError> {
    let sanitized = sanitize_arguments(name, arguments);
    let audit_id = db
        .with(|c| {
            agent_tools::create(
                c,
                &NewAgentToolCall {
                    conversation_id: ctx.conversation_id,
                    message_id: ctx.message_id,
                    run_id: ctx.run_id,
                    attempt: ctx.attempt,
                    round_index: round,
                    // The terminal call is always alone in its round; the
                    // mixed-round guard above rejects anything else.
                    call_index: 1,
                    provider_call_id: call_id,
                    tool_name: name,
                    arguments_json: &sanitized,
                },
            )
        })
        .map_err(|e| ModelError::Persistence(e.to_string()))?;
    db.with(|c| agent_tools::set_running(c, audit_id)).ok();
    app.emit(
        "agent:tool_started",
        json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,
            "toolCallId":audit_id,"toolName":name}),
    )
    .ok();

    capture_raw_proposal(db, ctx, round, audit_id, arguments);

    let started = Instant::now();
    let resolved = tools::resolve_proposal_submission(root, proposal, arguments);
    let duration = started.elapsed().as_millis() as i64;

    match &resolved {
        Ok(resolved_arguments) => {
            let meta = json!({
                "submitted": proposal_shape(arguments),
                "resolved": proposal_shape(resolved_arguments),
            });
            db.with(|c| {
                agent_tools::finish(
                    c,
                    audit_id,
                    "completed",
                    Some(&meta.to_string()),
                    None,
                    None,
                    duration,
                )
            })
            .ok();
            app.emit(
                "agent:tool_completed",
                json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,
                    "toolCallId":audit_id,"toolName":name,"status":"completed",
                    "durationMs":duration}),
            )
            .ok();
        }
        Err(error) => {
            let meta = json!({ "submitted": proposal_shape(arguments) });
            db.with(|c| {
                agent_tools::finish(
                    c,
                    audit_id,
                    "failed",
                    Some(&meta.to_string()),
                    Some(tool_error_code(error)),
                    Some(&audit_error_message(error)),
                    duration,
                )
            })
            .ok();
            app.emit(
                "agent:tool_completed",
                json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,
                    "toolCallId":audit_id,"toolName":name,"status":"failed",
                    "durationMs":duration}),
            )
            .ok();
        }
    }

    resolved.map_err(ModelError::Parse)
}

/// The shape of a proposal payload: how many edits, on what paths, under which
/// operations. Paths and operations only — never file contents, so this is
/// safe to store in the metadata-only audit trail.
///
/// An unparseable payload yields `{"parse_error": true}` rather than nothing,
/// so the audit row still distinguishes "the model sent junk" from "the model
/// sent a well-formed proposal with the wrong ops".
fn proposal_shape(arguments: &str) -> Value {
    let Ok(value) = serde_json::from_str::<Value>(arguments) else {
        return json!({ "parse_error": true });
    };
    let edits = value.get("edits").and_then(Value::as_array);
    json!({
        "draft_revision": value.get("draft_revision").and_then(Value::as_str),
        "summary_chars": value.get("summary").and_then(Value::as_str).map_or(0, str::len),
        "edit_count": edits.map_or(0, Vec::len),
        "operations": edits.map(|items| items.iter()
            .map(|edit| edit.get("op").and_then(Value::as_str).unwrap_or("<missing>"))
            .collect::<Vec<_>>()).unwrap_or_default(),
        "paths": edits.map(|items| items.iter()
            .map(|edit| edit.get("path").and_then(Value::as_str).unwrap_or("<missing>"))
            .collect::<Vec<_>>()).unwrap_or_default(),
        // Whether each edit carried a body at all. A `create` with no
        // `content` key is a different failure from one with an empty body.
        "content_chars": edits.map(|items| items.iter()
            .map(|edit| edit.get("content").and_then(Value::as_str).map_or(-1i64, |c| c.len() as i64))
            .collect::<Vec<_>>()).unwrap_or_default(),
    })
}

/// Write the verbatim proposal payload to the activity log, when explicitly
/// asked for. Off by default — the payload contains whole file bodies, which
/// the audit trail otherwise refuses to hold. Secrets are redacted even so.
fn capture_raw_proposal(
    db: &Db,
    ctx: &AgentRunContext<'_>,
    round: i64,
    audit_id: i64,
    arguments: &str,
) {
    if !db
        .with(|c| Ok(settings::debug_capture_raw_proposals(c)))
        .unwrap_or(false)
    {
        return;
    }
    let data = json!({
        "conversationId": ctx.conversation_id,
        "messageId": ctx.message_id,
        "runId": ctx.run_id,
        "round": round,
        "toolCallId": audit_id,
        "model": ctx.model,
        "rawArguments": crate::secrets::redact(arguments),
    });
    crate::logging::audit(
        db,
        crate::store::logs::Level::Debug,
        "changeset",
        "raw proposal payload captured",
        Some(&data.to_string()),
    );
}

fn tool_failure_output(error: &str) -> String {
    let code = tool_error_code(error);
    json!({"error":{"code":code,"message":error,"hint":recovery_hint(code)}}).to_string()
}

/// The same failure output, but able to say that the file was never read.
///
/// A `no_match` on a file the turn has not read is a different mistake from
/// one on a file it has: the search text was invented rather than mistyped,
/// and the generic "copy the search text exactly" advice cannot be followed
/// because there is nothing to copy from. Naming that turns a wasted round —
/// patch, fail, read, patch again — into a single corrected call.
fn tool_failure_output_with_reads(error: &str, files_read: &HashSet<String>) -> String {
    let code = tool_error_code(error);
    if code != "no_match" {
        return tool_failure_output(error);
    }
    let unread = patch_path_from_error(error).filter(|path| !files_read.contains(path));
    let Some(path) = unread else {
        return tool_failure_output(error);
    };
    let hint = format!(
        "This turn has not read {path}. Call read_project_files on it first, \
         then build the search text from the content that comes back — do not \
         retry a search written from memory.",
    );
    json!({"error":{"code":code,"message":error,"hint":hint}}).to_string()
}

/// The paths a successful `read_project_files` call brought into the turn.
///
/// Read from the call's own arguments rather than its output, because the
/// output is a rendered excerpt while the arguments carry the paths verbatim.
/// Only this tool counts: a listing or a search returns names and snippets,
/// not the file content a patch's search text has to be copied from.
fn read_paths_from_arguments(name: &str, arguments: &str) -> Vec<String> {
    if name != tools::READ_PROJECT_FILES {
        return Vec::new();
    }
    let Ok(value) = serde_json::from_str::<Value>(arguments) else {
        return Vec::new();
    };
    value
        .get("files")
        .and_then(Value::as_array)
        .map(|files| {
            files
                .iter()
                .filter_map(|file| file.get("path").and_then(Value::as_str))
                .map(|path| path.replace('\\', "/"))
                .collect()
        })
        .unwrap_or_default()
}

/// The project-relative path a changeset validation error refers to.
///
/// Validation messages are built as `{relative}: {reason}`, so the path is
/// everything before the first colon. Anything that does not look like one
/// path is left alone rather than guessed at.
fn patch_path_from_error(error: &str) -> Option<String> {
    let body = error.strip_prefix("no_match:").unwrap_or(error).trim();
    let candidate = body.split(':').next()?.trim();
    if candidate.is_empty() || candidate.contains(char::is_whitespace) {
        return None;
    }
    Some(candidate.to_owned())
}

/// A one-line recovery hint for a stable tool error code.
fn recovery_hint(code: &str) -> &'static str {
    match code {
        "discovery_unavailable" => {
            "Search is unavailable; read a known file directly with read_project_files or list_project_files."
        }
        "invalid_path" => {
            "Confirm the project-relative path with list_project_files, then retry."
        }
        "skipped_path" => {
            "Read the project's own source rather than a dependency or build directory; its contents come from the package version, not from this project."
        }
        "run_not_found" => "Omit run_id to read the latest run, or check available runs.",
        "invalid_arguments" => {
            "Re-read the tool's parameter schema and send corrected arguments. If a whole-file rewrite came back with no contents, it was too large to write in one reply — patch the sections that change instead."
        }
        "range_required" => "The file is large; request a bounded inclusive line range.",
        "invalid_regex" => "Correct or simplify the regular expression, then retry once.",
        "stale_source" => "Re-read the affected path and rebuild the proposal from the latest revision.",
        "draft_limit" => "Reduce the proposal to the smallest coherent set of files and edits.",
        "proposal_empty" => "Add validated draft edits before inspecting or submitting a draft revision.",
        // The message already names the files whose content matched the
        // original and says what to do about it, so this adds the one step it
        // cannot: go and look before trying again.
        "no_effect" => "Read the affected file's current content before editing it again; do not re-send the same edit.",
        // The message now lists the lines the search matched, so the fix is to
        // extend the anchor. The generic hint used to send the model away to
        // read something instead, which is the opposite of what it needed.
        "ambiguous_match" => {
            "Extend the search to include a neighbouring line that differs between the places listed in the message, then call patch_file again."
        }
        "no_match" => {
            "Copy the search text exactly from the file's current content, whitespace included, then call patch_file again."
        }
        "cancelled" => "Stop the turn and report that the user cancelled the pending action.",
        _ => "Try a different safe read-only call rather than repeating this one.",
    }
}

/// The user-facing message for a deterministic limit error when finalization
/// cannot run.
fn limit_message(sealed: bool) -> String {
    if sealed {
        "This turn ran long and stopped before writing a summary. The files it \
         staged are in the diff — review them, or send a follow-up to continue."
            .to_owned()
    } else {
        "This turn ran long and stopped before proposing any changes. Try \
         narrowing the request."
            .to_owned()
    }
}

async fn run_anthropic(
    app: &AppHandle,
    ctx: AgentRunContext<'_>,
    req: &ChatRequest,
    sink: &mut dyn Sink,
    token: &CancellationToken,
) -> Result<AgentCompletion, ModelError> {
    let db = app.state::<Db>();
    let provider = AnthropicProvider::new(ctx.provider);
    let mut round_sink = RoundSink::new(sink, app, &ctx);
    let mut messages = initial_messages(req)?;
    let system_prompt = req.system_prompt();
    let changeset = req
        .provider_tools()
        .find(|tool| tool.name == crate::changeset::schema::TOOL_NAME)
        .map(anthropic_tool)
        .unwrap_or_else(|| json!({}));
    let mut base_tools = req
        .agent_tools
        .response_specs(response_function_from_value(&changeset));
    for tool in &mut base_tools {
        if tool.get("type").and_then(Value::as_str) == Some("function") {
            *tool = json!({
                "name": tool.get("name"),
                "description": tool.get("description"),
                "input_schema": tool.get("parameters"),
                "strict": tool.get("strict"),
            });
        }
    }
    let mut local_calls = 0i64;
    let mut web_calls = 0i64;
    let mut tool_tokens = 0i64;
    let mut citations = Vec::new();
    let mut protocol_correction_used = false;
    let mut continuation_used = false;
    let mut seen_local_calls = HashSet::new();
    // Which files this turn has actually read, so a patch that misses on a
    // file never opened can be told so instead of being sent away with
    // generic advice.
    let mut files_read: HashSet<String> = HashSet::new();
    let seen_revisions = tools::seed_revisions(req);
    let proposal = Mutex::new(super::proposal::ProposalWorkspace::default());
    let plan = Mutex::new(tools::TurnPlan::default());
    let verify_budget = Mutex::new(super::verify::VerifyBudget::default());
    let mut pending_limit: Option<AgentLimitKind> = None;

    for round in 1..=req.agent.max_rounds {
        round_sink.begin_round(round, req.agent.max_rounds);
        if token.is_cancelled() {
            return Err(ModelError::Cancelled);
        }
        if local_calls > 0 && tool_tokens >= req.agent.max_tool_tokens {
            return finalize_anthropic(
                app,
                &db,
                &ctx,
                req,
                &proposal,
                &messages,
                AgentLimitKind::ToolResultTokens,
                citations,
                &mut round_sink,
                token,
            )
            .await;
        }
        enforce_budget(&db, app, &ctx, req, &messages)?;
        let remaining_web = (req.agent.max_web_search_calls - web_calls).max(0);
        let mut tool_specs = base_tools.clone();
        if req.agent_tools.web_search_enabled() && remaining_web > 0 {
            tool_specs.push(json!({
                "type":"web_search_20260318",
                "name":"web_search",
                "max_uses":remaining_web,
            }));
        }
        app.emit(
            "agent:round",
            json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"round":round}),
        )
        .ok();
        let round_started = Instant::now();
        audit_round_started(&db, &ctx, round);
        let request = AnthropicRequest {
            base_url: req.base_url.clone(),
            model: req.model.clone(),
            system: system_prompt.clone(),
            messages: messages.clone(),
            tools: tool_specs,
            tool_choice: json!({"type":"auto","disable_parallel_tool_use":true}),
            max_tokens: 16_384,
        };
        let response = tokio::select! {
            biased;
            _ = token.cancelled() => return Err(ModelError::Cancelled),
            result = provider.stream_messages(&request, &mut round_sink) => result,
        };
        let completed = match response {
            Ok(completed) => completed,
            Err(error) => {
                audit_round_failed(&db, &ctx, round, round_started, &error);
                return Err(error);
            }
        };
        let cost = match record_usage(app, &db, &ctx, completed.usage) {
            Ok(cost) => cost,
            Err(error) => {
                audit_round_failed(&db, &ctx, round, round_started, &error);
                return Err(error);
            }
        };
        audit_round_completed(&db, &ctx, round, round_started, completed.usage, cost);
        web_calls += completed.web_search_calls as i64;
        if web_calls > req.agent.max_web_search_calls {
            round_sink.discard();
            return finalize_anthropic(
                app,
                &db,
                &ctx,
                req,
                &proposal,
                &messages,
                AgentLimitKind::WebSearch,
                citations,
                &mut round_sink,
                token,
            )
            .await;
        }
        citations.extend(completed.citations.clone());
        record_web_calls(app, &db, &ctx, round, &completed.output);

        let function_calls = completed.tool_calls;
        if function_calls.is_empty() {
            // Terminal prose: this round's text is the durable answer.
            let prose = round_sink.round_text.clone();
            // A model that signed off with "next I will…" has not finished:
            // stopping here is what ends the turn. Give it one round to do the
            // work it just promised, rather than shipping the promise.
            if !continuation_used
                && round < req.agent.max_rounds
                && announces_unfinished_work(&prose)
            {
                continuation_used = true;
                round_sink.discard();
                audit_continuation(&db, &ctx, round);
                messages.push(json!({"role":"assistant","content":completed.output}));
                messages.push(json!({"role":"user","content":CONTINUE_NUDGE}));
                continue;
            }
            round_sink.commit();
            // A draft built this turn and never submitted would otherwise be
            // discarded with the workspace, leaving prose that describes work
            // the user never gets to review.
            if let Some(changeset_call) = seal_unsubmitted_draft(&proposal, ctx.root, &prose) {
                audit_auto_seal(&db, &ctx, round);
                return Ok(AgentCompletion {
                    outcome: AgentTurnOutcome::Proposed { changeset_call },
                    citations,
                });
            }
            return Ok(AgentCompletion {
                outcome: AgentTurnOutcome::Responded,
                citations,
            });
        }
        if let Some(change) = function_calls
            .iter()
            .find(|call| call.name == crate::changeset::schema::TOOL_NAME)
        {
            if function_calls.len() != 1 {
                if protocol_correction_used {
                    round_sink.discard();
                    return finalize_anthropic(
                        app,
                        &db,
                        &ctx,
                        req,
                        &proposal,
                        &messages,
                        AgentLimitKind::RepeatedProtocolCorrection,
                        citations,
                        &mut round_sink,
                        token,
                    )
                    .await;
                }
                // Invalid mixed round: its prose is not persisted.
                round_sink.discard();
                protocol_correction_used = true;
                audit_protocol_error(&db, &ctx, round, "mixed_terminal_call");
                messages.push(json!({"role":"assistant","content":completed.output}));
                let results = function_calls.iter().map(|call| json!({"type":"tool_result","tool_use_id":call.call_id,
                    "content":protocol_error("mixed_terminal_call", "propose_changeset must be the only call in its terminal round")})).collect::<Vec<_>>();
                messages.push(json!({"role":"user","content":results}));
                continue;
            }
            // Terminal proposal round: keep any concise prose it emitted.
            round_sink.commit();
            let arguments = match audit_terminal_proposal(
                app,
                &db,
                &ctx,
                ctx.root,
                &proposal,
                round,
                &change.call_id,
                &change.name,
                &change.arguments,
            ) {
                Ok(arguments) => arguments,
                // As in the Responses loop: a malformed terminal call is a
                // correctable mistake, and ending the turn here would discard
                // a finished draft over an argument shape.
                Err(error) if !protocol_correction_used => {
                    protocol_correction_used = true;
                    audit_protocol_error(&db, &ctx, round, "invalid_proposal_arguments");
                    messages.push(json!({"role":"assistant","content":completed.output.clone()}));
                    messages.push(json!({"role":"user","content":[json!({
                        "type":"tool_result","tool_use_id":change.call_id,
                        "content":tool_failure_output(&error.to_string())})]}));
                    continue;
                }
                Err(error) => return Err(error),
            };
            return Ok(AgentCompletion {
                outcome: AgentTurnOutcome::Proposed {
                    changeset_call: ToolCall {
                        call_id: change.call_id.clone(),
                        name: change.name.clone(),
                        arguments,
                    },
                },
                citations,
            });
        }

        // Retrieval round: its narration is intermediate and never persisted.
        round_sink.discard();
        messages.push(json!({"role":"assistant","content":completed.output}));
        let mut tool_results = Vec::new();
        for (index, call) in function_calls.into_iter().enumerate() {
            if !tools::is_local(&call.name) {
                if protocol_correction_used {
                    return Err(ModelError::Parse(format!(
                        "unsupported function call `{}` repeated after correction",
                        call.name
                    )));
                }
                protocol_correction_used = true;
                audit_protocol_error(&db, &ctx, round, "unsupported_tool");
                tool_results.push(json!({"type":"tool_result","tool_use_id":call.call_id,
                    "content":protocol_error("unsupported_tool", tools::supported_names())}));
                continue;
            }
            local_calls += 1;
            let sanitized = sanitize_arguments(&call.name, &call.arguments);
            let audit_id = db
                .with(|connection| {
                    agent_tools::create(
                        connection,
                        &NewAgentToolCall {
                            conversation_id: ctx.conversation_id,
                            message_id: ctx.message_id,
                            run_id: ctx.run_id,
                            attempt: ctx.attempt,
                            round_index: round,
                            call_index: index as i64 + 1,
                            provider_call_id: &call.call_id,
                            tool_name: &call.name,
                            arguments_json: &sanitized,
                        },
                    )
                })
                .map_err(|error| ModelError::Persistence(error.to_string()))?;
            // A call is only "already ran" once it actually produced a result.
            // Claiming the key up front made a failed call unrepeatable: the
            // identical corrected retry came back `duplicate_tool_call`, which
            // is how a recoverable `invalid_arguments` turned terminal.
            let duplicate_key = format!("{}:{sanitized}", call.name);
            if seen_local_calls.contains(&duplicate_key) {
                db.with(|connection| {
                    agent_tools::finish(
                        connection,
                        audit_id,
                        "blocked",
                        None,
                        Some("duplicate_tool_call"),
                        Some("This unchanged tool call already ran in the current turn"),
                        0,
                    )
                })
                .ok();
                app.emit("agent:tool_completed",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":audit_id,"toolName":call.name,"status":"blocked","durationMs":0})).ok();
                tool_results.push(json!({"type":"tool_result","tool_use_id":call.call_id,"content":protocol_error("duplicate_tool_call","The identical result is already available earlier in this turn")}));
                continue;
            }
            if local_calls > req.agent.max_local_tool_calls {
                db.with(|connection| {
                    agent_tools::finish(
                        connection,
                        audit_id,
                        "blocked",
                        None,
                        Some("tool_call_limit"),
                        Some("Local tool call limit reached"),
                        0,
                    )
                })
                .ok();
                app.emit("agent:tool_completed",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":audit_id,"toolName":call.name,"status":"blocked","durationMs":0})).ok();
                pending_limit = Some(AgentLimitKind::LocalToolCalls);
                break;
            }
            db.with(|connection| agent_tools::set_running(connection, audit_id))
                .map_err(|error| ModelError::Persistence(error.to_string()))?;
            app.emit("agent:tool_started",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":audit_id,"toolName":call.name})).ok();
            let started = Instant::now();
            let executor = ToolExecution {
                app,
                call_id: &call.call_id,
                cancellation: token,
                db: &db,
                root: ctx.root,
                project_id: ctx.project_id,
                conversation_id: ctx.conversation_id,
                message_id: ctx.message_id,
                run_id: ctx.run_id,
                attempt: ctx.attempt,
                max_results: req.agent.max_search_results,
                max_files: req.agent.max_files_per_call,
                timeout_seconds: req.agent.timeout_seconds,
                remaining_tokens: (req.agent.max_tool_tokens - tool_tokens).max(0),
                max_excerpt_chars: req.agent.max_excerpt_chars,
                rounds_remaining: req.agent.max_rounds - round,
                local_calls_remaining: req.agent.max_local_tool_calls - local_calls,
                web_calls_remaining: req.agent.max_web_search_calls - web_calls,
                proposal: &proposal,
                plan: &plan,
                verify_budget: &verify_budget,
                max_verify_calls: req.agent.max_verify_calls,
                verify_timeout_seconds: req.agent.verify_timeout_seconds,
                seen_revisions: &seen_revisions,
            };
            let result = tokio::select! {
                biased;
                _ = token.cancelled() => {
                    let duration=started.elapsed().as_millis().min(i64::MAX as u128) as i64;
                    db.with(|connection|agent_tools::finish(connection,audit_id,"cancelled",None,Some("cancelled"),Some("Tool execution cancelled"),duration)).ok();
                    return Err(ModelError::Cancelled);
                }
                result = executor.execute(&call.name, &call.arguments) => result,
            };
            let duration = started.elapsed().as_millis().min(i64::MAX as u128) as i64;
            let output = match result {
                Ok(output) => {
                    tool_tokens += output.tokens;
                    if tool_tokens > req.agent.max_tool_tokens {
                        db.with(|connection| {
                            agent_tools::finish(
                                connection,
                                audit_id,
                                "blocked",
                                None,
                                Some("tool_token_limit"),
                                Some("Agent tool token limit reached"),
                                duration,
                            )
                        })
                        .ok();
                        app.emit("agent:tool_completed",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":audit_id,"toolName":call.name,"status":"blocked","durationMs":duration})).ok();
                        pending_limit = Some(AgentLimitKind::ToolResultTokens);
                        break;
                    }
                    let meta = output.result_meta.to_string();
                    db.with(|connection| {
                        agent_tools::finish(
                            connection,
                            audit_id,
                            "completed",
                            Some(&meta),
                            None,
                            None,
                            duration,
                        )
                    })
                    .ok();
                    app.emit("agent:tool_completed",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":audit_id,"toolName":call.name,"status":"completed","durationMs":duration,"resultMeta":output.result_meta})).ok();
                    files_read.extend(read_paths_from_arguments(&call.name, &call.arguments));
                    seen_local_calls.insert(duplicate_key);
                    output.provider_output
                }
                Err(error) => {
                    let audit_error = audit_error_message(&error);
                    db.with(|connection| {
                        agent_tools::finish(
                            connection,
                            audit_id,
                            "failed",
                            None,
                            Some(tool_error_code(&error)),
                            Some(&audit_error),
                            duration,
                        )
                    })
                    .ok();
                    app.emit("agent:tool_completed",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":audit_id,"toolName":call.name,"status":"failed","durationMs":duration,"error":error})).ok();
                    // See the Responses site: `no_effect` is the one failure
                    // an identical retry cannot fix, so its key is claimed.
                    if tool_error_code(&error) == "no_effect" {
                        seen_local_calls.insert(duplicate_key.clone());
                    }
                    tool_failure_output_with_reads(&error, &files_read)
                }
            };
            tool_results.push(json!({
                "type":"tool_result",
                "tool_use_id":call.call_id,
                "content":output,
            }));
        }
        messages.push(json!({"role":"user","content":tool_results}));
        if let Some(kind) = pending_limit {
            return finalize_anthropic(
                app,
                &db,
                &ctx,
                req,
                &proposal,
                &messages,
                kind,
                citations,
                &mut round_sink,
                token,
            )
            .await;
        }
    }
    finalize_anthropic(
        app,
        &db,
        &ctx,
        req,
        &proposal,
        &messages,
        AgentLimitKind::AgentRounds,
        citations,
        &mut round_sink,
        token,
    )
    .await
}

/// At most one finalization provider call for the Anthropic loop when a safe
/// ceiling is reached (V3 Phase 4). Mirrors `finalize_responses`: no tools,
/// evidence already in the conversation plus compact limit data, usage
/// recorded, budgets enforced first, and a deterministic limit error rather
/// than a generic failure when it cannot run.
#[allow(clippy::too_many_arguments)]
async fn finalize_anthropic(
    app: &AppHandle,
    db: &Db,
    ctx: &AgentRunContext<'_>,
    req: &ChatRequest,
    proposal: &Mutex<super::proposal::ProposalWorkspace>,
    messages: &[Value],
    kind: AgentLimitKind,
    citations: Vec<Citation>,
    round_sink: &mut RoundSink<'_>,
    token: &CancellationToken,
) -> Result<AgentCompletion, ModelError> {
    if token.is_cancelled() {
        return Err(ModelError::Cancelled);
    }
    audit_limit_reached(db, ctx, kind);
    let mut final_messages = messages.to_vec();
    final_messages.push(json!({"role":"user","content":limit_data(kind).to_string()}));
    if enforce_budget(db, app, ctx, req, &final_messages).is_err() {
        return limit_fallback(proposal, ctx.root, kind, citations);
    }
    let provider = AnthropicProvider::new(ctx.provider);
    let request = AnthropicRequest {
        base_url: req.base_url.clone(),
        // As above: prose over an already-decided outcome.
        model: req.utility_model.clone(),
        system: crate::model::prompt::finalization_system(),
        messages: final_messages,
        tools: Vec::new(),
        tool_choice: json!({"type":"auto"}),
        max_tokens: 16_384,
    };
    let started = Instant::now();
    let response = tokio::select! {
        biased;
        _ = token.cancelled() => return Err(ModelError::Cancelled),
        result = provider.stream_messages(&request, round_sink) => result,
    };
    let completed = match response {
        Ok(completed) => completed,
        Err(_) => return limit_fallback(proposal, ctx.root, kind, citations),
    };
    // Finalization ran on the utility model, so the usage row names it.
    let cost = record_usage_for(app, db, ctx, &req.utility_model, completed.usage)
        .ok()
        .flatten();
    audit_round_completed(db, ctx, 0, started, completed.usage, cost);
    let final_message = round_sink.take_final();
    Ok(limit_reached(
        proposal,
        ctx.root,
        kind,
        LimitProse::Model(final_message.clone()),
        &final_message,
        citations,
    ))
}

fn response_function_from_value(tool: &Value) -> Value {
    json!({
        "type":"function",
        "name":tool.get("name"),
        "description":tool.get("description"),
        "parameters":tool.get("input_schema"),
        "strict":tool.get("strict"),
    })
}

/// The routing key for this conversation's cached prefix.
///
/// Stable for the life of a conversation and distinct between conversations:
/// every round of every turn in one chat asks to be routed to the backend
/// holding its prefix, and two different chats never contend for one entry.
/// The project is included because a conversation id is only unique within it.
fn cache_key(ctx: &AgentRunContext<'_>) -> String {
    format!("p{}-c{}", ctx.project_id, ctx.conversation_id)
}

fn initial_input(req: &ChatRequest) -> Result<Vec<Value>, ModelError> {
    let mut input = Vec::new();
    for message in &req.history {
        let role = match message.role {
            Role::Assistant => "assistant",
            Role::System => "system",
            Role::User | Role::ToolResult => "user",
        };
        input.push(json!({"role":role,"content":message.content}));
    }
    // V3 Phase 3: project guidance and seed evidence are ordered input
    // messages before the current user request; the stable instructions stay
    // in the Responses `instructions` field, and the current request is last.
    for evidence in req.evidence_messages() {
        let content =
            crate::model::prompt::render_message_content(evidence).map_err(ModelError::Parse)?;
        input.push(json!({"role": "user", "content": content}));
    }
    input.push(user_input(req));
    Ok(input)
}

/// The current user turn, as a plain string when there are no images, or as
/// an array of `{type: "input_text"}` / `{type: "input_image"}` blocks when
/// there are — the Responses API's own multimodal input format, distinct
/// from Chat Completions' `image_url` block naming.
fn user_input(req: &ChatRequest) -> Value {
    if req.user_images.is_empty() {
        return json!({"role": "user", "content": req.user_message});
    }
    let mut blocks = vec![json!({"type": "input_text", "text": req.user_message})];
    for image in &req.user_images {
        blocks.push(json!({
            "type": "input_image",
            "image_url": format!(
                "data:{};base64,{}",
                image.mime_type,
                base64::engine::general_purpose::STANDARD.encode(&image.data),
            ),
        }));
    }
    json!({"role": "user", "content": blocks})
}

fn response_function(tool: &crate::model::ToolSpec) -> Value {
    json!({"type":"function","name":tool.name,"description":tool.description,"parameters":tool.parameters,"strict":tool.strict})
}
fn sanitize_arguments(name: &str, arguments: &str) -> String {
    let Ok(value) = serde_json::from_str::<Value>(arguments) else {
        return "{}".into();
    };
    let safe_path = |value: Option<&Value>| {
        value.and_then(Value::as_str).map(|raw| {
            let normalized = raw.replace('\\', "/");
            if normalized.starts_with('/')
                || normalized.contains(":/")
                || normalized.split('/').any(|part| part == "..")
            {
                "<invalid-path>".to_owned()
            } else {
                normalized
            }
        })
    };
    let sanitized = match name {
        tools::LIST_PROJECT_FILES => json!({
            "path_prefix":safe_path(value.get("path_prefix")),
            "query_chars":value.get("query").and_then(Value::as_str).map_or(0,str::len),
            "extension_count":value.get("extensions").and_then(Value::as_array).map_or(0,Vec::len),
            "max_results":value.get("max_results")
        }),
        tools::SEARCH_PROJECT => json!({
            "query_chars":value.get("query").and_then(Value::as_str).map_or(0,str::len),
            "path_prefix":safe_path(value.get("path_prefix")),"max_results":value.get("max_results")
        }),
        tools::INSPECT_SYMBOLS => json!({
            "files":value.get("files").and_then(Value::as_array).map(|items|items.iter().map(|item|safe_path(Some(item))).collect::<Vec<_>>()).unwrap_or_default(),
            "symbol_query_chars":value.get("symbol_query").and_then(Value::as_str).map_or(0,str::len),
            "max_symbols_per_file":value.get("max_symbols_per_file")
        }),
        tools::READ_PROJECT_FILES => {
            json!({"files": value.get("files").and_then(Value::as_array).map(|files| files.iter().map(|file| json!({
            "path": safe_path(file.get("path")), "start_line": file.get("start_line"), "end_line": file.get("end_line")
        })).collect::<Vec<_>>()).unwrap_or_default()})
        }
        tools::GET_GIT_CONTEXT => json!({
            "paths":value.get("paths").and_then(Value::as_array).map(|items|items.iter().map(|item|safe_path(Some(item))).collect::<Vec<_>>()).unwrap_or_default(),
            "include_diff":value.get("include_diff"),"max_diff_chars":value.get("max_diff_chars")
        }),
        tools::GET_RUN_DIAGNOSTICS => {
            json!({"run_id":value.get("run_id"),"failed_only":value.get("failed_only"),"max_excerpt_chars":value.get("max_excerpt_chars")})
        }
        tools::INSPECT_PROJECT_PATHS => {
            json!({"paths": value.get("paths").and_then(Value::as_array).map(|paths| paths.iter().map(|item| json!({
            "path": safe_path(item.get("path")), "intended_operation": item.get("intended_operation")
        })).collect::<Vec<_>>()).unwrap_or_default()})
        }
        tools::SEARCH_PROJECT_TEXT => json!({
            "mode": value.get("mode"), "path_prefix": safe_path(value.get("path_prefix")),
            "include_glob_count": value.get("include_globs").and_then(Value::as_array).map_or(0, Vec::len),
            "case_sensitive": value.get("case_sensitive"), "context_lines": value.get("context_lines"),
            "max_results": value.get("max_results"), "query_chars": value.get("query").and_then(Value::as_str).map_or(0, str::len)
        }),
        tools::APPLY_PATCH_TO_PROPOSAL | crate::changeset::schema::TOOL_NAME => {
            let edits = value.get("edits").and_then(Value::as_array);
            json!({
                "draft_revision": value.get("draft_revision"),
                "edit_count": edits.map_or(0, Vec::len),
                "paths": edits.map(|items| items.iter().map(|edit| safe_path(edit.get("path"))).collect::<Vec<_>>()).unwrap_or_default(),
                "operations": edits.map(|items| items.iter().filter_map(|edit| edit.get("op").and_then(Value::as_str)).collect::<Vec<_>>()).unwrap_or_default()
            })
        }
        tools::UPDATE_PLAN => json!({
            "step_count": value.get("steps").and_then(Value::as_array).map_or(0, Vec::len),
            "statuses": value.get("steps").and_then(Value::as_array).map(|steps| steps.iter().filter_map(|step| step.get("status").and_then(Value::as_str)).collect::<Vec<_>>()).unwrap_or_default()
        }),
        tools::REQUEST_USER_INPUT => json!({
            "option_count": value.get("options").and_then(Value::as_array).map_or(0, Vec::len),
            "question_chars": value.get("question").and_then(Value::as_str).map_or(0, str::len)
        }),
        tools::GET_CONTEXT_REMAINING | tools::LIST_PROJECT_COMMANDS => json!({}),
        // The edit tools must sanitize to something that distinguishes one
        // call from another. They previously fell through to the catch-all
        // below, which made every `create_file` share the key
        // `create_file:{}` — so the second create of a turn was blocked as a
        // duplicate of the first no matter which file it named.
        tools::CREATE_FILE | tools::REPLACE_FILE => json!({
            "path": safe_path(value.get("path")),
            "content_chars": value.get("content").and_then(Value::as_str).map_or(-1i64, |c| c.len() as i64)
        }),
        tools::PATCH_FILE => json!({
            "path": safe_path(value.get("path")),
            "block_count": value.get("blocks").and_then(Value::as_array).map_or(0, Vec::len),
            "search_chars": value.get("blocks").and_then(Value::as_array).map(|blocks| blocks.iter()
                .map(|block| block.get("search").and_then(Value::as_str).map_or(0, str::len)).collect::<Vec<_>>()).unwrap_or_default()
        }),
        tools::DELETE_FILE => json!({ "path": safe_path(value.get("path")) }),
        // Without this, verifying `build` and then `test` looked like the same
        // call and the second was blocked.
        tools::VERIFY_PROPOSAL => json!({ "stage": value.get("stage") }),
        tools::GET_PROJECT_OVERVIEW => json!({
            "max_directories": value.get("max_directories"),
            "max_files": value.get("max_files")
        }),
        // Host and path distinguish one page from another; the query string is
        // reduced to a length because it is where a token would hide.
        tools::FETCH_URL => {
            let raw = value.get("url").and_then(Value::as_str).unwrap_or_default();
            let parsed = reqwest::Url::parse(raw).ok();
            json!({
                "host": parsed.as_ref().and_then(|url| url.host_str().map(str::to_owned)),
                "path": parsed.as_ref().map(|url| url.path().to_owned()),
                "query_chars": parsed.as_ref().and_then(|url| url.query()).map_or(0, str::len),
                "max_chars": value.get("max_chars")
            })
        }
        tools::INSPECT_PROPOSAL => json!({
            "paths":value.get("paths").and_then(Value::as_array).map(|items|items.iter().map(|item|safe_path(Some(item))).collect::<Vec<_>>()).unwrap_or_default(),
            "include_diff":value.get("include_diff"),"max_diff_chars":value.get("max_diff_chars")
        }),
        _ => json!({}),
    };
    crate::secrets::redact(&sanitized.to_string())
}

fn tool_error_code(error: &str) -> &'static str {
    const PREFIX_CODES: &[&str] = &[
        "ambiguous_match",
        "no_match",
        "discovery_unavailable",
        "invalid_arguments",
        "invalid_path",
        "skipped_path",
        "invalid_regex",
        "search_timeout",
        "result_token_limit",
        "too_many_paths",
        "too_many_steps",
        "invalid_plan_state",
        "draft_limit",
        "stale_source",
        "no_effect",
        "proposal_empty",
        "proposal_unavailable",
        "input_already_pending",
        "cancelled",
        "interaction_unavailable",
        "context_unavailable",
    ];
    if let Some(code) = PREFIX_CODES
        .iter()
        .find(|code| error.starts_with(&format!("{code}:")))
    {
        code
    } else if error.contains("not found for this project") {
        "run_not_found"
    } else if error.contains("path") || error.contains("relative") || error.contains("outside") {
        "invalid_path"
    } else if error.starts_with("invalid arguments:") {
        "invalid_arguments"
    } else {
        "tool_error"
    }
}

/// What the audit trail records for a failed tool call.
///
/// This used to replace three codes with a fixed sentence — `invalid_path`
/// became "Path failed project safety validation" whatever the actual cause —
/// which made those failures undiagnosable after the fact: the trail said a
/// path was rejected but never which rule rejected it. The real message is kept
/// instead, redacted, which is what every other code already did.
fn audit_error_message(error: &str) -> String {
    let code = tool_error_code(error);
    // Errors are conventionally `code: detail`; keep the detail, drop the
    // duplicated prefix.
    let detail = error
        .split_once(": ")
        .filter(|(prefix, _)| *prefix == code)
        .map(|(_, detail)| detail)
        .unwrap_or(error)
        .trim();
    let message = if detail.is_empty() {
        format!("Tool failed with {code}")
    } else {
        format!("{code}: {detail}")
    };
    crate::secrets::redact(&message)
}

fn enforce_budget(
    db: &Db,
    app: &AppHandle,
    ctx: &AgentRunContext<'_>,
    req: &ChatRequest,
    input: &[Value],
) -> Result<(), ModelError> {
    let changeset = req
        .provider_tools()
        .find(|t| t.name == crate::changeset::schema::TOOL_NAME)
        .map(response_function)
        .unwrap_or_else(|| json!({}));
    let tool_chars = req
        .agent_tools
        .response_specs(changeset)
        .iter()
        .map(|v| v.to_string().len())
        .sum::<usize>();
    let chars = req.system_prompt().len()
        + tool_chars
        + input.iter().map(|v| v.to_string().len()).sum::<usize>();
    let prompt_tokens = chars.div_ceil(4) as i64;
    let settings = db
        .with(settings::get)
        .map_err(|e| ModelError::Persistence(e.to_string()))?;
    let prices = app.state::<crate::cost::PriceTable>();
    let verdict = if let Some(run_id) = ctx.run_id {
        db.with(|c| {
            crate::cost::budget::check_run(
                c,
                &prices,
                ctx.model,
                prompt_tokens,
                run_id,
                &settings.guards,
            )
        })
    } else {
        db.with(|c| {
            crate::cost::budget::check_message(
                c,
                &prices,
                ctx.model,
                prompt_tokens,
                &settings.guards,
            )
        })
    }
    .map_err(|e| ModelError::Persistence(e.to_string()))?;
    match verdict {
        crate::cost::budget::Verdict::Blocked(g) => Err(ModelError::Budget {
            code: g.code().to_owned(),
            message: g.message(),
        }),
        crate::cost::budget::Verdict::Ok { .. } | crate::cost::budget::Verdict::Unpriced => Ok(()),
    }
}

fn record_usage(
    app: &AppHandle,
    db: &Db,
    ctx: &AgentRunContext<'_>,
    u: crate::model::Usage,
) -> Result<Option<f64>, ModelError> {
    record_usage_for(app, db, ctx, ctx.model, u)
}

/// Usage for a call that did not run on the turn's main model.
///
/// Finalization may be routed to the utility model, and the row has to name
/// the model that was actually called: pricing reads it, and a row naming the
/// wrong model would report the utility call at the main model's rate.
fn record_usage_for(
    app: &AppHandle,
    db: &Db,
    ctx: &AgentRunContext<'_>,
    model: &str,
    u: crate::model::Usage,
) -> Result<Option<f64>, ModelError> {
    let stored = StoreUsage {
        prompt_tokens: u.prompt_tokens,
        completion_tokens: u.completion_tokens,
        cached_tokens: u.cached_tokens,
        cache_write_tokens: u.cache_write_tokens,
        reasoning_tokens: u.reasoning_tokens,
    };
    let prices = app.state::<crate::cost::PriceTable>();
    let cost = prices
        .price_for(model)
        .map(|p| crate::cost::cost_usd(&stored, &p));
    db.with_mut(|connection| {
        let transaction = connection.transaction()?;
        usage::record(
            &transaction,
            ctx.conversation_id,
            ctx.run_id,
            ctx.provider,
            model,
            &stored,
            cost,
        )?;
        if let (Some(run_id), Some(cost)) = (ctx.run_id, cost) {
            crate::store::runs::add_cost(&transaction, run_id, cost)?;
        }
        transaction.commit()?;
        Ok(())
    })
    .map_err(|error| ModelError::Persistence(error.to_string()))?;
    app.emit("usage:updated", ctx.conversation_id).ok();
    Ok(cost)
}

fn limit_error(code: &str, message: &str) -> ModelError {
    ModelError::AgentLimit {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

fn protocol_error(code: &str, message: &str) -> String {
    json!({"error":{"code":code,"message":message,"retryable":true}}).to_string()
}

fn audit_protocol_error(db: &Db, ctx: &AgentRunContext<'_>, round: i64, code: &str) {
    crate::logging::audit(
        db,
        crate::store::logs::Level::Warn,
        "chat",
        "agent protocol correction requested",
        Some(
            &json!({
                "conversationId": ctx.conversation_id,
                "runId": ctx.run_id,
                "round": round,
                "code": code,
            })
            .to_string(),
        ),
    );
}

/// Records that a safe ceiling was reached and finalization is being attempted
/// (V3 Phase 4): outcome and limit kind, metadata only.
fn audit_limit_reached(db: &Db, ctx: &AgentRunContext<'_>, kind: AgentLimitKind) {
    crate::logging::audit(
        db,
        crate::store::logs::Level::Info,
        "chat",
        "agent limit reached, finalizing",
        Some(
            &json!({
                "conversationId": ctx.conversation_id,
                "runId": ctx.run_id,
                "outcome": "limit_reached",
                "limitKind": kind.code(),
            })
            .to_string(),
        ),
    );
}

fn audit_round_started(db: &Db, ctx: &AgentRunContext<'_>, round: i64) {
    crate::logging::audit(db, crate::store::logs::Level::Info, "chat", "agent model call started",
        Some(&json!({"conversationId":ctx.conversation_id,"runId":ctx.run_id,"provider":ctx.provider,
            "model":ctx.model,"round":round}).to_string()));
}

fn audit_round_completed(
    db: &Db,
    ctx: &AgentRunContext<'_>,
    round: i64,
    started: Instant,
    usage: crate::model::Usage,
    cost: Option<f64>,
) {
    crate::logging::audit(db, crate::store::logs::Level::Info, "chat", "agent model call completed",
        Some(&json!({"conversationId":ctx.conversation_id,"runId":ctx.run_id,"provider":ctx.provider,
            "model":ctx.model,"round":round,"durationMs":started.elapsed().as_millis(),
            "promptTokens":usage.prompt_tokens,"completionTokens":usage.completion_tokens,"costUsd":cost}).to_string()));
}

fn audit_round_failed(
    db: &Db,
    ctx: &AgentRunContext<'_>,
    round: i64,
    started: Instant,
    error: &ModelError,
) {
    let code = match error {
        ModelError::MissingApiKey => "missing_api_key",
        ModelError::Provider(_) => "provider_error",
        ModelError::Transport(_) => "transport_error",
        ModelError::Parse(_) => "parse_error",
        ModelError::InvalidBaseUrl(_) => "invalid_base_url",
        ModelError::IncompleteStream => "incomplete_stream",
        ModelError::Truncated(_) => "output_truncated",
        ModelError::Cancelled => "cancelled",
        ModelError::Budget { code, .. } | ModelError::AgentLimit { code, .. } => code,
        ModelError::Persistence(_) => "persistence_error",
    };
    crate::logging::audit(db, crate::store::logs::Level::Error, "chat", "agent model call failed",
        Some(&json!({"conversationId":ctx.conversation_id,"runId":ctx.run_id,"provider":ctx.provider,
            "model":ctx.model,"round":round,"durationMs":started.elapsed().as_millis(),"code":code,
            "usageAvailable":false}).to_string()));
}

fn record_web_calls(
    app: &AppHandle,
    db: &Db,
    ctx: &AgentRunContext<'_>,
    round: i64,
    output: &[Value],
) {
    for item in output.iter().filter(|value| {
        value.get("type").and_then(Value::as_str) == Some("web_search_call")
            || (value.get("type").and_then(Value::as_str) == Some("server_tool_use")
                && value.get("name").and_then(Value::as_str) == Some("web_search"))
    }) {
        let call_id = item
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("web_search");
        let args = json!({"action":item.get("action")}).to_string();
        if let Ok(id) = db.with(|c| {
            agent_tools::create(
                c,
                &NewAgentToolCall {
                    conversation_id: ctx.conversation_id,
                    message_id: ctx.message_id,
                    run_id: ctx.run_id,
                    attempt: ctx.attempt,
                    round_index: round,
                    call_index: 0,
                    provider_call_id: call_id,
                    tool_name: "web_search",
                    arguments_json: &args,
                },
            )
        }) {
            let meta = json!({"sources":item.pointer("/action/sources")}).to_string();
            db.with(|c| agent_tools::finish(c, id, "completed", Some(&meta), None, None, 0))
                .ok();
            app.emit("agent:tool_completed",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":id,"toolName":"web_search","status":"completed","durationMs":0})).ok();
        }
    }
}

#[cfg(test)]
mod sanitize_tests {
    use super::sanitize_arguments;
    use crate::agent::tools::TOOL_CATALOG;

    /// Representative arguments per tool, differing only in the field that
    /// should make two calls distinct.
    fn two_distinct_calls(name: &str) -> Option<(String, String)> {
        let pair = match name {
            "create_file" | "replace_file" => (
                r#"{"path":"a/one.ts","content":"one"}"#,
                r#"{"path":"a/two.ts","content":"two"}"#,
            ),
            "delete_file" => (r#"{"path":"a/one.ts"}"#, r#"{"path":"a/two.ts"}"#),
            "patch_file" => (
                r#"{"path":"a/one.ts","blocks":[{"search":"x","replace":"y"}]}"#,
                r#"{"path":"a/two.ts","blocks":[{"search":"x","replace":"y"}]}"#,
            ),
            "read_project_files" => (
                r#"{"files":[{"path":"a.ts","start_line":null,"end_line":null}]}"#,
                r#"{"files":[{"path":"b.ts","start_line":null,"end_line":null}]}"#,
            ),
            "list_project_files" => (
                r#"{"path_prefix":"src","query":null,"extensions":null,"max_results":null}"#,
                r#"{"path_prefix":"app","query":null,"extensions":null,"max_results":null}"#,
            ),
            "inspect_project_paths" => (
                r#"{"paths":[{"path":"a.ts","intended_operation":"create"}]}"#,
                r#"{"paths":[{"path":"b.ts","intended_operation":"create"}]}"#,
            ),
            "search_project" => (
                r#"{"query":"one","path_prefix":"src","max_results":null}"#,
                r#"{"query":"one","path_prefix":"app","max_results":null}"#,
            ),
            "search_project_text" => (
                r#"{"query":"a","mode":"literal","path_prefix":"src","include_globs":[],"case_sensitive":false,"context_lines":0,"max_results":10}"#,
                r#"{"query":"a","mode":"literal","path_prefix":"app","include_globs":[],"case_sensitive":false,"context_lines":0,"max_results":10}"#,
            ),
            "inspect_symbols" => (
                r#"{"files":["a.ts"],"symbol_query":null,"max_symbols_per_file":null}"#,
                r#"{"files":["b.ts"],"symbol_query":null,"max_symbols_per_file":null}"#,
            ),
            "get_git_context" => (
                r#"{"paths":["a.ts"],"include_diff":true,"max_diff_chars":null}"#,
                r#"{"paths":["b.ts"],"include_diff":true,"max_diff_chars":null}"#,
            ),
            "get_run_diagnostics" => (
                r#"{"run_id":1,"failed_only":true,"max_excerpt_chars":null}"#,
                r#"{"run_id":2,"failed_only":true,"max_excerpt_chars":null}"#,
            ),
            "inspect_proposal" => (
                r#"{"paths":["a.ts"],"include_diff":true,"max_diff_chars":100}"#,
                r#"{"paths":["b.ts"],"include_diff":true,"max_diff_chars":100}"#,
            ),
            "get_project_overview" => (
                r#"{"max_directories":10,"max_files":10}"#,
                r#"{"max_directories":60,"max_files":40}"#,
            ),
            "fetch_url" => (
                r#"{"url":"https://example.com/a","max_chars":null}"#,
                r#"{"url":"https://example.com/b","max_chars":null}"#,
            ),
            "apply_patch_to_proposal" | "propose_changeset" => (
                r#"{"summary":"s","draft_revision":null,"edits":[{"op":"create","path":"a.ts","content":"x","blocks":null}]}"#,
                r#"{"summary":"s","draft_revision":null,"edits":[{"op":"create","path":"b.ts","content":"x","blocks":null}]}"#,
            ),
            "update_plan" => (
                r#"{"explanation":null,"steps":[{"step":"a","status":"pending"}]}"#,
                r#"{"explanation":null,"steps":[{"step":"a","status":"pending"},{"step":"b","status":"pending"}]}"#,
            ),
            "request_user_input" => (
                r#"{"question":"a","options":[]}"#,
                r#"{"question":"a longer question","options":[]}"#,
            ),
            "verify_proposal" => (r#"{"stage":"build"}"#, r#"{"stage":"test"}"#),
            // Genuinely argument-free: two calls really are the same call.
            "get_context_remaining" | "list_project_commands" | "web_search" => return None,
            _ => return None,
        };
        Some((pair.0.to_owned(), pair.1.to_owned()))
    }

    /// The duplicate guard keys on the *sanitized* arguments, so a tool that
    /// sanitizes two different calls to the same value makes the second one
    /// unrepeatable for the rest of the turn.
    ///
    /// This is not hypothetical: the four edit tools shipped without a match
    /// arm, fell through to the catch-all `{}`, and every `create_file` after
    /// the first was blocked as a duplicate of it — whatever file it named. A
    /// turn burned five of its sixteen rounds that way and never proposed.
    #[test]
    fn distinct_calls_never_sanitize_to_the_same_key() {
        for tool in TOOL_CATALOG {
            let Some((first, second)) = two_distinct_calls(tool.name) else {
                continue;
            };
            let one = sanitize_arguments(tool.name, &first);
            let two = sanitize_arguments(tool.name, &second);
            assert_ne!(
                one, two,
                "`{}` collapses two different calls to the same duplicate key: {one}",
                tool.name
            );
        }
    }

    /// A tool with arguments that sanitizes to `{}` has fallen through to the
    /// catch-all, which is how the collision above happened silently.
    #[test]
    fn no_tool_with_arguments_falls_through_to_the_catch_all() {
        for tool in TOOL_CATALOG {
            let Some((first, _)) = two_distinct_calls(tool.name) else {
                continue;
            };
            assert_ne!(
                sanitize_arguments(tool.name, &first),
                "{}",
                "`{}` has no sanitize arm — add one beside the others",
                tool.name
            );
        }
    }

    /// Sanitizing is also what the audit trail stores, so it must stay
    /// metadata: shapes and sizes, never file contents.
    #[test]
    fn file_contents_never_reach_the_audit_trail() {
        let sanitized = sanitize_arguments(
            "create_file",
            r#"{"path":"src/secret.ts","content":"const apiKey = 'sk-live-do-not-store';"}"#,
        );
        assert!(!sanitized.contains("sk-live"), "{sanitized}");
        assert!(!sanitized.contains("apiKey"), "{sanitized}");
        assert!(sanitized.contains("src/secret.ts"));
        assert!(sanitized.contains("content_chars"));
    }

    /// A path that escapes the project is recorded as such rather than stored.
    #[test]
    fn escaping_paths_are_marked_not_recorded() {
        let sanitized = sanitize_arguments("delete_file", r#"{"path":"../../etc/passwd"}"#);
        assert!(sanitized.contains("<invalid-path>"), "{sanitized}");
        assert!(!sanitized.contains("passwd"), "{sanitized}");
    }

    /// A failed call has to say why, or a failure like round 12 of the turn
    /// that prompted these tests -- `apply_patch_to_proposal` rejecting three
    /// ordinary-looking paths -- leaves nothing to diagnose from.
    #[test]
    fn a_failure_records_its_actual_cause() {
        let message = super::audit_error_message(
            "invalid_path: `app/x.tsx` resolves outside the project root",
        );
        assert!(
            message.contains("resolves outside the project root"),
            "{message}"
        );
        assert!(message.starts_with("invalid_path:"), "{message}");
        assert!(
            !message.contains("failed project safety validation"),
            "{message}"
        );
    }

    /// An error with no `code: detail` shape keeps its text rather than being
    /// flattened to a category, which is the whole point.
    #[test]
    fn an_unprefixed_error_keeps_its_text() {
        let message = super::audit_error_message("proposal_empty");
        assert!(message.contains("proposal_empty"), "{message}");
    }

    /// A URL's query string is where a token hides, so it is reduced to a
    /// length while host and path stay legible.
    #[test]
    fn fetch_url_keeps_the_page_but_not_the_query() {
        let sanitized = sanitize_arguments(
            "fetch_url",
            r#"{"url":"https://api.example.com/docs?token=secret-value","max_chars":null}"#,
        );
        assert!(sanitized.contains("api.example.com"), "{sanitized}");
        assert!(sanitized.contains("/docs"), "{sanitized}");
        assert!(!sanitized.contains("secret-value"), "{sanitized}");
    }
}

#[cfg(test)]
mod tests {
    use super::{limit_fallback, limit_message, limit_reached, proposal_shape, LimitProse};
    use crate::agent::proposal::ProposalWorkspace;
    use crate::agent::{AgentLimitKind, AgentTurnOutcome};
    use crate::changeset::schema::Edit;
    use serde_json::json;
    use std::sync::Mutex;

    /// A workspace holding one created file, rooted in a fresh temp directory.
    fn drafted(tag: &str) -> (std::path::PathBuf, Mutex<ProposalWorkspace>) {
        let root = std::env::temp_dir().join(format!(
            "devloop-seal-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let mut workspace = ProposalWorkspace::default();
        workspace
            .apply(
                &root,
                "landing page".to_owned(),
                vec![Edit::Create {
                    path: "index.html".to_owned(),
                    content: "<!doctype html><title>FlowPilot</title>".to_owned(),
                }],
            )
            .unwrap();
        assert!(workspace.is_active());
        (root, Mutex::new(workspace))
    }

    fn sealed_call(outcome: &AgentTurnOutcome) -> Option<&crate::model::ToolCall> {
        match outcome {
            AgentTurnOutcome::LimitReached { changeset_call, .. } => changeset_call.as_ref(),
            _ => None,
        }
    }

    /// The recorded failure this exists to prevent: sixteen rounds spent, a
    /// full page written into the draft, and an empty message delivered.
    #[test]
    fn a_round_ceiling_seals_the_draft_instead_of_discarding_it() {
        let (root, proposal) = drafted("ceiling");
        let completion = limit_reached(
            &proposal,
            &root,
            AgentLimitKind::AgentRounds,
            LimitProse::Model("I ran out of rounds.".to_owned()),
            "Add the FlowPilot landing page",
            Vec::new(),
        );
        let call = sealed_call(&completion.outcome).expect("the draft is sealed");
        assert_eq!(call.name, crate::changeset::schema::TOOL_NAME);
        assert!(call.arguments.contains("index.html"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_ceiling_with_no_draft_carries_no_changeset() {
        let root = std::env::temp_dir().join(format!("devloop-seal-empty-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let proposal = Mutex::new(ProposalWorkspace::default());
        let completion = limit_reached(
            &proposal,
            &root,
            AgentLimitKind::AgentRounds,
            LimitProse::Model("I ran out of rounds.".to_owned()),
            "",
            Vec::new(),
        );
        assert!(sealed_call(&completion.outcome).is_none());
        std::fs::remove_dir_all(&root).ok();
    }

    /// A finalization call that cannot run costs the user the prose, not the
    /// files — conversation 39's turn failed here and delivered nothing.
    #[test]
    fn a_failed_finalization_still_returns_the_draft() {
        let (root, proposal) = drafted("fallback");
        let completion =
            limit_fallback(&proposal, &root, AgentLimitKind::AgentRounds, Vec::new()).unwrap();
        assert!(sealed_call(&completion.outcome).is_some());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_sealed_limit_names_the_kept_work_and_the_diff() {
        let message = limit_message(true);
        assert!(
            message.contains("diff"),
            "points at where the work is: {message}"
        );
        assert!(
            !message.contains("could not be generated"),
            "must not claim nothing was produced when a draft was kept: {message}"
        );
    }

    #[test]
    fn an_unsealed_limit_gives_a_next_step() {
        let message = limit_message(false);
        assert!(
            message.contains("narrowing"),
            "names something the user can do: {message}"
        );
    }

    #[test]
    fn no_limit_message_uses_internal_vocabulary() {
        // "round limit" is an implementation detail that suggests no action.
        // It belongs in the audit record, which keeps the kind either way.
        for message in [limit_message(true), limit_message(false)] {
            assert!(!message.contains("round limit"), "{message}");
            assert!(!message.contains("tool-call limit"), "{message}");
        }
    }

    /// The message is derived after sealing, so the two cannot disagree.
    #[test]
    fn a_described_limit_with_a_draft_names_the_kept_work() {
        let (root, proposal) = drafted("described");
        let completion = limit_reached(
            &proposal,
            &root,
            AgentLimitKind::AgentRounds,
            LimitProse::Describe,
            "Add the FlowPilot landing page",
            Vec::new(),
        );
        let AgentTurnOutcome::LimitReached { final_message, .. } = &completion.outcome else {
            panic!("expected a limit outcome");
        };
        assert!(
            sealed_call(&completion.outcome).is_some(),
            "a draft was kept"
        );
        assert!(
            final_message.contains("diff"),
            "the sentence points at the kept work: {final_message}"
        );
    }

    #[test]
    fn a_described_limit_with_no_draft_gives_a_next_step() {
        let root = std::env::temp_dir();
        let proposal = Mutex::new(ProposalWorkspace::default());
        let completion = limit_reached(
            &proposal,
            &root,
            AgentLimitKind::AgentRounds,
            LimitProse::Describe,
            "",
            Vec::new(),
        );
        let AgentTurnOutcome::LimitReached { final_message, .. } = &completion.outcome else {
            panic!("expected a limit outcome");
        };
        assert!(
            sealed_call(&completion.outcome).is_none(),
            "nothing to keep"
        );
        assert!(
            final_message.contains("narrowing"),
            "the sentence names a next step: {final_message}"
        );
    }

    #[test]
    fn a_failed_finalization_with_no_draft_is_still_an_error() {
        let root = std::env::temp_dir().join(format!("devloop-seal-none-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let proposal = Mutex::new(ProposalWorkspace::default());
        assert!(limit_fallback(&proposal, &root, AgentLimitKind::AgentRounds, Vec::new()).is_err());
        std::fs::remove_dir_all(&root).ok();
    }

    /// The exact symptom this instrumentation exists to diagnose: a summary
    /// describing a creation, edits that only delete. `proposal_shape` has to
    /// surface that mismatch, because it is the whole signal.
    #[test]
    fn reports_operations_and_missing_bodies() {
        let shape = proposal_shape(
            &json!({
                "summary": "Add a new Hello World screen route at /hello-world",
                "edits": [{ "op": "delete", "path": "app/routes/hello-world.tsx" }],
                "draft_revision": null
            })
            .to_string(),
        );
        assert_eq!(shape["edit_count"], 1);
        assert_eq!(shape["operations"], json!(["delete"]));
        assert_eq!(shape["paths"], json!(["app/routes/hello-world.tsx"]));
        // -1 distinguishes "no content key at all" from an empty body.
        assert_eq!(shape["content_chars"], json!([-1]));
        assert_eq!(shape["summary_chars"], 50);
    }

    #[test]
    fn distinguishes_an_empty_body_from_an_absent_one() {
        let shape = proposal_shape(
            &json!({
                "summary": "s",
                "edits": [
                    { "op": "create", "path": "a.ts", "content": "" },
                    { "op": "create", "path": "b.ts", "content": "export {}" },
                    { "op": "delete", "path": "c.ts" }
                ]
            })
            .to_string(),
        );
        assert_eq!(shape["operations"], json!(["create", "create", "delete"]));
        assert_eq!(shape["content_chars"], json!([0, 9, -1]));
    }

    /// A payload that never parsed must still be distinguishable in the audit
    /// row from a well-formed proposal carrying the wrong operations.
    #[test]
    fn marks_an_unparseable_payload() {
        assert_eq!(proposal_shape("{not json"), json!({ "parse_error": true }));
    }

    #[test]
    fn records_a_draft_revision_submission() {
        let shape =
            proposal_shape(&json!({ "summary": "s", "draft_revision": "rev-3" }).to_string());
        assert_eq!(shape["draft_revision"], "rev-3");
        assert_eq!(shape["edit_count"], 0);
        assert_eq!(shape["operations"], json!([]));
    }

    /// An edit missing `op` entirely is a distinct failure from a valid op;
    /// it must not silently vanish from the operations list.
    #[test]
    fn flags_a_malformed_edit_rather_than_dropping_it() {
        let shape = proposal_shape(
            &json!({ "summary": "s", "edits": [{ "path": "a.ts" }, { "op": "create" }] })
                .to_string(),
        );
        assert_eq!(shape["operations"], json!(["<missing>", "create"]));
        assert_eq!(shape["paths"], json!(["a.ts", "<missing>"]));
        assert_eq!(shape["edit_count"], 2);
    }
}

#[cfg(test)]
mod continuation_tests {
    use super::announces_unfinished_work;

    /// A turn ends the moment the model stops calling tools, so prose that
    /// promises the next step has abandoned the task. These are the shapes that
    /// actually ended recorded turns with nothing built.
    #[test]
    fn a_promise_of_more_work_is_recognised() {
        for prose in [
            "There are no files yet.\n\nNext, I will plan the page structure and then proceed with the implementation.",
            "I'll now create the landing page files.",
            "Let me start by scaffolding the project.",
            "Understood. Proceeding with the implementation.",
            "I am going to add the missing route.",
        ] {
            assert!(
                announces_unfinished_work(prose),
                "should have been treated as unfinished: {prose:?}"
            );
        }
    }

    /// A finished answer must not be nudged: that would cost a round and read
    /// as the agent talking to itself.
    #[test]
    fn a_finished_answer_is_left_alone() {
        for prose in [
            "The project is a Remix app with three routes: /, /health, and /ping.",
            "I cannot answer that without the build output; no run has been recorded yet.",
            "Done — the proposal adds app/routes/ping.ts and updates the route table.",
            "",
        ] {
            assert!(
                !announces_unfinished_work(prose),
                "should have been treated as finished: {prose:?}"
            );
        }
    }

    /// Only the closing line decides. A plan that mentions future steps in the
    /// middle and then delivers is finished.
    #[test]
    fn only_the_closing_line_counts() {
        let prose = "I will need to check the router first.\n\nThe route table lives in app/root.tsx and already registers every page.";
        assert!(!announces_unfinished_work(prose));
    }
}

#[cfg(test)]
mod unread_patch_hint_tests {
    use super::*;

    fn read_call(path: &str) -> String {
        json!({"files":[{"path":path,"start_line":null,"end_line":null}]}).to_string()
    }

    #[test]
    fn a_read_call_contributes_the_paths_it_asked_for() {
        let paths = read_paths_from_arguments(tools::READ_PROJECT_FILES, &read_call("index.html"));
        assert_eq!(paths, vec!["index.html".to_owned()]);
    }

    /// A listing or a search returns names and snippets, not the content a
    /// search block has to be copied from, so they must not count as a read.
    #[test]
    fn only_reading_a_file_counts_as_having_read_it() {
        assert!(
            read_paths_from_arguments(tools::LIST_PROJECT_FILES, r#"{"path_prefix":"src"}"#)
                .is_empty()
        );
        assert!(
            read_paths_from_arguments(tools::SEARCH_PROJECT, r#"{"query":"contact"}"#).is_empty()
        );
    }

    #[test]
    fn the_failing_path_is_taken_from_the_validation_message() {
        let error = "no_match: index.html: patch block 1 search text was not found in the file.";
        assert_eq!(patch_path_from_error(error).as_deref(), Some("index.html"));
    }

    /// A message that is not `{path}: {reason}` must yield nothing rather than
    /// a guess, or the hint would name a file the model never mentioned.
    #[test]
    fn a_message_without_a_leading_path_yields_none() {
        assert_eq!(patch_path_from_error("no_match: patch has no blocks"), None);
    }

    #[test]
    fn a_miss_on_an_unread_file_says_to_read_it_first() {
        let error = "no_match: index.html: patch block 1 search text was not found in the file.";
        let output = tool_failure_output_with_reads(error, &HashSet::new());
        assert!(output.contains("has not read index.html"), "{output}");
        assert!(output.contains("read_project_files"), "{output}");
    }

    /// Once the file has been read the generic advice is the right advice:
    /// the search text was mistyped, not invented, and telling it to read
    /// again would send it round the same loop.
    #[test]
    fn a_miss_on_a_file_already_read_keeps_the_ordinary_hint() {
        let error = "no_match: index.html: patch block 1 search text was not found in the file.";
        let mut read = HashSet::new();
        read.insert("index.html".to_owned());
        let output = tool_failure_output_with_reads(error, &read);
        assert!(!output.contains("has not read"), "{output}");
        assert!(output.contains("Copy the search text exactly"), "{output}");
    }

    #[test]
    fn other_failures_are_untouched_by_the_read_check() {
        let error = "no_effect: the new content for index.html is identical";
        let output = tool_failure_output_with_reads(error, &HashSet::new());
        assert!(output.contains("no_effect"), "{output}");
        assert!(!output.contains("has not read"), "{output}");
    }
}
