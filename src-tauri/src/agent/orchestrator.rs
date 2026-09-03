//! The bounded agent loop. Each provider round is budget-checked, metered, and
//! followed only by audited local tool execution.
//!
//! One loop serves every provider: the wire shapes live behind
//! `agent::transport`, so a fix to how a turn behaves lands on OpenAI
//! Responses, Anthropic Messages, and OpenAI-compatible Chat Completions at
//! once, rather than on whichever copy of the loop happened to be edited.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tokio_util::sync::CancellationToken;

use super::tools::{self, ToolExecution};
use super::transport::{
    self, response_function, AnthropicTransport, ChatCompletionsTransport, ResponsesTransport,
    Transport,
};
use super::{AgentLimitKind, AgentTurnOutcome};
use crate::model::responses::Citation;
use crate::model::{ChatRequest, ModelError, Sink, ToolCall};
use crate::store::agent_tools::{self, NewAgentToolCall};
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
struct RoundSink<'a, R: Runtime> {
    inner: &'a mut dyn Sink,
    round_text: String,
    app: AppHandle<R>,
    conversation_id: i64,
    message_id: i64,
    round: i64,
}

impl<'a, R: Runtime> RoundSink<'a, R> {
    fn new(inner: &'a mut dyn Sink, app: &AppHandle<R>, ctx: &AgentRunContext<'_>) -> Self {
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

impl<R: Runtime> Sink for RoundSink<'_, R> {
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
    let completion = limit_reached(proposal, root, kind, LimitProse::Describe, "", citations);
    match &completion.outcome {
        AgentTurnOutcome::LimitReached {
            changeset_call: Some(_),
            ..
        } => Ok(completion),
        // The kind stays on the error for the log; the sentence does not
        // name it, because an implementation detail suggests no next step.
        _ => Err(limit_error(kind.code(), &limit_message(false))),
    }
}
/// The turn, whatever the provider.
///
/// One loop, three wire shapes (`agent::transport`). Every provider gets the
/// same budget checks, the same audit trail, the same one-correction recovery,
/// the same continuation nudge, the same ceilings, and the same finalization
/// call — because there is only one place where any of that is written down.
pub async fn run<R: Runtime>(
    app: &AppHandle<R>,
    ctx: AgentRunContext<'_>,
    req: &ChatRequest,
    sink: &mut dyn Sink,
    token: &CancellationToken,
) -> Result<AgentCompletion, ModelError> {
    if ctx.provider == "anthropic" {
        let transport = AnthropicTransport::new(ctx.provider);
        return run_loop(app, ctx, req, sink, token, transport).await;
    }
    if req.provider_transport == "chat_completions" {
        let transport = ChatCompletionsTransport::new(app, ctx.provider, ctx.conversation_id);
        return run_loop(app, ctx, req, sink, token, transport).await;
    }
    let transport = ResponsesTransport::new(ctx.provider);
    run_loop(app, ctx, req, sink, token, transport).await
}

/// The turn, plus the promise that its work outlives its failures.
///
/// `rounds` does the work and may end in an error — a provider that went away,
/// a database that would not write, a Stop from the user. Any of those used to
/// discard everything the turn had built: the draft lives in a turn-local
/// workspace, so a 502 on round twelve threw away twelve rounds of retrieval
/// and a finished set of files the user had already paid for. Sealing here is
/// the same courtesy a runtime ceiling already got.
async fn run_loop<R: Runtime, T: Transport>(
    app: &AppHandle<R>,
    ctx: AgentRunContext<'_>,
    req: &ChatRequest,
    sink: &mut dyn Sink,
    token: &CancellationToken,
    transport: T,
) -> Result<AgentCompletion, ModelError> {
    let db = app.state::<Db>();
    let proposal = Mutex::new(super::proposal::ProposalWorkspace::default());
    let mut citations = Vec::new();
    let mut round_sink = RoundSink::new(sink, app, &ctx);
    transport.on_turn_start(req);

    let result = rounds(
        app,
        &db,
        &ctx,
        req,
        &transport,
        &mut round_sink,
        token,
        &proposal,
        &mut citations,
    )
    .await;

    let error = match result {
        Ok(completion) => return Ok(completion),
        Err(error) => error,
    };
    let changeset_call = seal_unsubmitted_draft(&proposal, ctx.root, "");
    if changeset_call.is_some() {
        audit_salvage(&db, &ctx, &error);
    }
    match (error, changeset_call) {
        // Stopping is the user's decision, but the files the turn had already
        // staged are still theirs to keep or discard.
        (ModelError::Cancelled, changeset_call) => Ok(AgentCompletion {
            outcome: AgentTurnOutcome::Cancelled { changeset_call },
            citations,
        }),
        (error, Some(changeset_call)) => Ok(AgentCompletion {
            outcome: AgentTurnOutcome::ProviderFailed {
                error,
                changeset_call: Some(changeset_call),
            },
            citations,
        }),
        // Nothing was staged, so there is nothing to save and the error is the
        // whole story.
        (error, None) => Err(error),
    }
}

/// The round loop itself. Every exit is either a finished turn or an error the
/// caller salvages against the draft.
#[allow(clippy::too_many_arguments)]
async fn rounds<R: Runtime, T: Transport>(
    app: &AppHandle<R>,
    db: &Db,
    ctx: &AgentRunContext<'_>,
    req: &ChatRequest,
    transport: &T,
    round_sink: &mut RoundSink<'_, R>,
    token: &CancellationToken,
    proposal: &Mutex<super::proposal::ProposalWorkspace>,
    citations: &mut Vec<Citation>,
) -> Result<AgentCompletion, ModelError> {
    let system_prompt = req.system_prompt();
    let cache = cache_key(ctx);
    let mut transcript = transport.initial_transcript(req)?;
    let mut local_calls = 0i64;
    let mut web_calls = 0i64;
    let mut tool_tokens = 0i64;
    let mut protocol_correction_used = false;
    let mut continuation_used = false;
    // The harness rehearses a sealed draft once, and offers one correction if
    // it fails. Spent whether the correction lands or not, so a model that
    // breaks the build twice does not loop on builds.
    let mut verification_correction_used = false;
    let mut seen_local_calls = HashSet::new();
    // Which files this turn has actually read, so a patch that misses on a
    // file never opened can be told so instead of being sent away with
    // generic advice.
    let mut files_read: HashSet<String> = HashSet::new();
    // Which duplicate key belongs to which call, so a result dropped by
    // pruning can be made repeatable again.
    let mut keys_by_call: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    let seen_revisions = tools::seed_revisions(req);
    let plan = Mutex::new(tools::TurnPlan::default());
    let verify_budget = Mutex::new(super::verify::VerifyBudget::default());
    // What the model can actually be sent before it refuses. `None` when the
    // price table does not know this model — an unknown window is never
    // guessed at, and the loop then relies on the provider's own refusal.
    let context_window = app
        .state::<crate::cost::PriceTable>()
        .context_window(ctx.model);

    for round in 1..=req.agent.max_rounds {
        round_sink.begin_round(round, req.agent.max_rounds);
        if token.is_cancelled() {
            return Err(ModelError::Cancelled);
        }
        if local_calls > 0 && tool_tokens >= req.agent.max_tool_tokens {
            return finalize(
                app,
                db,
                ctx,
                req,
                transport,
                proposal,
                &transcript,
                AgentLimitKind::ToolResultTokens,
                std::mem::take(citations),
                round_sink,
                token,
                &plan,
            )
            .await;
        }
        // Make room before asking rather than after being refused: a prompt
        // that has outgrown the window fails the same way every round, and the
        // failure costs a round trip to discover.
        prune_to_fit(
            app,
            db,
            ctx,
            transport,
            &mut transcript,
            &system_prompt,
            context_window,
            &mut seen_local_calls,
            &keys_by_call,
            round_sink,
        );
        enforce_budget(db, app, ctx, req, &transcript)?;
        let remaining_web = if transport.supports_web_search() {
            (req.agent.max_web_search_calls - web_calls).max(0)
        } else {
            0
        };
        app.emit(
            "agent:round",
            json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"round":round}),
        )
        .ok();
        let round_started = Instant::now();
        audit_round_started(db, ctx, round);

