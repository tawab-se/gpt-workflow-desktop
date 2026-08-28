//! Bounded stateless Responses loop. Each provider round is budget-checked,
//! metered, and followed only by audited read-only local tool execution.

use std::collections::HashSet;
use std::path::Path;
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
use crate::model::{ChatRequest, ModelError, Sink, ToolCall};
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
struct RoundSink<'a> {
    inner: &'a mut dyn Sink,
    round_text: String,
}

impl<'a> RoundSink<'a> {
    fn new(inner: &'a mut dyn Sink) -> Self {
        Self {
            inner,
            round_text: String::new(),
        }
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
    /// an invalid mixed round; nothing reaches the durable message.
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

impl Sink for RoundSink<'_> {
    fn on_delta(&mut self, text: &str) {
        self.round_text.push_str(text);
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
    let db = app.state::<Db>();
    let provider = ResponsesProvider::new(ctx.provider);
    let mut round_sink = RoundSink::new(sink);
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
    let mut seen_local_calls = HashSet::new();
    let seen_revisions = tools::seed_revisions(req);
    let mut pending_limit: Option<AgentLimitKind> = None;

    for round in 1..=req.agent.max_rounds {
        if token.is_cancelled() {
            return Err(ModelError::Cancelled);
        }
        if local_calls > 0 && tool_tokens >= req.agent.max_tool_tokens {
            return finalize_responses(
                app,
                &db,
                &ctx,
                req,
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
            round_sink.commit();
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
            return Ok(AgentCompletion {
                outcome: AgentTurnOutcome::Proposed {
                    changeset_call: ToolCall {
                        call_id: change.call_id.clone(),
                        name: change.name.clone(),
                        arguments: change.arguments.clone(),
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
            let duplicate_key = format!("{}:{sanitized}", call.name);
            if !seen_local_calls.insert(duplicate_key) {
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
                    out.provider_output
                }
                Err(error) => {
                    db.with(|c| {
                        agent_tools::finish(
                            c,
                            audit_id,
                            "failed",
                            None,
                            Some(tool_error_code(&error)),
                            Some(&error),
                            duration,
                        )
                    })
                    .ok();
                    app.emit("agent:tool_completed",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":audit_id,"toolName":call.name,"status":"failed","durationMs":duration,"error":error})).ok();
                    tool_failure_output(&error)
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
    input: &[Value],
    kind: AgentLimitKind,
    citations: Vec<Citation>,
    round_sink: &mut RoundSink<'_>,
    token: &CancellationToken,
) -> Result<AgentCompletion, ModelError> {
    let deterministic = || limit_error(kind.code(), &limit_message(kind));
    if token.is_cancelled() {
        return Err(ModelError::Cancelled);
    }
    audit_limit_reached(db, ctx, kind);
    let mut final_input = input.to_vec();
    final_input.push(json!({"role":"user","content":limit_data(kind).to_string()}));
    // Budget must pass before the finalization dispatch, like any other call.
    if enforce_budget(db, app, ctx, req, &final_input).is_err() {
        return Err(deterministic());
    }
    let provider = ResponsesProvider::new(ctx.provider);
    let request = ResponsesRequest {
        base_url: req.base_url.clone(),
        model: req.model.clone(),
        instructions: crate::model::prompt::finalization_system(),
        input: final_input,
        tools: Vec::new(),
        tool_choice: json!("none"),
        max_tool_calls: Some(0),
    };
    let started = Instant::now();
    let response = tokio::select! {
        biased;
        _ = token.cancelled() => return Err(ModelError::Cancelled),
        result = provider.stream(&request, round_sink) => result,
    };
    let completed = match response {
        Ok(completed) => completed,
        Err(_) => return Err(deterministic()),
    };
    // One usage event for the finalization call, like any provider call.
    let cost = record_usage(app, db, ctx, completed.usage).ok().flatten();
    audit_round_completed(db, ctx, 0, started, completed.usage, cost);
    let final_message = round_sink.take_final();
    Ok(AgentCompletion {
        outcome: AgentTurnOutcome::LimitReached {
            kind,
            final_message,
        },
        citations,
    })
}

/// A structured tool-failure result with a stable code and a short recovery
/// hint pointing at a different safe call when one could succeed (V3 Phase 4).
fn tool_failure_output(error: &str) -> String {
    let code = tool_error_code(error);
    json!({"error":{"code":code,"message":error,"hint":recovery_hint(code)}}).to_string()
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
        "run_not_found" => "Omit run_id to read the latest run, or check available runs.",
        "invalid_arguments" => "Re-read the tool's parameter schema and send corrected arguments.",
        "range_required" => "The file is large; request a bounded inclusive line range.",
        _ => "Try a different safe read-only call rather than repeating this one.",
    }
}

/// The user-facing message for a deterministic limit error when finalization
/// cannot run.
fn limit_message(kind: AgentLimitKind) -> String {
    format!(
        "Reached {} before a final answer, and a summary could not be generated.",
        kind.description()
    )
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
    let mut round_sink = RoundSink::new(sink);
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
    let mut seen_local_calls = HashSet::new();
    let seen_revisions = tools::seed_revisions(req);
    let mut pending_limit: Option<AgentLimitKind> = None;

    for round in 1..=req.agent.max_rounds {
        if token.is_cancelled() {
            return Err(ModelError::Cancelled);
        }
        if local_calls > 0 && tool_tokens >= req.agent.max_tool_tokens {
            return finalize_anthropic(
                app,
                &db,
                &ctx,
                req,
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
            round_sink.commit();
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
            return Ok(AgentCompletion {
                outcome: AgentTurnOutcome::Proposed {
                    changeset_call: change.clone(),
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
            let duplicate_key = format!("{}:{sanitized}", call.name);
            if !seen_local_calls.insert(duplicate_key) {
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
                    output.provider_output
                }
                Err(error) => {
                    db.with(|connection| {
                        agent_tools::finish(
                            connection,
                            audit_id,
                            "failed",
                            None,
                            Some(tool_error_code(&error)),
                            Some(&error),
                            duration,
                        )
                    })
                    .ok();
                    app.emit("agent:tool_completed",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":audit_id,"toolName":call.name,"status":"failed","durationMs":duration,"error":error})).ok();
                    tool_failure_output(&error)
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
    messages: &[Value],
    kind: AgentLimitKind,
    citations: Vec<Citation>,
    round_sink: &mut RoundSink<'_>,
    token: &CancellationToken,
) -> Result<AgentCompletion, ModelError> {
    let deterministic = || limit_error(kind.code(), &limit_message(kind));
    if token.is_cancelled() {
        return Err(ModelError::Cancelled);
    }
    audit_limit_reached(db, ctx, kind);
    let mut final_messages = messages.to_vec();
    final_messages.push(json!({"role":"user","content":limit_data(kind).to_string()}));
    if enforce_budget(db, app, ctx, req, &final_messages).is_err() {
        return Err(deterministic());
    }
    let provider = AnthropicProvider::new(ctx.provider);
    let request = AnthropicRequest {
        base_url: req.base_url.clone(),
        model: req.model.clone(),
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
        Err(_) => return Err(deterministic()),
    };
    let cost = record_usage(app, db, ctx, completed.usage).ok().flatten();
    audit_round_completed(db, ctx, 0, started, completed.usage, cost);
    let final_message = round_sink.take_final();
    Ok(AgentCompletion {
        outcome: AgentTurnOutcome::LimitReached {
            kind,
            final_message,
        },
        citations,
    })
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
    let Ok(mut value) = serde_json::from_str::<Value>(arguments) else {
        return "{}".into();
    };
    if name == tools::READ_PROJECT_FILES {
        if let Some(files) = value.get_mut("files").and_then(Value::as_array_mut) {
            for f in files {
                if let Some(o) = f.as_object_mut() {
                    o.retain(|k, _| matches!(k.as_str(), "path" | "start_line" | "end_line"));
                }
            }
        }
    }
    crate::secrets::redact(&value.to_string())
}

fn tool_error_code(error: &str) -> &'static str {
    if error.starts_with("discovery_unavailable:") {
        "discovery_unavailable"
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
    let stored = StoreUsage {
        prompt_tokens: u.prompt_tokens,
        completion_tokens: u.completion_tokens,
        cached_tokens: u.cached_tokens,
        reasoning_tokens: u.reasoning_tokens,
    };
    let prices = app.state::<crate::cost::PriceTable>();
    let cost = prices
        .price_for(ctx.model)
        .map(|p| crate::cost::cost_usd(&stored, &p));
    db.with_mut(|connection| {
        let transaction = connection.transaction()?;
        usage::record(
            &transaction,
            ctx.conversation_id,
            ctx.run_id,
            ctx.provider,
            ctx.model,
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