        // A context overflow is the one provider refusal the loop can answer
        // by itself: drop the oldest tool results and send the same round
        // again. Bounded, because a prompt that still does not fit once there
        // is nothing left to drop is not going to start fitting.
        let mut completed = None;
        for attempt in 0..=MAX_OVERFLOW_RETRIES {
            let spec = transport::RoundSpec {
                round,
                base_url: &req.base_url,
                model: &req.model,
                system: &system_prompt,
                transcript: &transcript,
                tools: transport.tool_specs(req, remaining_web),
                web_budget: remaining_web,
                cache_key: &cache,
            };
            let response = tokio::select! {
                biased;
                _ = token.cancelled() => return Err(ModelError::Cancelled),
                result = transport.round(req, spec, round_sink) => result,
            };
            match response {
                Ok(value) => {
                    completed = Some(value);
                    break;
                }
                Err(ModelError::ContextOverflow(detail)) if attempt < MAX_OVERFLOW_RETRIES => {
                    round_sink.discard();
                    let reclaimed = prune_once(
                        db,
                        ctx,
                        transport,
                        &mut transcript,
                        "provider refused the prompt as too long",
                        &mut seen_local_calls,
                        &keys_by_call,
                    );
                    if reclaimed.is_none() {
                        audit_round_failed(
                            db,
                            ctx,
                            round,
                            round_started,
                            &ModelError::ContextOverflow(detail.clone()),
                        );
                        return Err(ModelError::ContextOverflow(detail));
                    }
                    round_sink.on_status(
                        "The prompt outgrew the model's context window — dropping an earlier tool result and trying again.",
                    );
                    app.emit(
                        "agent:context_pruned",
                        json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,
                            "round":round,"reason":"provider_refused"}),
                    )
                    .ok();
                }
                Err(error) => {
                    audit_round_failed(db, ctx, round, round_started, &error);
                    return Err(error);
                }
            }
        }
        let Some(completed) = completed else {
            // Every attempt was an overflow and the last one had nothing left
            // to prune.
            let error = ModelError::ContextOverflow("the prompt does not fit".to_owned());
            audit_round_failed(db, ctx, round, round_started, &error);
            return Err(error);
        };

        let cost = match record_usage(app, db, ctx, completed.usage) {
            Ok(cost) => cost,
            Err(error) => {
                audit_round_failed(db, ctx, round, round_started, &error);
                return Err(error);
            }
        };
        audit_round_completed(db, ctx, round, round_started, completed.usage, cost);
        web_calls += completed.web_search_calls;
        if web_calls > req.agent.max_web_search_calls {
            round_sink.discard();
            return finalize(
                app,
                db,
                ctx,
                req,
                transport,
                proposal,
                &transcript,
                AgentLimitKind::WebSearch,
                std::mem::take(citations),
                round_sink,
                token,
                &plan,
            )
            .await;
        }
        citations.extend(completed.citations.iter().cloned());
        record_web_calls(app, db, ctx, round, &completed.output);

        if completed.tool_calls.is_empty() {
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
                audit_continuation(db, ctx, round);
                transport.append_assistant(&mut transcript, &completed, &prose);
                transport.append_user_text(&mut transcript, CONTINUE_NUDGE);
                continue;
            }
            round_sink.commit();
            // A draft built this turn and never submitted would otherwise be
            // discarded with the workspace, leaving prose that describes work
            // the user never gets to review.
            //
            // Unless it is known not to build. Sealing it here would walk the
            // proposal straight past the rehearsal that just refused it, and
            // hand the user a change that provably fails — with prose beside
            // it saying so.
            if known_to_fail(proposal, &verify_budget) {
                audit_withheld_draft(db, ctx, round);
            } else if let Some(changeset_call) = seal_unsubmitted_draft(proposal, ctx.root, &prose)
            {
                audit_auto_seal(db, ctx, round);
                return Ok(AgentCompletion {
                    outcome: AgentTurnOutcome::Proposed { changeset_call },
                    citations: std::mem::take(citations),
                });
            }
            return Ok(AgentCompletion {
                outcome: AgentTurnOutcome::Responded,
                citations: std::mem::take(citations),
            });
        }

        if let Some(change) = completed
            .tool_calls
            .iter()
            .find(|call| call.name == crate::changeset::schema::TOOL_NAME)
        {
            if completed.tool_calls.len() != 1 {
                if protocol_correction_used {
                    round_sink.discard();
                    return finalize(
                        app,
                        db,
                        ctx,
                        req,
                        transport,
                        proposal,
                        &transcript,
                        AgentLimitKind::RepeatedProtocolCorrection,
                        std::mem::take(citations),
                        round_sink,
                        token,
                        &plan,
                    )
                    .await;
                }
                // Invalid mixed round: its prose is not persisted.
                let prose = round_sink.round_text.clone();
                round_sink.discard();
                protocol_correction_used = true;
                audit_protocol_error(db, ctx, round, "mixed_terminal_call");
                transport.append_assistant(&mut transcript, &completed, &prose);
                transport.append_tool_results(
                    &mut transcript,
                    completed
                        .tool_calls
                        .iter()
                        .map(|call| transport::ToolResult {
                            call_id: call.call_id.clone(),
                            output: protocol_error(
                                "mixed_terminal_call",
                                "propose_changeset must be the only call in its terminal round",
                            ),
                        })
                        .collect(),
                );
                continue;
            }
            // Terminal proposal round: keep any concise prose it emitted.
            let prose = round_sink.round_text.clone();
            round_sink.commit();
            let arguments = match audit_terminal_proposal(
                app,
                db,
                ctx,
                ctx.root,
                proposal,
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
                    audit_protocol_error(db, ctx, round, "invalid_proposal_arguments");
                    transport.append_assistant(&mut transcript, &completed, &prose);
                    transport.append_tool_results(
                        &mut transcript,
                        vec![transport::ToolResult {
                            call_id: change.call_id.clone(),
                            output: tool_failure_output(&error.to_string()),
                        }],
                    );
                    continue;
                }
                Err(error) => return Err(error),
            };
            // The build runs before the proposal leaves the turn, not after it
            // reaches the user's disk. One rehearsal, one correction: a
            // proposal that does not compile goes back to the model with the
            // compiler's own words instead of into the review pane.
            if !verification_correction_used {
                if let Some(failure) = rehearse_before_sealing(
                    app,
                    db,
                    ctx,
                    req,
                    proposal,
                    &verify_budget,
                    round_sink,
                    token,
                )
                .await
                {
                    verification_correction_used = true;
                    audit_gate_failure(db, ctx, round);
                    transport.append_assistant(&mut transcript, &completed, &prose);
                    transport.append_tool_results(
                        &mut transcript,
                        vec![transport::ToolResult {
                            call_id: change.call_id.clone(),
                            output: failure,
                        }],
                    );
                    continue;
                }
            }
            return Ok(AgentCompletion {
                outcome: AgentTurnOutcome::Proposed {
                    changeset_call: ToolCall {
                        call_id: change.call_id.clone(),
                        name: change.name.clone(),
                        arguments,
                    },
                },
                citations: std::mem::take(citations),
            });
        }

        // Retrieval round: its narration is intermediate and never persisted.
        let prose = round_sink.round_text.clone();
        round_sink.discard();
        transport.append_assistant(&mut transcript, &completed, &prose);

        let execution = execute_round(
            app,
            db,
            ctx,
            req,
            RoundState {
                round,
                local_calls: &mut local_calls,
                tool_tokens: &mut tool_tokens,
                web_calls,
                seen_local_calls: &mut seen_local_calls,
                keys_by_call: &mut keys_by_call,
                files_read: &mut files_read,
                protocol_correction_used: &mut protocol_correction_used,
            },
            &ToolSites {
                proposal,
                plan: &plan,
                verify_budget: &verify_budget,
                seen_revisions: &seen_revisions,
            },
            completed.tool_calls,
            token,
        )
        .await?;
        transport.append_tool_results(&mut transcript, execution.results);
        // A ceiling reached inside the round: the results it did produce are
        // already in the transcript, so finalization can speak to them.
        if let Some(kind) = execution.limit {
            return finalize(
                app,
                db,
                ctx,
                req,
                transport,
                proposal,
                &transcript,
                kind,
                std::mem::take(citations),
                round_sink,
                token,
                &plan,
            )
            .await;
        }
    }
    finalize(
        app,
        db,
        ctx,
        req,
        transport,
        proposal,
        &transcript,
        AgentLimitKind::AgentRounds,
        std::mem::take(citations),
        round_sink,
        token,
        &plan,
    )
    .await
}

/// How many times one round may be pruned and re-sent after the provider says
/// the prompt is too long.
const MAX_OVERFLOW_RETRIES: usize = 3;

/// The share of a model's context window the loop will fill before it starts
/// dropping old tool results. The remainder is headroom for the round's own
/// completion and for the estimate being an estimate — it is chars/4, the same
/// stand-in used everywhere else, and it is not exact.
const CONTEXT_HEADROOM: f64 = 0.80;

/// The rough token size of what the next round would send.
fn estimated_prompt_tokens(transcript: &[Value], system: &str) -> i64 {
    let chars = system.len()
        + transcript
            .iter()
            .map(|item| item.to_string().len())
            .sum::<usize>();
    chars.div_ceil(4) as i64
}

/// Drop the oldest tool results until the prompt fits under the window again.
///
/// Only ever runs when the window is known. Nothing here is a guess about a
/// model the price table has never heard of: an unknown window prunes nothing,
/// and the provider's own refusal is what triggers pruning instead.
#[allow(clippy::too_many_arguments)]
fn prune_to_fit<R: Runtime, T: Transport>(
    app: &AppHandle<R>,
    db: &Db,
    ctx: &AgentRunContext<'_>,
    transport: &T,
    transcript: &mut [Value],
    system: &str,
    window: Option<i64>,
    seen_local_calls: &mut HashSet<String>,
    keys_by_call: &std::collections::HashMap<String, String>,
    round_sink: &mut RoundSink<'_, R>,
) {
    let Some(window) = window else {
        return;
    };
    let ceiling = (window as f64 * CONTEXT_HEADROOM) as i64;
    // Measured once. Each drop reports what it reclaimed, so the running
    // estimate is arithmetic rather than another pass over the whole
    // transcript — which, on the turn where this matters most, is the largest
    // thing in memory.
    let mut estimate = estimated_prompt_tokens(transcript, system);
    let mut dropped = 0usize;
    while estimate > ceiling {
        let Some(reclaimed) = prune_once(
            db,
            ctx,
            transport,
            transcript,
            "prompt approaching the model's context window",
            seen_local_calls,
            keys_by_call,
        ) else {
            break;
        };
        estimate -= (reclaimed / 4) as i64;
        dropped += 1;
    }
    if dropped > 0 {
        // Say it, rather than quietly shortening the conversation: a model
        // that suddenly cannot remember a file it read is confusing enough
        // without the reason being invisible.
        round_sink.on_status(&format!(
            "Making room in the model's context window — dropped {dropped} earlier tool {}.",
            if dropped == 1 { "result" } else { "results" }
        ));
        app.emit(
            "agent:context_pruned",
            json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,
                "dropped":dropped,"reason":"window"}),
        )
        .ok();
    }
}

/// Drop one tool result, and let the call that produced it be made again.
///
/// The second half matters as much as the first: results are deduplicated by
/// call, so a dropped result whose key stayed claimed would be information the
/// model can neither see nor ask for again.
fn prune_once<T: Transport>(
    db: &Db,
    ctx: &AgentRunContext<'_>,
    transport: &T,
    transcript: &mut [Value],
    reason: &str,
    seen_local_calls: &mut HashSet<String>,
    keys_by_call: &std::collections::HashMap<String, String>,
) -> Option<usize> {
    let pruned = transport.prune_oldest_tool_result(transcript)?;
    if let Some(key) = keys_by_call.get(&pruned.call_id) {
        seen_local_calls.remove(key);
    }
    crate::logging::audit(
        db,
        crate::store::logs::Level::Warn,
        "agent",
        "dropped a tool result to make room in the context window",
        Some(
            &json!({
                "conversationId": ctx.conversation_id,
                "messageId": ctx.message_id,
                "callId": pruned.call_id,
                "reclaimedChars": pruned.reclaimed,
                "reason": reason,
            })
            .to_string(),
        ),
    );
    Some(pruned.reclaimed)
}

/// The turn-scoped state one round of tool execution reads and advances.
struct RoundState<'a> {
    round: i64,
    local_calls: &'a mut i64,
    tool_tokens: &'a mut i64,
    web_calls: i64,
    seen_local_calls: &'a mut HashSet<String>,
    keys_by_call: &'a mut std::collections::HashMap<String, String>,
    files_read: &'a mut HashSet<String>,
    protocol_correction_used: &'a mut bool,
}

/// The turn-scoped workspaces the tools themselves write through.
struct ToolSites<'a> {
    proposal: &'a Mutex<super::proposal::ProposalWorkspace>,
    plan: &'a Mutex<tools::TurnPlan>,
    verify_budget: &'a Mutex<super::verify::VerifyBudget>,
    seen_revisions: &'a Mutex<HashSet<String>>,
}

/// What one round's tool calls produced.
struct Executed {
    results: Vec<transport::ToolResult>,
    limit: Option<AgentLimitKind>,
}

/// A call that passed its pre-flight checks and is ready to run.
struct Prepared {
    call: ToolCall,
    audit_id: i64,
    duplicate_key: String,
}

/// How many read-only calls may run at once.
///
/// A round that asks for four files gets four reads at once instead of four in
/// series, which is most of what a retrieval round spends its time on. Capped
/// low: these are local disk and one network fetch, and the point is to remove
/// the round trip, not to saturate the machine.
const MAX_PARALLEL_TOOLS: usize = 4;

/// Run one round's tool calls: read-only ones together, everything else in
/// order, on its own.
///
/// Ordering is preserved in every observable way — audit `call_index`, the
/// order results are appended, the order budgets are claimed — so a round that
/// happens to contain only serial tools behaves exactly as it did when every
/// round was serial.
#[allow(clippy::too_many_arguments)]
async fn execute_round<R: Runtime>(
    app: &AppHandle<R>,
    db: &Db,
    ctx: &AgentRunContext<'_>,
    req: &ChatRequest,
    state: RoundState<'_>,
    sites: &ToolSites<'_>,
    calls: Vec<ToolCall>,
    token: &CancellationToken,
) -> Result<Executed, ModelError> {
    // Keyed rather than pushed, because the round's calls are answered in
    // batches and the loop can stop partway through: every call the model made
    // still has to come back with something. An unanswered call is a protocol
    // error on the next request — Anthropic rejects an assistant turn whose
    // `tool_use` has no `tool_result` — and the request after a ceiling is the
    // finalization call, which is exactly when that must not happen.
    let mut answered: std::collections::HashMap<String, String> =
        std::collections::HashMap::with_capacity(calls.len());
    let mut limit = None;
    let mut index = 0usize;
    let mut call_index = 0i64;

    while index < calls.len() {
        // Consecutive read-only calls form one batch; anything that writes to
        // the draft, runs a command, or waits on the user stands alone.
        let mut end = index + 1;
        if tools::is_parallel_safe(&calls[index].name) {
            while end < calls.len()
                && tools::is_parallel_safe(&calls[end].name)
                && end - index < MAX_PARALLEL_TOOLS
            {
                end += 1;
            }
        }

        // Pre-flight, in order, so the audit trail and the budgets see the
        // calls in exactly the order the model made them.
        let mut prepared: Vec<Prepared> = Vec::new();
        for call in &calls[index..end] {
            call_index += 1;
            if !tools::is_local(&call.name) {
                if *state.protocol_correction_used {
                    return Err(ModelError::Parse(format!(
                        "unsupported function call `{}` repeated after correction",
                        call.name
                    )));
                }
                *state.protocol_correction_used = true;
                audit_protocol_error(db, ctx, state.round, "unsupported_tool");
                answered.insert(
                    call.call_id.clone(),
                    protocol_error("unsupported_tool", tools::supported_names()),
                );
                continue;
            }
            *state.local_calls += 1;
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
                            round_index: state.round,
                            call_index,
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
            state
                .keys_by_call
                .insert(call.call_id.clone(), duplicate_key.clone());
            if state.seen_local_calls.contains(&duplicate_key) {
                blocked(
                    app,
                    db,
                    ctx,
                    audit_id,
                    &call.name,
                    "duplicate_tool_call",
                    "This unchanged tool call already ran in the current turn",
                );
                answered.insert(
                    call.call_id.clone(),
                    protocol_error(
                        "duplicate_tool_call",
                        "The identical result is already available earlier in this turn",
                    ),
                );
                continue;
            }
            if *state.local_calls > req.agent.max_local_tool_calls {
                blocked(
                    app,
                    db,
                    ctx,
                    audit_id,
                    &call.name,
                    "tool_call_limit",
                    "Local tool call limit reached",
                );
                limit = Some(AgentLimitKind::LocalToolCalls);
                break;
            }
            db.with(|connection| agent_tools::set_running(connection, audit_id))
                .map_err(|error| ModelError::Persistence(error.to_string()))?;
            app.emit("agent:tool_started",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":audit_id,"toolName":call.name})).ok();
            prepared.push(Prepared {
                call: call.clone(),
                audit_id,
                duplicate_key,
            });
        }

        // Each call in a batch gets an equal share of what is left of the
        // token budget, so running four at once cannot spend four times the
        // ceiling before anyone notices.
        let share = ((req.agent.max_tool_tokens - *state.tool_tokens).max(0)
            / prepared.len().max(1) as i64)
            .max(0);
        let started = Instant::now();
        let limits = BatchLimits {
            share,
            round: state.round,
            local_calls: *state.local_calls,
            web_calls: state.web_calls,
        };
        let cancelled = |duration: i64| {
            for item in &prepared {
                db.with(|connection| {
                    agent_tools::finish(
                        connection,
                        item.audit_id,
                        "cancelled",
                        None,
                        Some("cancelled"),
                        Some("Tool execution cancelled"),
                        duration,
                    )
                })
                .ok();
            }
        };
        let outcomes = if prepared.len() > 1 {
            // Genuinely at the same time, on threads of their own.
            //
            // Awaiting them together would not have done this: most of these
            // tools are synchronous file work inside an `async fn`, so joined
            // futures complete one after another on the first poll — and they
            // do it on the runtime's own worker, stalling every other task in
            // the app while a search walks five thousand files. Scoped threads
            // fix both halves, and they can borrow, which a spawned task
            // cannot.
            run_batch_in_parallel(app, db, ctx, req, sites, token, &prepared, limits)
        } else {
            // One call: nothing to overlap, and awaiting keeps Stop instant.
            let outcome = tokio::select! {
                biased;
                _ = token.cancelled() => {
                    cancelled(started.elapsed().as_millis().min(i64::MAX as u128) as i64);
                    return Err(ModelError::Cancelled);
                }
                outcome = async {
                    match prepared.first() {
                        Some(item) => Some(
                            executor_for(app, db, ctx, req, sites, token, item, limits)
                                .execute(&item.call.name, &item.call.arguments)
                                .await,
                        ),
                        None => None,
                    }
                } => outcome,
            };
            outcome.into_iter().collect::<Vec<_>>()
        };
        if token.is_cancelled() {
            cancelled(started.elapsed().as_millis().min(i64::MAX as u128) as i64);
            return Err(ModelError::Cancelled);
        }
        let duration = started.elapsed().as_millis().min(i64::MAX as u128) as i64;

        // Results are recorded in call order, whatever order they finished in.
        for (item, outcome) in prepared.iter().zip(outcomes) {
            let output = match outcome {
                Ok(value) => {
                    *state.tool_tokens += value.tokens;
                    let meta = value.result_meta.to_string();
                    db.with(|connection| {
                        agent_tools::finish(
                            connection,
                            item.audit_id,
                            "completed",
                            Some(&meta),
                            None,
                            None,
                            duration,
                        )
                    })
                    .ok();
                    app.emit("agent:tool_completed",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":item.audit_id,"toolName":item.call.name,"status":"completed","durationMs":duration,"resultMeta":value.result_meta})).ok();
                    state.files_read.extend(read_paths_from_arguments(
                        &item.call.name,
                        &item.call.arguments,
                    ));
                    state.seen_local_calls.insert(item.duplicate_key.clone());
                    // The result is kept even when it is the one that crossed
                    // the ceiling: it has already been produced and paid for,
                    // and the finalization round can use what it says.
                    if *state.tool_tokens > req.agent.max_tool_tokens {
                        limit = Some(AgentLimitKind::ToolResultTokens);
                    }
                    value.provider_output
                }
                Err(error) => {
                    let audit_error = audit_error_message(&error);
                    db.with(|connection| {
                        agent_tools::finish(
                            connection,
                            item.audit_id,
                            "failed",
                            None,
                            Some(tool_error_code(&error)),
                            Some(&audit_error),
                            duration,
                        )
                    })
                    .ok();
                    app.emit("agent:tool_completed",json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,"toolCallId":item.audit_id,"toolName":item.call.name,"status":"failed","durationMs":duration,"error":error})).ok();
                    // A failed call normally stays retryable, because most
                    // failures are worth a corrected second attempt.
                    // `no_effect` is the exception: the call was well formed
                    // and simply changed nothing, so re-sending these exact
                    // arguments can only fail the same way. Claim the key so
                    // the identical retry is refused as a duplicate and the
                    // model has to read the file or change its edit instead of
                    // burning rounds on a no-op.
                    if tool_error_code(&error) == "no_effect" {
                        state.seen_local_calls.insert(item.duplicate_key.clone());
                    }
                    tool_failure_output_with_reads(&error, state.files_read)
                }
            };
            answered.insert(item.call.call_id.clone(), output);
        }

        if limit.is_some() {
            break;
        }
        index = end;
    }

    // In the order the model made them, with a stated refusal for anything a
    // ceiling stopped the loop from reaching.
    let results = calls
        .iter()
        .map(|call| transport::ToolResult {
            call_id: call.call_id.clone(),
            output: answered.remove(&call.call_id).unwrap_or_else(|| {
                protocol_error(
                    "tool_call_limit",
                    "A runtime limit ended the turn before this call could run",
                )
            }),
        })
        .collect();
    Ok(Executed { results, limit })
}

/// Whether the draft as it stands has already failed a rehearsal.
fn known_to_fail(
    proposal: &Mutex<super::proposal::ProposalWorkspace>,
    verify_budget: &Mutex<super::verify::VerifyBudget>,
) -> bool {
    let Ok(guard) = proposal.lock() else {
        return false;
    };
    if !guard.is_active() {
        return false;
    }
    let revision = guard.revision().map(str::to_owned);
    drop(guard);
    verify_budget
        .lock()
        .ok()
        .and_then(|budget| budget.verdict_for(revision.as_deref()))
        == Some(false)
}

fn audit_withheld_draft(db: &Db, ctx: &AgentRunContext<'_>, round: i64) {
    crate::logging::audit(
        db,
        crate::store::logs::Level::Warn,
        "agent",
        "did not seal a draft that failed its rehearsal",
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

/// Rehearse the sealed draft, and describe the failure if there is one.
///
/// `None` means the proposal may go to the user: the build passed, or there was
/// nothing to rehearse with, or the model already rehearsed this exact draft
/// itself. `Some(result)` is the tool-shaped failure the model gets one chance
/// to fix.
///
/// This exists because the prompt asking the model to verify was advice, and
/// advice is taken variably. The pipeline was going to run this build anyway —
/// after applying to the user's tree, needing a checkpoint and a revert to
/// undo. Running it here costs the same build and risks nothing.
#[allow(clippy::too_many_arguments)]
async fn rehearse_before_sealing<R: Runtime>(
    app: &AppHandle<R>,
    db: &Db,
    ctx: &AgentRunContext<'_>,
    req: &ChatRequest,
    proposal: &Mutex<super::proposal::ProposalWorkspace>,
    verify_budget: &Mutex<super::verify::VerifyBudget>,
    round_sink: &mut RoundSink<'_, R>,
    token: &CancellationToken,
) -> Option<String> {
    if token.is_cancelled() {
        return None;
    }
    // Only a draft built with the edit tools can be rehearsed: an inline
    // changeset has no resolved contents until validation, and resolving it
    // here would be a second implementation of the validator.
    let revision = {
        let guard = proposal.lock().ok()?;
        if !guard.is_active() {
            return None;
        }
        guard.revision().map(str::to_owned)
    };
    let stage = super::verify::stage_to_rehearse(db, ctx.project_id)?;

    // What is already known about this exact draft. A model that rehearsed it
    // itself is not made to pay for a second build of the same thing — and if
    // that rehearsal failed, the answer is already in.
    match verify_budget.lock().ok()?.verdict_for(revision.as_deref()) {
        Some(true) => return None,
        Some(false) => return Some(known_failure(stage)),
        None => {}
    }
    // Never past the ceiling the user set.
    {
        let mut budget = verify_budget.lock().ok()?;
        if !budget.claim(req.agent.max_verify_calls) {
            return None;
        }
    }

    let draft = tools::draft_snapshot(proposal).ok()?;
    if draft.is_empty() {
        return None;
    }
    round_sink.on_status(&format!(
        "Running the project {} against the proposed change…",
        stage.as_str()
    ));
    let rehearsed = super::verify::rehearse(
        app,
        db,
        ctx.root,
        ctx.project_id,
        ctx.message_id,
        stage,
        &draft,
        std::time::Duration::from_secs(req.agent.verify_timeout_seconds.max(1) as u64),
        req.agent.max_excerpt_chars.max(0) as usize,
        token,
    )
    .await;
    let ran = match rehearsed {
        // A rehearsal that could not run is not a verdict on the draft. The
        // proposal goes to the user, as it did before any of this existed.
        Ok(super::verify::Verified::Unavailable(_)) | Err(_) => return None,
        Ok(super::verify::Verified::Ran(ran)) => ran,
    };
    audit_gate_result(db, ctx, stage, &ran);
    if let Ok(mut budget) = verify_budget.lock() {
        budget.last = Some(super::verify::Rehearsed {
            revision,
            passed: ran.passed,
        });
    }
    if ran.passed {
        return None;
    }
    // Shaped like any other tool failure, so the model reads it the way it
    // reads every other correctable result.
    Some(
        json!({"error":{
            "code": "verification_failed",
            "message": format!(
                "The project {} failed against this draft, so it was not proposed. Fix what the output reports and submit again. If the failure is not something this change can fix, say so instead of proposing.",
                stage.as_str()
            ),
            "stage": stage.as_str(),
            "exitCode": ran.exit_code,
            "timedOut": ran.timed_out,
            "excerpt": ran.excerpt,
            "retryable": true,
        }})
        .to_string(),
    )
}

/// The seal held on a verdict that is already in, without paying for the
/// build a second time.
fn known_failure(stage: crate::store::projects::Stage) -> String {
    json!({"error":{
        "code": "verification_failed",
        "message": format!(
            "The project {} already failed against this draft, so it was not proposed. Fix what that output reported and submit again, or say why this change cannot fix it.",
            stage.as_str()
        ),
        "stage": stage.as_str(),
        "retryable": true,
    }})
    .to_string()
}

/// The per-round ceilings a tool call is handed.
#[derive(Clone, Copy)]
struct BatchLimits {
    share: i64,
    round: i64,
    local_calls: i64,
    web_calls: i64,
}

/// One prepared call's executor, borrowing the turn's workspaces.
#[allow(clippy::too_many_arguments)]
fn executor_for<'a, R: Runtime>(
    app: &'a AppHandle<R>,
    db: &'a Db,
    ctx: &'a AgentRunContext<'a>,
    req: &'a ChatRequest,
    sites: &'a ToolSites<'a>,
    token: &'a CancellationToken,
    item: &'a Prepared,
    limits: BatchLimits,
) -> ToolExecution<'a, R> {
    ToolExecution {
        app,
        call_id: &item.call.call_id,
        cancellation: token,
        db,
        root: ctx.root,
        project_id: ctx.project_id,
        conversation_id: ctx.conversation_id,
        message_id: ctx.message_id,
        run_id: ctx.run_id,
        attempt: ctx.attempt,
        max_results: req.agent.max_search_results,
        max_files: req.agent.max_files_per_call,
        timeout_seconds: req.agent.timeout_seconds,
        remaining_tokens: limits.share,
        max_excerpt_chars: req.agent.max_excerpt_chars,
        rounds_remaining: req.agent.max_rounds - limits.round,
        local_calls_remaining: req.agent.max_local_tool_calls - limits.local_calls,
        web_calls_remaining: req.agent.max_web_search_calls - limits.web_calls,
        proposal: sites.proposal,
        plan: sites.plan,
        verify_budget: sites.verify_budget,
        max_verify_calls: req.agent.max_verify_calls,
        verify_timeout_seconds: req.agent.verify_timeout_seconds,
        seen_revisions: sites.seen_revisions,
    }
}

/// Run one batch of prepared calls at the same time, each on its own thread.
///
/// `std::thread::scope` is what makes this possible without restructuring the
/// executor: the threads borrow the turn's workspaces directly and are all
/// joined before the scope ends, so nothing needs to be `'static` or cloned.
///
/// Each thread drives its own current-thread runtime rather than borrowing the
/// caller's. A tool that reaches for a timer, a subprocess or the network then
/// finds a runtime that is actually being driven — the outer one is blocked
/// here waiting, and a borrowed handle to it would not be.
///
/// The whole scope is wrapped in `block_in_place`, so tokio moves this
/// worker's other tasks to a replacement thread while it waits. Taking the
/// tools off the worker on one side only to block it on the other would have
/// been no gain at all. `block_in_place` exists only on the multi-threaded
/// runtime, so under a current-thread one (the tests) the scope runs directly.
#[allow(clippy::too_many_arguments)]
fn run_batch_in_parallel<R: Runtime>(
    app: &AppHandle<R>,
    db: &Db,
    ctx: &AgentRunContext<'_>,
    req: &ChatRequest,
    sites: &ToolSites<'_>,
    token: &CancellationToken,
    prepared: &[Prepared],
    limits: BatchLimits,
) -> Vec<Result<tools::ToolOutput, String>> {
    let run = || {
        std::thread::scope(|scope| {
            let threads = prepared
                .iter()
                .map(|item| {
                    scope.spawn(move || {
                        let executor = executor_for(app, db, ctx, req, sites, token, item, limits);
                        let work = executor.execute(&item.call.name, &item.call.arguments);
                        match tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                        {
                            Ok(runtime) => runtime.block_on(work),
                            Err(error) => {
                                Err(format!("tool_failed: no runtime for this call: {error}"))
                            }
                        }
                    })
                })
                .collect::<Vec<_>>();
            threads
                .into_iter()
                .map(|thread| {
                    thread.join().unwrap_or_else(|_| {
                        Err("tool_panicked: the tool ended unexpectedly".to_owned())
                    })
                })
                .collect()
        })
    };
    match tokio::runtime::Handle::try_current().map(|handle| handle.runtime_flavor()) {
        Ok(tokio::runtime::RuntimeFlavor::MultiThread) => tokio::task::block_in_place(run),
        _ => run(),
    }
}

/// Record and announce a call the harness refused to run.
fn blocked<R: Runtime>(
    app: &AppHandle<R>,
    db: &Db,
    ctx: &AgentRunContext<'_>,
    audit_id: i64,
    tool: &str,
    code: &str,
    message: &str,
) {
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
    app.emit(
        "agent:tool_completed",
        json!({"conversationId":ctx.conversation_id,"messageId":ctx.message_id,
            "toolCallId":audit_id,"toolName":tool,"status":"blocked","durationMs":0}),
    )
    .ok();
}
/// The compact structured limit data included in the finalization request.
fn limit_data(kind: AgentLimitKind, plan: &Mutex<tools::TurnPlan>) -> Value {
    let mut data = json!({
        "type": "runtime_limit",
        "limit": kind.code(),
        "description": kind.description(),
        "note": "No further retrieval or tool calls can run. State established findings, the exact blocker, and the smallest next action.",
    });
    // The turn's own plan, if it declared one.
    //
    // Finalization is asked for "the smallest useful next action" at exactly
    // the moment the harness is holding a list of steps with statuses — the
    // model's own, written earlier in this turn — and used to throw it away and
    // ask the model to remember. What is left undone is a fact here, not a
    // recollection.
    if let Ok(plan) = plan.lock() {
        if !plan.steps.is_empty() {
            data["plan"] = json!({
                "explanation": plan.explanation,
                "steps": plan.steps,
                "note": "Your own plan for this turn. Say what remains from it, in its terms.",
            });
        }
    }
    data
}

/// At most one finalization provider call for the Responses loop when a safe
/// ceiling is reached (V3 Phase 4). It exposes no tools, includes the evidence
/// already in the conversation plus compact limit data, records usage, and
/// enforces budgets first. If it cannot run — cancellation, budget rejection,
/// missing credentials, or provider transport failure — it returns the
/// deterministic limit error naming the specific ceiling, never a generic
/// model failure./// At most one finalization provider call when a safe ceiling is reached (V3
/// Phase 4). It exposes no tools, includes the evidence already in the
/// conversation plus compact limit data, records usage, and enforces budgets
/// first. If it cannot run — cancellation, budget rejection, missing
/// credentials, or provider transport failure — it returns the deterministic
/// limit error naming the specific ceiling, never a generic model failure.
#[allow(clippy::too_many_arguments)]
async fn finalize<R: Runtime, T: Transport>(
    app: &AppHandle<R>,
    db: &Db,
    ctx: &AgentRunContext<'_>,
    req: &ChatRequest,
    transport: &T,
    proposal: &Mutex<super::proposal::ProposalWorkspace>,
    transcript: &[Value],
    kind: AgentLimitKind,
    citations: Vec<Citation>,
    round_sink: &mut RoundSink<'_, R>,
    token: &CancellationToken,
    plan: &Mutex<tools::TurnPlan>,
) -> Result<AgentCompletion, ModelError> {
    if token.is_cancelled() {
        return Err(ModelError::Cancelled);
    }
    audit_limit_reached(db, ctx, kind);
    let mut final_transcript = transcript.to_vec();
    transport.append_user_text(&mut final_transcript, &limit_data(kind, plan).to_string());
    // Budget must pass before the finalization dispatch, like any other call.
    if enforce_budget(db, app, ctx, req, &final_transcript).is_err() {
        return limit_fallback(proposal, ctx.root, kind, citations);
    }
    let spec = transport::FinalSpec {
        base_url: &req.base_url,
        // Finalization turns a structured ceiling into readable prose. It
        // decides nothing, so it runs on the utility model when one is set.
        model: &req.utility_model,
        system: &crate::model::prompt::finalization_system(),
        transcript: &final_transcript,
        cache_key: &cache_key(ctx),
    };
    let started = Instant::now();
    let response = tokio::select! {
        biased;
        _ = token.cancelled() => return Err(ModelError::Cancelled),
        result = transport.finalize(spec, round_sink) => result,
    };
    let usage = match response {
        Ok(usage) => usage,
        Err(_) => return limit_fallback(proposal, ctx.root, kind, citations),
    };
    // One usage event for the finalization call, like any provider call.
    // Finalization ran on the utility model, so the usage row names it.
    let cost = record_usage_for(app, db, ctx, &req.utility_model, usage)
        .ok()
        .flatten();
    audit_round_completed(db, ctx, 0, started, usage, cost);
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

/// What the harness's own rehearsal found.
fn audit_gate_result(
    db: &Db,
    ctx: &AgentRunContext<'_>,
    stage: crate::store::projects::Stage,
    ran: &super::verify::Ran,
) {
    crate::logging::audit(
        db,
        if ran.passed {
            crate::store::logs::Level::Info
        } else {
            crate::store::logs::Level::Warn
        },
        "agent",
        if ran.passed {
            "rehearsed the draft before proposing: passed"
        } else {
            "rehearsed the draft before proposing: failed"
        },
        Some(
            &json!({
                "conversationId": ctx.conversation_id,
                "messageId": ctx.message_id,
                "stage": stage.as_str(),
                "exitCode": ran.exit_code,
                "timedOut": ran.timed_out,
                "durationMs": ran.duration_ms,
            })
            .to_string(),
        ),
    );
}

fn audit_gate_failure(db: &Db, ctx: &AgentRunContext<'_>, round: i64) {
    crate::logging::audit(
        db,
        crate::store::logs::Level::Warn,
        "agent",
        "held back a proposal that failed its rehearsal",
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

/// Note in the audit trail that a failed turn's work was kept.
fn audit_salvage(db: &Db, ctx: &AgentRunContext<'_>, error: &ModelError) {
    crate::logging::audit(
        db,
        crate::store::logs::Level::Warn,
        "agent",
        "kept the draft a failed turn had already built",
        Some(
            &json!({
                "conversationId": ctx.conversation_id,
                "messageId": ctx.message_id,
                "cause": error.to_string(),
            })
            .to_string(),
        ),
    );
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
fn audit_terminal_proposal<R: Runtime>(
    app: &AppHandle<R>,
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

/// The routing key for this conversation's cached prefix.
///
/// Stable for the life of a conversation and distinct between conversations:
/// every round of every turn in one chat asks to be routed to the backend
/// holding its prefix, and two different chats never contend for one entry.
/// The project is included because a conversation id is only unique within it.
fn cache_key(ctx: &AgentRunContext<'_>) -> String {
    format!("p{}-c{}", ctx.project_id, ctx.conversation_id)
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

fn enforce_budget<R: Runtime>(
    db: &Db,
    app: &AppHandle<R>,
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

fn record_usage<R: Runtime>(
    app: &AppHandle<R>,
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
fn record_usage_for<R: Runtime>(
    app: &AppHandle<R>,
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
        ModelError::ContextOverflow(_) => "context_overflow",
    };
    crate::logging::audit(db, crate::store::logs::Level::Error, "chat", "agent model call failed",
        Some(&json!({"conversationId":ctx.conversation_id,"runId":ctx.run_id,"provider":ctx.provider,
            "model":ctx.model,"round":round,"durationMs":started.elapsed().as_millis(),"code":code,
            "usageAvailable":false}).to_string()));
}

fn record_web_calls<R: Runtime>(
    app: &AppHandle<R>,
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

/// The loop, driven end to end against a scripted provider.
///
/// Every fix to the agent loop used to be validated by running the app by
/// hand: the helpers were tested, the loop they served was not. These tests
/// script a provider's side of a turn and assert on what the loop did with it
/// — which is where the behaviour that matters actually lives.
#[cfg(test)]
mod loop_tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use serde_json::{json, Value};
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::agent::transport::{FinalSpec, Pruned, Round, RoundSpec, ToolResult, Transport};
    use crate::model::{ChatRequest, ModelError, Sink, ToolCall, Usage};
    use crate::test_support::{self, Scratch, TestApp, TextSink};

    /// One scripted provider turn.
    enum Scene {
        /// Prose and no tool calls: a terminal round.
        Prose(&'static str),
        /// A retrieval or terminal-proposal round.
        Calls(Vec<ToolCall>),
        /// The provider refusing.
        Fails(fn() -> ModelError),
        /// A terminal `propose_changeset`, sealed with whatever draft revision
        /// the edit tools last returned. The model reads that off its own
        /// results; a test cannot know it in advance, so the transport looks
        /// it up in the transcript it was just handed.
        Seal(&'static str),
    }

    /// A provider that says exactly what the test told it to say.
    struct Scripted {
        scenes: Mutex<VecDeque<Scene>>,
        /// What each round was sent, so a test can assert on the transcript
        /// the loop built rather than only on the outcome.
        sent: Mutex<Vec<Vec<Value>>>,
        finalized: Mutex<bool>,
    }

    impl Scripted {
        fn new(scenes: Vec<Scene>) -> Self {
            Self {
                scenes: Mutex::new(scenes.into()),
                sent: Mutex::new(Vec::new()),
                finalized: Mutex::new(false),
            }
        }

        fn rounds_used(&self) -> usize {
            self.sent.lock().unwrap().len()
        }

        fn last_sent(&self) -> Vec<Value> {
            self.sent
                .lock()
                .unwrap()
                .last()
                .cloned()
                .unwrap_or_default()
        }

        fn finalized(&self) -> bool {
            *self.finalized.lock().unwrap()
        }
    }

    /// The wire shape is the Responses one; which shape does not matter to the
    /// loop, which is the point of the trait.
    impl Transport for Scripted {
        fn supports_web_search(&self) -> bool {
            false
        }

        fn initial_transcript(&self, req: &ChatRequest) -> Result<Vec<Value>, ModelError> {
            Ok(vec![json!({"role":"user","content":req.user_message})])
        }

        fn tool_specs(&self, _req: &ChatRequest, _web_budget: i64) -> Vec<Value> {
            Vec::new()
        }

        async fn round(
            &self,
            _req: &ChatRequest,
            spec: RoundSpec<'_>,
            sink: &mut dyn Sink,
        ) -> Result<Round, ModelError> {
            self.sent.lock().unwrap().push(spec.transcript.to_vec());
            let scene = self
                .scenes
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Scene::Prose("the script ran out"));
            match scene {
                Scene::Fails(make) => Err(make()),
                Scene::Seal(summary) => {
                    let revision = spec
                        .transcript
                        .iter()
                        .rev()
                        .filter_map(|item| item.get("output").and_then(Value::as_str))
                        .filter_map(|output| {
                            serde_json::from_str::<Value>(output)
                                .ok()?
                                .get("draftRevision")?
                                .as_str()
                                .map(str::to_owned)
                        })
                        .next()
                        .unwrap_or_default();
                    let sealed = call(
                        "seal",
                        "propose_changeset",
                        json!({"summary": summary, "draft_revision": revision, "edits": null}),
                    );
                    Ok(Round {
                        output: vec![json!({"type":"function_call","call_id":sealed.call_id,
                            "name":sealed.name,"arguments":sealed.arguments})],
                        tool_calls: vec![sealed],
                        citations: Vec::new(),
                        web_search_calls: 0,
                        usage: Usage::default(),
                    })
                }
                Scene::Prose(text) => {
                    sink.on_delta(text);
                    Ok(Round {
                        output: vec![json!({"role":"assistant","content":text})],
                        tool_calls: Vec::new(),
                        citations: Vec::new(),
                        web_search_calls: 0,
                        usage: Usage::default(),
                    })
                }
                Scene::Calls(calls) => Ok(Round {
                    output: calls
                        .iter()
                        .map(|call| {
                            json!({"type":"function_call","call_id":call.call_id,
                                "name":call.name,"arguments":call.arguments})
                        })
                        .collect(),
                    tool_calls: calls,
                    citations: Vec::new(),
                    web_search_calls: 0,
                    usage: Usage::default(),
                }),
            }
        }

        async fn finalize(
            &self,
            spec: FinalSpec<'_>,
            sink: &mut dyn Sink,
        ) -> Result<Usage, ModelError> {
            // Recorded like a round: what the finalization call is sent is
            // exactly the transcript the ceiling left behind.
            self.sent.lock().unwrap().push(spec.transcript.to_vec());
            *self.finalized.lock().unwrap() = true;
            sink.on_delta("I ran out of room; here is where it got to.");
            Ok(Usage::default())
        }

        fn append_assistant(&self, transcript: &mut Vec<Value>, round: &Round, _prose: &str) {
            transcript.extend(round.output.iter().cloned());
        }

        fn append_tool_results(&self, transcript: &mut Vec<Value>, results: Vec<ToolResult>) {
            for result in results {
                transcript.push(json!({"type":"function_call_output",
                    "call_id":result.call_id,"output":result.output}));
            }
        }

        fn append_user_text(&self, transcript: &mut Vec<Value>, text: &str) {
            transcript.push(json!({"role":"user","content":text}));
        }

        fn prune_oldest_tool_result(&self, transcript: &mut [Value]) -> Option<Pruned> {
            let placeholder = crate::agent::transport::pruned_placeholder();
            for item in transcript.iter_mut() {
                if item.get("type").and_then(Value::as_str) != Some("function_call_output") {
                    continue;
                }
                let current = item.get("output").and_then(Value::as_str).unwrap_or("");
                if current.len() <= placeholder.len() {
                    continue;
                }
                let call_id = item["call_id"].as_str().unwrap_or_default().to_owned();
                let reclaimed = current.len() - placeholder.len();
                item["output"] = json!(placeholder);
                return Some(Pruned { call_id, reclaimed });
            }
            None
        }
    }

    fn call(id: &str, name: &str, arguments: Value) -> ToolCall {
        ToolCall {
            call_id: id.to_owned(),
            name: name.to_owned(),
            arguments: arguments.to_string(),
        }
    }

    /// A read the fixture project can actually answer.
    fn read(id: &str, path: &str) -> ToolCall {
        call(
            id,
            "read_project_files",
            json!({"files":[{"path":path,"start_line":null,"end_line":null}]}),
        )
    }

    /// A fixture project, an app managing a real database, and a request.
    struct Fixture {
        app: TestApp,
        seeded: test_support::Seeded,
        request: ChatRequest,
        scratch: Scratch,
    }

    fn fixture(tag: &str, agent: crate::agent::AgentConfig) -> Fixture {
        fixture_with_window(tag, agent, None)
    }

    fn fixture_with_window(
        tag: &str,
        agent: crate::agent::AgentConfig,
        window: Option<i64>,
    ) -> Fixture {
        let scratch = Scratch::new(tag);
        scratch.write("index.html", "<h1>hello</h1>");
        scratch.write("about.html", "<h1>about</h1>");
        scratch.write("contact.html", "<h1>contact</h1>");
        // Big enough that dropping its result actually reclaims room; a
        // result smaller than the placeholder is not worth pruning.
        scratch.write("big.html", &"<p>filler</p>\n".repeat(400));
        // A rehearsal needs a repository for its ignore rules, and the
        // fixture is cheap enough to always be one.
        test_support::git_init(scratch.path());
        let app = test_support::app_with_window(&scratch, window);
        let seeded = test_support::seed(&app, scratch.path());
        let db = app.state::<Db>();
        let project = db
            .with(|conn| crate::store::projects::get(conn, seeded.project_id))
            .unwrap()
            .unwrap();
        let request = test_support::request(&project, agent);
        Fixture {
            app,
            seeded,
            request,
            scratch,
        }
    }

    async fn drive(
        fixture: &Fixture,
        transport: &Scripted,
        sink: &mut TextSink,
        token: &CancellationToken,
    ) -> Result<AgentCompletion, ModelError> {
        let ctx = AgentRunContext {
            provider: "openai",
            conversation_id: fixture.seeded.conversation_id,
            project_id: fixture.seeded.project_id,
            message_id: fixture.seeded.message_id,
            run_id: None,
            attempt: 1,
            root: fixture.scratch.path(),
            model: "test-model",
        };
        let db = fixture.app.state::<Db>();
        let proposal = Mutex::new(crate::agent::proposal::ProposalWorkspace::default());
        let mut citations = Vec::new();
        let mut round_sink = RoundSink::new(sink, &fixture.app, &ctx);
        let result = rounds(
            &fixture.app,
            &db,
            &ctx,
            &fixture.request,
            transport,
            &mut round_sink,
            token,
            &proposal,
            &mut citations,
        )
        .await;
        match result {
            Ok(completion) => Ok(completion),
            Err(ModelError::Cancelled) => Ok(AgentCompletion {
                outcome: AgentTurnOutcome::Cancelled {
                    changeset_call: seal_unsubmitted_draft(&proposal, ctx.root, ""),
                },
                citations,
            }),
            Err(error) => match seal_unsubmitted_draft(&proposal, ctx.root, "") {
                Some(changeset_call) => Ok(AgentCompletion {
                    outcome: AgentTurnOutcome::ProviderFailed {
                        error,
                        changeset_call: Some(changeset_call),
                    },
                    citations,
                }),
                None => Err(error),
            },
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    /// Retrieval narration is working-out, not the answer. Only the terminal
    /// round's prose is supposed to survive into the saved message.
    #[test]
    fn only_the_terminal_round_reaches_the_durable_message() {
        let fixture = fixture("terminal", test_support::agent_config());
        let transport = Scripted::new(vec![
            Scene::Calls(vec![read("c1", "index.html")]),
            Scene::Prose("The page says hello."),
        ]);
        let mut sink = TextSink::default();
        let completion = runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a completed turn");
        assert!(matches!(completion.outcome, AgentTurnOutcome::Responded));
        assert_eq!(sink.text, "The page says hello.");
        assert_eq!(transport.rounds_used(), 2);
    }

    /// A turn that signs off with "next I will…" has not finished: stopping
    /// there is what ends it. One nudge, then the work it promised.
    #[test]
    fn a_promise_of_more_work_buys_one_more_round() {
        let fixture = fixture("nudge", test_support::agent_config());
        let transport = Scripted::new(vec![
            Scene::Prose("Next, I will read the page."),
            Scene::Prose("Done: the page says hello."),
        ]);
        let mut sink = TextSink::default();
        runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a completed turn");
        assert_eq!(sink.text, "Done: the page says hello.");
        let nudge = transport
            .last_sent()
            .iter()
            .any(|item| item["content"].as_str() == Some(CONTINUE_NUDGE));
        assert!(nudge, "the second round should carry the nudge");
    }

    /// The nudge is spent once. A model that promises twice is not looping
    /// forever on the harness's dime.
    #[test]
    fn the_nudge_is_only_offered_once() {
        let fixture = fixture("nudge-once", test_support::agent_config());
        let transport = Scripted::new(vec![
            Scene::Prose("Next, I will read the page."),
            Scene::Prose("Let me read it now."),
        ]);
        let mut sink = TextSink::default();
        runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a completed turn");
        assert_eq!(sink.text, "Let me read it now.");
        assert_eq!(transport.rounds_used(), 2);
    }

    /// Running out of rounds is a ceiling, not a failure: the loop asks for one
    /// last message rather than handing back an empty one.
    #[test]
    fn a_round_ceiling_ends_in_a_finalization_call() {
        let mut agent = test_support::agent_config();
        agent.max_rounds = 2;
        let fixture = fixture("rounds", agent);
        let transport = Scripted::new(vec![
            Scene::Calls(vec![read("c1", "index.html")]),
            Scene::Calls(vec![read("c2", "about.html")]),
        ]);
        let mut sink = TextSink::default();
        let completion = runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a limit outcome");
        assert!(transport.finalized(), "finalization should have run");
        assert_eq!(transport.rounds_used(), 3, "two rounds, then finalization");
        match completion.outcome {
            AgentTurnOutcome::LimitReached { kind, .. } => {
                assert_eq!(kind, AgentLimitKind::AgentRounds);
            }
            other => panic!("expected a round ceiling, got {other:?}"),
        }
        assert!(sink.text.contains("I ran out of room"));
    }

    /// The local-call ceiling stops the turn at the call that crossed it, and
    /// still ends with a message rather than silence.
    #[test]
    fn the_local_call_ceiling_stops_the_turn() {
        let mut agent = test_support::agent_config();
        agent.max_local_tool_calls = 1;
        let fixture = fixture("calls", agent);
        let transport = Scripted::new(vec![Scene::Calls(vec![
            read("c1", "index.html"),
            read("c2", "about.html"),
        ])]);
        let mut sink = TextSink::default();
        let completion = runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a limit outcome");
        match completion.outcome {
            AgentTurnOutcome::LimitReached { kind, .. } => {
                assert_eq!(kind, AgentLimitKind::LocalToolCalls)
            }
            other => panic!("expected the local-call ceiling, got {other:?}"),
        }
    }

    /// The tool-token ceiling stops the turn, and the result that crossed it
    /// is still shown: it has been produced and paid for, and the finalization
    /// round can use what it says.
    #[test]
    fn the_tool_token_ceiling_stops_the_turn() {
        let mut agent = test_support::agent_config();
        agent.max_tool_tokens = 1;
        let fixture = fixture("tokens", agent);
        let listing = json!({"path_prefix":null,"query":null,"extensions":null,"max_results":null});
        let transport = Scripted::new(vec![
            Scene::Calls(vec![call("c1", "list_project_files", listing.clone())]),
            Scene::Calls(vec![call("c2", "list_project_files", listing)]),
        ]);
        let mut sink = TextSink::default();
        let completion = runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a limit outcome");
        match completion.outcome {
            AgentTurnOutcome::LimitReached { kind, .. } => {
                assert_eq!(kind, AgentLimitKind::ToolResultTokens)
            }
            other => panic!("expected the tool-token ceiling, got {other:?}"),
        }
        assert!(transport.finalized());
    }

    /// Every call the model made comes back with something, even the ones a
    /// ceiling stopped the loop from reaching. An assistant turn holding an
    /// unanswered call is a protocol error on the next request — and the next
    /// request, after a ceiling, is the finalization call.
    #[test]
    fn every_call_in_a_round_is_answered_even_at_a_ceiling() {
        let mut agent = test_support::agent_config();
        agent.max_local_tool_calls = 1;
        let fixture = fixture("answered", agent);
        let transport = Scripted::new(vec![Scene::Calls(vec![
            read("c1", "index.html"),
            read("c2", "about.html"),
            read("c3", "contact.html"),
        ])]);
        let mut sink = TextSink::default();
        runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a limit outcome");

        let sent = transport.last_sent();
        let answered = sent
            .iter()
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("function_call_output"))
            .filter_map(|item| item["call_id"].as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        assert_eq!(answered, vec!["c1", "c2", "c3"]);
    }

    /// The failure this whole change exists for: a provider that goes away
    /// mid-turn used to take the draft with it.
    #[test]
    fn a_provider_failure_keeps_the_draft_the_turn_had_built() {
        let fixture = fixture("salvage", test_support::agent_config());
        let transport = Scripted::new(vec![
            Scene::Calls(vec![call(
                "c1",
                "create_file",
                json!({"path":"new.html","content":"<h1>new</h1>"}),
            )]),
            Scene::Fails(|| ModelError::Provider("502 Bad Gateway".to_owned())),
        ]);
        let mut sink = TextSink::default();
        let completion = runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a salvaged failure, not a bare error");
        match completion.outcome {
            AgentTurnOutcome::ProviderFailed {
                changeset_call: Some(call),
                ..
            } => {
                assert!(call.arguments.contains("new.html"));
            }
            other => panic!("expected the draft to survive the failure, got {other:?}"),
        }
    }

    /// Stopping is the user's decision; the files already staged are still
    /// theirs to keep or discard.
    #[test]
    fn stopping_keeps_the_draft_too() {
        let fixture = fixture("stopped", test_support::agent_config());
        let transport = Scripted::new(vec![
            Scene::Calls(vec![call(
                "c1",
                "create_file",
                json!({"path":"new.html","content":"<h1>new</h1>"}),
            )]),
            Scene::Fails(|| ModelError::Cancelled),
        ]);
        let mut sink = TextSink::default();
        let completion = runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a cancelled outcome");
        assert!(matches!(
            completion.outcome,
            AgentTurnOutcome::Cancelled {
                changeset_call: Some(_)
            }
        ));
    }

    /// A failure with nothing staged has nothing to save, and stays the error
    /// it was.
    #[test]
    fn a_failure_with_no_draft_is_still_a_failure() {
        let fixture = fixture("bare-failure", test_support::agent_config());
        let transport = Scripted::new(vec![Scene::Fails(|| {
            ModelError::Provider("502 Bad Gateway".to_owned())
        })]);
        let mut sink = TextSink::default();
        let result = runtime().block_on(drive(
            &fixture,
            &transport,
            &mut sink,
            &CancellationToken::new(),
        ));
        assert!(matches!(result, Err(ModelError::Provider(_))));
    }

    /// The provider saying "your prompt is too long" is the one refusal the
    /// loop can answer by itself.
    #[test]
    fn a_context_overflow_is_pruned_and_retried() {
        let fixture = fixture("overflow", test_support::agent_config());
        let transport = Scripted::new(vec![
            Scene::Calls(vec![read("c1", "big.html")]),
            Scene::Fails(|| ModelError::ContextOverflow("prompt is too long".to_owned())),
            Scene::Prose("Recovered."),
        ]);
        let mut sink = TextSink::default();
        let completion = runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a recovered turn");
        assert!(matches!(completion.outcome, AgentTurnOutcome::Responded));
        assert_eq!(sink.text, "Recovered.");
        let retried = transport.last_sent();
        let pruned = retried.iter().any(|item| {
            item.get("output")
                .and_then(Value::as_str)
                .is_some_and(|output| output.contains("result_pruned"))
        });
        assert!(
            pruned,
            "the retry should carry a pruned result: {retried:?}"
        );
    }

    /// A prompt that has outgrown the window fails the same way every round,
    /// and the failure costs a round trip to discover. When the window is
    /// known, the loop makes room before asking.
    #[test]
    fn a_known_window_is_pruned_against_before_the_round() {
        let fixture = fixture_with_window("window", test_support::agent_config(), Some(2_000));
        let transport = Scripted::new(vec![
            Scene::Calls(vec![read("c1", "big.html")]),
            Scene::Prose("Fits now."),
        ]);
        let mut sink = TextSink::default();
        runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a completed turn");
        let second = transport.last_sent();
        let pruned = second.iter().any(|item| {
            item.get("output")
                .and_then(Value::as_str)
                .is_some_and(|output| output.contains("result_pruned"))
        });
        assert!(
            pruned,
            "the oversized result should have been dropped before the round: {second:?}"
        );
    }

    /// A model the price table has never heard of has no window to prune
    /// against, and nothing is guessed at: the transcript goes as it is.
    #[test]
    fn an_unknown_window_prunes_nothing() {
        let fixture = fixture("no-window", test_support::agent_config());
        let transport = Scripted::new(vec![
            Scene::Calls(vec![read("c1", "big.html")]),
            Scene::Prose("Sent whole."),
        ]);
        let mut sink = TextSink::default();
        runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a completed turn");
        let pruned = transport.last_sent().iter().any(|item| {
            item.get("output")
                .and_then(Value::as_str)
                .is_some_and(|output| output.contains("result_pruned"))
        });
        assert!(!pruned, "nothing should be dropped without a known window");
    }

    /// A dropped result has to be askable again: deduplication would otherwise
    /// leave the model unable to see it or to fetch it.
    #[test]
    fn a_pruned_result_can_be_asked_for_again() {
        let fixture = fixture_with_window("repruned", test_support::agent_config(), Some(2_000));
        let transport = Scripted::new(vec![
            Scene::Calls(vec![read("c1", "big.html")]),
            Scene::Calls(vec![read("c2", "big.html")]),
            Scene::Prose("Read it again."),
        ]);
        let mut sink = TextSink::default();
        runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a completed turn");
        let refused = transport.last_sent().iter().any(|item| {
            item.get("output")
                .and_then(Value::as_str)
                .is_some_and(|output| output.contains("duplicate_tool_call"))
        });
        assert!(
            !refused,
            "a call whose result was pruned must be repeatable"
        );
    }

    /// An overflow that pruning cannot fix is reported rather than retried
    /// forever.
    #[test]
    fn an_overflow_with_nothing_left_to_prune_is_reported() {
        let fixture = fixture("overflow-stuck", test_support::agent_config());
        let transport = Scripted::new(vec![Scene::Fails(|| {
            ModelError::ContextOverflow("prompt is too long".to_owned())
        })]);
        let mut sink = TextSink::default();
        let result = runtime().block_on(drive(
            &fixture,
            &transport,
            &mut sink,
            &CancellationToken::new(),
        ));
        assert!(matches!(result, Err(ModelError::ContextOverflow(_))));
        assert_eq!(transport.rounds_used(), 1, "nothing to prune, so no retry");
    }

    /// Reading three files in one round is one round of work, and the results
    /// come back in the order the model asked for them however they finished.
    #[test]
    fn independent_reads_run_together_and_come_back_in_order() {
        let fixture = fixture("parallel", test_support::agent_config());
        let transport = Scripted::new(vec![
            Scene::Calls(vec![
                read("c1", "index.html"),
                read("c2", "about.html"),
                read("c3", "contact.html"),
            ]),
            Scene::Prose("Read all three."),
        ]);
        let mut sink = TextSink::default();
        runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a completed turn");

        let sent = transport.last_sent();
        let ids = sent
            .iter()
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("function_call_output"))
            .filter_map(|item| item["call_id"].as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        assert_eq!(ids, vec!["c1", "c2", "c3"]);

        // The audit trail numbers them in the order the model made them, not
        // the order they happened to finish in.
        let db = fixture.app.state::<Db>();
        let rows = db
            .with(|conn| {
                crate::store::agent_tools::list_for_message(conn, fixture.seeded.message_id)
            })
            .expect("audit rows");
        let indexes = rows.iter().map(|row| row.call_index).collect::<Vec<_>>();
        assert_eq!(indexes, vec![1, 2, 3]);
        assert!(rows.iter().all(|row| row.status == "completed"));
    }

    /// A ceiling message should say what is left in the turn's own terms.
    ///
    /// The harness is holding the model's plan when the turn runs out of
    /// rounds, and used to ask it to remember instead of telling it.
    #[test]
    fn a_ceiling_hands_the_turn_its_own_plan_back() {
        let mut agent = test_support::agent_config();
        agent.max_rounds = 2;
        let fixture = fixture("plan-finalize", agent);
        let plan = json!({
            "explanation": "three files to add",
            "steps": [
                {"step":"add the route","status":"completed"},
                {"step":"add the page","status":"in_progress"},
                {"step":"wire the nav","status":"pending"},
            ],
        });
        let transport = Scripted::new(vec![
            Scene::Calls(vec![call("c1", "update_plan", plan)]),
            Scene::Calls(vec![read("c2", "index.html")]),
        ]);
        let mut sink = TextSink::default();
        runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a limit outcome");

        assert!(transport.finalized(), "finalization should have run");
        let sent = transport.last_sent();
        let carried = sent.iter().any(|item| {
            item.get("content")
                .and_then(Value::as_str)
                .is_some_and(|text| text.contains("wire the nav") && text.contains("in_progress"))
        });
        assert!(
            carried,
            "the finalization call should carry the unfinished plan: {sent:?}"
        );
    }

    /// The gate this exists for: a draft that does not build never reaches the
    /// review pane, and the model gets the compiler's own words to fix it.
    ///
    /// Unix only — the fixture's command runs through `sh`.
    #[cfg(unix)]
    #[test]
    fn a_draft_that_fails_the_build_is_sent_back_not_proposed() {
        let fixture = fixture("gate-fails", test_support::agent_config());
        test_support::set_command(
            &fixture.app,
            fixture.seeded.project_id,
            crate::store::projects::Stage::Build,
            "echo 'TS2304: cannot find name garbage' >&2; exit 2",
        );
        let transport = Scripted::new(vec![
            Scene::Calls(vec![call(
                "c1",
                "create_file",
                json!({"path":"new.ts","content":"export const a = garbage;"}),
            )]),
            Scene::Seal("add a file"),
            Scene::Prose("The build fails and I cannot fix it."),
        ]);
        let mut sink = TextSink::default();
        let completion = runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a completed turn");

        // The turn did not end at the proposal: it got a round to correct.
        assert_eq!(transport.rounds_used(), 3, "the seal should have been held");
        let sent = transport.last_sent();
        let told = sent.iter().any(|item| {
            item.get("output")
                .and_then(Value::as_str)
                .is_some_and(|output| {
                    output.contains("verification_failed") && output.contains("TS2304")
                })
        });
        assert!(told, "the model should see the build output: {sent:?}");
        // And having failed to fix it, the turn answers in prose rather than
        // proposing a change that does not compile.
        assert!(matches!(completion.outcome, AgentTurnOutcome::Responded));
    }

    /// A draft that builds is proposed immediately: the rehearsal costs one
    /// build and no extra round.
    #[cfg(unix)]
    #[test]
    fn a_draft_that_passes_the_build_is_proposed() {
        let fixture = fixture("gate-passes", test_support::agent_config());
        test_support::set_command(
            &fixture.app,
            fixture.seeded.project_id,
            crate::store::projects::Stage::Build,
            "test -f new.ts",
        );
        let transport = Scripted::new(vec![
            Scene::Calls(vec![call(
                "c1",
                "create_file",
                json!({"path":"new.ts","content":"export const a = 1;"}),
            )]),
            Scene::Seal("add a file"),
        ]);
        let mut sink = TextSink::default();
        let completion = runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a completed turn");
        assert!(matches!(
            completion.outcome,
            AgentTurnOutcome::Proposed { .. }
        ));
        assert_eq!(transport.rounds_used(), 2, "no correction round was needed");
    }

    /// Most projects have no build configured, and for them nothing changes.
    #[test]
    fn a_project_with_no_build_command_proposes_as_before() {
        let fixture = fixture("gate-absent", test_support::agent_config());
        let transport = Scripted::new(vec![
            Scene::Calls(vec![call(
                "c1",
                "create_file",
                json!({"path":"new.ts","content":"export const a = 1;"}),
            )]),
            Scene::Seal("add a file"),
        ]);
        let mut sink = TextSink::default();
        let completion = runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a completed turn");
        assert!(matches!(
            completion.outcome,
            AgentTurnOutcome::Proposed { .. }
        ));
        assert_eq!(transport.rounds_used(), 2);
    }

    /// A model that rehearsed the draft itself is not made to pay for a second
    /// build of the same thing — and if its own rehearsal failed, the verdict
    /// stands whoever ran it.
    #[cfg(unix)]
    #[test]
    fn a_draft_the_model_already_rehearsed_is_not_rehearsed_again() {
        let fixture = fixture("gate-once", test_support::agent_config());
        // The command counts its own runs somewhere the throwaway copy cannot
        // take with it.
        // No parentheses: this path goes into a shell command.
        let counter =
            std::env::temp_dir().join(format!("devloop-builds-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_file(&counter);
        test_support::set_command(
            &fixture.app,
            fixture.seeded.project_id,
            crate::store::projects::Stage::Build,
            // Counts its runs, and fails, so this covers both halves: the
            // build is not repeated, and the failed verdict holds the seal.
            &format!("echo ran >> {}; exit 1", counter.display()),
        );
        let transport = Scripted::new(vec![
            Scene::Calls(vec![call(
                "c1",
                "create_file",
                json!({"path":"new.ts","content":"export const a = 1;"}),
            )]),
            Scene::Calls(vec![call(
                "c2",
                "verify_proposal",
                json!({"stage":"build"}),
            )]),
            Scene::Seal("add a file"),
            Scene::Prose("The build fails for a reason this change cannot fix."),
        ]);
        let mut sink = TextSink::default();
        let completion = runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a completed turn");
        let runs = std::fs::read_to_string(&counter).unwrap_or_default();
        assert_eq!(
            runs.lines().count(),
            1,
            "the build should have run once, for the model's own call"
        );
        assert!(
            !matches!(completion.outcome, AgentTurnOutcome::Proposed { .. }),
            "a draft the model itself watched fail must not be proposed"
        );
        let _ = std::fs::remove_file(&counter);
    }

    /// Draft edits are not independent: two patches to one file only mean
    /// anything applied in the order they were written.
    #[test]
    fn draft_edits_stay_in_order() {
        let fixture = fixture("serial-edits", test_support::agent_config());
        let transport = Scripted::new(vec![
            Scene::Calls(vec![
                call(
                    "c1",
                    "create_file",
                    json!({"path":"new.html","content":"one"}),
                ),
                call(
                    "c2",
                    "replace_file",
                    json!({"path":"new.html","content":"two"}),
                ),
            ]),
            Scene::Prose("Wrote it."),
        ]);
        let mut sink = TextSink::default();
        let completion = runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a completed turn");
        match completion.outcome {
            AgentTurnOutcome::Proposed { changeset_call } => {
                assert!(changeset_call.arguments.contains("two"));
                assert!(!changeset_call.arguments.contains("\"one\""));
            }
            other => panic!("expected the sealed draft, got {other:?}"),
        }
    }

    /// The same call twice is refused, because its result is already in front
    /// of the model.
    #[test]
    fn an_unchanged_repeat_call_is_refused() {
        let fixture = fixture("duplicate", test_support::agent_config());
        let transport = Scripted::new(vec![
            Scene::Calls(vec![read("c1", "index.html")]),
            Scene::Calls(vec![read("c2", "index.html")]),
            Scene::Prose("Fine."),
        ]);
        let mut sink = TextSink::default();
        runtime()
            .block_on(drive(
                &fixture,
                &transport,
                &mut sink,
                &CancellationToken::new(),
            ))
            .expect("a completed turn");
        let refused = transport.last_sent().iter().any(|item| {
            item.get("output")
                .and_then(Value::as_str)
                .is_some_and(|output| output.contains("duplicate_tool_call"))
        });
        assert!(refused, "the repeat should have been refused");
    }

    /// A tool the harness does not have gets one correction, then the turn
    /// stops rather than looping on it.
    #[test]
    fn an_unknown_tool_is_corrected_once() {
        let fixture = fixture("unknown-tool", test_support::agent_config());
        let transport = Scripted::new(vec![
            Scene::Calls(vec![call("c1", "run_shell_command", json!({"cmd":"ls"}))]),
            Scene::Calls(vec![call("c2", "run_shell_command", json!({"cmd":"ls"}))]),
        ]);
        let mut sink = TextSink::default();
        let result = runtime().block_on(drive(
            &fixture,
            &transport,
            &mut sink,
            &CancellationToken::new(),
        ));
        assert!(matches!(result, Err(ModelError::Parse(_))));
    }
}
