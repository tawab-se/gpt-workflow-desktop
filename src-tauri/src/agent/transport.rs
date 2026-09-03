//! The three wire shapes an agent round can take, behind one interface.
//!
//! The loop in `orchestrator` is the same loop for every provider: budget the
//! round, stream it, decide whether it was terminal, run the tools it asked
//! for, append the results, go again. Only the *shape* of those messages
//! differs — Responses items, Anthropic content blocks, Chat Completions
//! messages — and that difference is what this module holds.
//!
//! It was previously held by writing the loop out three times. The copies
//! drifted: the Chat Completions one never learned the continuation nudge, the
//! finalization call, or the one-correction recovery the other two had, so a
//! user on that transport silently got a worse agent. One loop over this trait
//! is what stops that from happening again.

use base64::Engine;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Runtime};

use crate::model::anthropic::{
    anthropic_tool, initial_messages as anthropic_initial, AnthropicProvider, AnthropicRequest,
};
use crate::model::openai::{initial_messages as chat_initial, OpenAiProvider};
use crate::model::responses::{Citation, ResponsesProvider, ResponsesRequest};
use crate::model::{ChatRequest, ModelError, Provider, Sink, ToolCall, Usage};
use crate::store::messages::Role;

/// The output ceiling for a single Anthropic call. The Messages API requires
/// `max_tokens`; Responses and Chat Completions default it themselves.
const ANTHROPIC_MAX_TOKENS: i64 = 16_384;

/// What one provider round produced, in provider-neutral terms.
pub struct Round {
    /// The assistant turn in the provider's own wire shape, kept verbatim so
    /// it can be echoed back into the transcript for the next round. Empty for
    /// transports that do not return one (Chat Completions), where
    /// `append_assistant` reconstructs it.
    pub output: Vec<Value>,
    pub tool_calls: Vec<ToolCall>,
    pub citations: Vec<Citation>,
    pub web_search_calls: i64,
    pub usage: Usage,
}

/// One executed tool call's result, before it is rendered into a transcript.
pub struct ToolResult {
    pub call_id: String,
    pub output: String,
}

/// What one round asks the provider for.
pub struct RoundSpec<'a> {
    /// Which round this is, counting from one.
    pub round: i64,
    pub base_url: &'a str,
    pub model: &'a str,
    pub system: &'a str,
    pub transcript: &'a [Value],
    pub tools: Vec<Value>,
    /// Remaining hosted web-search calls; zero means the tool is not offered.
    pub web_budget: i64,
    pub cache_key: &'a str,
}

/// What the single finalization call asks for: prose over an already-decided
/// outcome, with no tools at all.
pub struct FinalSpec<'a> {
    pub base_url: &'a str,
    pub model: &'a str,
    pub system: &'a str,
    pub transcript: &'a [Value],
    pub cache_key: &'a str,
}

/// A tool result the loop dropped to make room in the context window.
pub struct Pruned {
    /// The call whose result was dropped, so the loop can let the model ask
    /// for it again — a pruned result that still counted as "already ran"
    /// would be unrecoverable.
    pub call_id: String,
    /// Characters reclaimed, for the audit line.
    pub reclaimed: usize,
}

/// What a dropped tool result is replaced with. It has to say enough that the
/// model understands the information is gone rather than empty, and short
/// enough that pruning actually reclaims the room.
pub fn pruned_placeholder() -> String {
    json!({"error":{
        "code":"result_pruned",
        "message":"This result was dropped to make room in the model's context window. Call the tool again if you still need it.",
        "retryable":true,
    }})
    .to_string()
}

#[allow(async_fn_in_trait)]
pub trait Transport {
    /// Whether hosted web search can be offered here.
    fn supports_web_search(&self) -> bool;

    /// Anything worth telling the user once, before the first round.
    fn on_turn_start(&self, _req: &ChatRequest) {}

    /// The transcript the loop starts from — history, evidence, and the
    /// current user request, already in this provider's shape.
    fn initial_transcript(&self, req: &ChatRequest) -> Result<Vec<Value>, ModelError>;

    /// The tool schemas for a round, hosted web search included when the
    /// transport supports it and `web_budget` is positive.
    fn tool_specs(&self, req: &ChatRequest, web_budget: i64) -> Vec<Value>;

    /// One provider round, streaming its prose into `sink`.
    async fn round(
        &self,
        req: &ChatRequest,
        spec: RoundSpec<'_>,
        sink: &mut dyn Sink,
    ) -> Result<Round, ModelError>;

    /// The finalization call: no tools, prose only.
    async fn finalize(&self, spec: FinalSpec<'_>, sink: &mut dyn Sink)
        -> Result<Usage, ModelError>;

    /// Append the assistant turn that just streamed. `prose` is the round's
    /// text, needed only by transports that do not return their own output.
    fn append_assistant(&self, transcript: &mut Vec<Value>, round: &Round, prose: &str);

    /// Append the results of that turn's tool calls.
    fn append_tool_results(&self, transcript: &mut Vec<Value>, results: Vec<ToolResult>);

    /// Append a plain instruction from the harness — the continuation nudge,
    /// the structured limit data.
    fn append_user_text(&self, transcript: &mut Vec<Value>, text: &str);

    /// Drop the payload of the oldest tool result that still carries one,
    /// leaving a placeholder in its place. `None` when there is nothing left
    /// to drop, which is how the loop knows pruning cannot save it.
    fn prune_oldest_tool_result(&self, transcript: &mut [Value]) -> Option<Pruned>;
}

// --- OpenAI Responses ----------------------------------------------------

pub struct ResponsesTransport {
    provider: ResponsesProvider,
}

impl ResponsesTransport {
    pub fn new(account: &str) -> Self {
        Self {
            provider: ResponsesProvider::new(account),
        }
    }
}

impl Transport for ResponsesTransport {
    fn supports_web_search(&self) -> bool {
        true
    }

    fn initial_transcript(&self, req: &ChatRequest) -> Result<Vec<Value>, ModelError> {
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
        // messages before the current user request; the stable instructions
        // stay in the Responses `instructions` field, and the request is last.
        for evidence in req.evidence_messages() {
            let content = crate::model::prompt::render_message_content(evidence)
                .map_err(ModelError::Parse)?;
            input.push(json!({"role": "user", "content": content}));
        }
        input.push(responses_user_input(req));
        Ok(input)
    }

    fn tool_specs(&self, req: &ChatRequest, web_budget: i64) -> Vec<Value> {
        let changeset = req
            .provider_tools()
            .find(|tool| tool.name == crate::changeset::schema::TOOL_NAME)
            .map(response_function)
            .unwrap_or_else(|| json!({}));
        let mut specs = req.agent_tools.response_specs(changeset);
        if req.agent_tools.web_search_enabled() && web_budget > 0 {
            specs.push(json!({"type":"web_search"}));
        }
        specs
    }

    async fn round(
        &self,
        _req: &ChatRequest,
        spec: RoundSpec<'_>,
        sink: &mut dyn Sink,
    ) -> Result<Round, ModelError> {
        let request = ResponsesRequest {
            base_url: spec.base_url.to_owned(),
            model: spec.model.to_owned(),
            instructions: spec.system.to_owned(),
            input: spec.transcript.to_vec(),
            tools: spec.tools,
            // Repair turns may be constructed as Required for the legacy
            // one-call transport. The agent must first be free to retrieve;
            // its prompt still requires propose_changeset as the terminal call.
            tool_choice: json!("auto"),
            max_tool_calls: (spec.web_budget > 0).then_some(spec.web_budget),
            cache_key: Some(spec.cache_key.to_owned()),
        };
        let completed = self.provider.stream(&request, sink).await?;
        Ok(Round {
            output: completed.output,
            tool_calls: completed
                .function_calls
                .into_iter()
                .map(|call| ToolCall {
                    call_id: call.call_id,
                    name: call.name,
                    arguments: call.arguments,
                })
                .collect(),
            citations: completed.citations,
            web_search_calls: completed.web_search_calls as i64,
            usage: completed.usage,
        })
    }

    async fn finalize(
        &self,
        spec: FinalSpec<'_>,
        sink: &mut dyn Sink,
    ) -> Result<Usage, ModelError> {
        let request = ResponsesRequest {
            base_url: spec.base_url.to_owned(),
            model: spec.model.to_owned(),
            instructions: spec.system.to_owned(),
            input: spec.transcript.to_vec(),
            tools: Vec::new(),
            tool_choice: json!("none"),
            max_tool_calls: Some(0),
            // The same conversation key: finalization shares the Core contract
            // with the loop it follows, so it should share the routing too.
            cache_key: Some(spec.cache_key.to_owned()),
        };
        Ok(self.provider.stream(&request, sink).await?.usage)
    }

    fn append_assistant(&self, transcript: &mut Vec<Value>, round: &Round, _prose: &str) {
        transcript.extend(round.output.iter().cloned());
    }

    fn append_tool_results(&self, transcript: &mut Vec<Value>, results: Vec<ToolResult>) {
        for result in results {
            transcript.push(json!({
                "type":"function_call_output",
                "call_id":result.call_id,
                "output":result.output,
            }));
        }
    }

    fn append_user_text(&self, transcript: &mut Vec<Value>, text: &str) {
        transcript.push(json!({
            "role":"user",
            "content":[{"type":"input_text","text":text}],
        }));
    }

    fn prune_oldest_tool_result(&self, transcript: &mut [Value]) -> Option<Pruned> {
        let placeholder = pruned_placeholder();
        for item in transcript.iter_mut() {
            if item.get("type").and_then(Value::as_str) != Some("function_call_output") {
                continue;
            }
            let call_id = item
                .get("call_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let current = item.get("output").and_then(Value::as_str).unwrap_or("");
            if current.len() <= placeholder.len() {
                continue;
            }
            let reclaimed = current.len() - placeholder.len();
            item["output"] = json!(placeholder);
            return Some(Pruned { call_id, reclaimed });
        }
        None
    }
}

// --- Anthropic Messages --------------------------------------------------

pub struct AnthropicTransport {
    provider: AnthropicProvider,
}

impl AnthropicTransport {
    pub fn new(account: &str) -> Self {
        Self {
            provider: AnthropicProvider::new(account),
        }
    }
}

impl Transport for AnthropicTransport {
    fn supports_web_search(&self) -> bool {
        true
    }

    fn initial_transcript(&self, req: &ChatRequest) -> Result<Vec<Value>, ModelError> {
        anthropic_initial(req)
    }

    fn tool_specs(&self, req: &ChatRequest, web_budget: i64) -> Vec<Value> {
        let changeset = req
            .provider_tools()
            .find(|tool| tool.name == crate::changeset::schema::TOOL_NAME)
            .map(anthropic_tool)
            .unwrap_or_else(|| json!({}));
        let mut specs = req
            .agent_tools
            .response_specs(response_function_from_value(&changeset));
        for tool in &mut specs {
            if tool.get("type").and_then(Value::as_str) == Some("function") {
                *tool = json!({
                    "name": tool.get("name"),
                    "description": tool.get("description"),
                    "input_schema": tool.get("parameters"),
                    "strict": tool.get("strict"),
                });
            }
        }
        if req.agent_tools.web_search_enabled() && web_budget > 0 {
            specs.push(json!({
                "type":"web_search_20260318",
                "name":"web_search",
                "max_uses":web_budget,
            }));
        }
        specs
    }

    async fn round(
        &self,
        _req: &ChatRequest,
        spec: RoundSpec<'_>,
        sink: &mut dyn Sink,
    ) -> Result<Round, ModelError> {
        let request = AnthropicRequest {
            base_url: spec.base_url.to_owned(),
            model: spec.model.to_owned(),
            system: spec.system.to_owned(),
            messages: spec.transcript.to_vec(),
            tools: spec.tools,
            // Parallel calls are allowed: a round that asks for four files at
            // once is one round instead of four, and the loop runs the
            // read-only ones concurrently.
            tool_choice: json!({"type":"auto","disable_parallel_tool_use":false}),
            max_tokens: ANTHROPIC_MAX_TOKENS,
        };
        let completed = self.provider.stream_messages(&request, sink).await?;
        Ok(Round {
            output: completed.output,
            tool_calls: completed.tool_calls,
            citations: completed.citations,
            web_search_calls: completed.web_search_calls as i64,
            usage: completed.usage,
        })
    }

    async fn finalize(
        &self,
        spec: FinalSpec<'_>,
        sink: &mut dyn Sink,
    ) -> Result<Usage, ModelError> {
        let request = AnthropicRequest {
            base_url: spec.base_url.to_owned(),
            model: spec.model.to_owned(),
            system: spec.system.to_owned(),
            messages: spec.transcript.to_vec(),
            tools: Vec::new(),
            tool_choice: json!({"type":"auto"}),
            max_tokens: ANTHROPIC_MAX_TOKENS,
        };
        Ok(self.provider.stream_messages(&request, sink).await?.usage)
    }

    fn append_assistant(&self, transcript: &mut Vec<Value>, round: &Round, _prose: &str) {
        transcript.push(json!({"role":"assistant","content":round.output}));
    }

    fn append_tool_results(&self, transcript: &mut Vec<Value>, results: Vec<ToolResult>) {
        if results.is_empty() {
            return;
        }
        // One user turn carrying every result: the Messages API pairs an
        // assistant turn with exactly one user turn, however many calls it made.
        let blocks = results
            .into_iter()
            .map(|result| {
                json!({
                    "type":"tool_result",
                    "tool_use_id":result.call_id,
                    "content":result.output,
                })
            })
            .collect::<Vec<_>>();
        transcript.push(json!({"role":"user","content":blocks}));
    }

    fn append_user_text(&self, transcript: &mut Vec<Value>, text: &str) {
        transcript.push(json!({"role":"user","content":text}));
    }

    fn prune_oldest_tool_result(&self, transcript: &mut [Value]) -> Option<Pruned> {
        let placeholder = pruned_placeholder();
        for message in transcript.iter_mut() {
            let Some(blocks) = message.get_mut("content").and_then(Value::as_array_mut) else {
                continue;
            };
            for block in blocks {
                if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                    continue;
                }
                let call_id = block
                    .get("tool_use_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let current = block.get("content").and_then(Value::as_str).unwrap_or("");
                if current.len() <= placeholder.len() {
                    continue;
                }
                let reclaimed = current.len() - placeholder.len();
                block["content"] = json!(placeholder);
                return Some(Pruned { call_id, reclaimed });
            }
        }
        None
    }
}

// --- OpenAI-compatible Chat Completions ----------------------------------

/// The conservative transport for custom OpenAI-compatible endpoints. Hosted
/// provider tools are not advertised here; local tools are, and they are
/// guarded and audited by the same executor as the other two.
pub struct ChatCompletionsTransport<R: Runtime> {
    provider: OpenAiProvider,
    app: AppHandle<R>,
    conversation_id: i64,
}

impl<R: Runtime> ChatCompletionsTransport<R> {
    pub fn new(app: &AppHandle<R>, account: &str, conversation_id: i64) -> Self {
        Self {
            provider: OpenAiProvider::new(account),
            app: app.clone(),
            conversation_id,
        }
    }

    fn notice(&self, message: &str) {
        self.app
            .emit(
                "agent:fallback",
                json!({"conversationId": self.conversation_id, "message": message}),
            )
            .ok();
    }
}

impl<R: Runtime> Transport for ChatCompletionsTransport<R> {
    fn supports_web_search(&self) -> bool {
        false
    }

    fn on_turn_start(&self, req: &ChatRequest) {
        if req.web_search_requested {
            self.notice(
                "Hosted web search is not available through Custom Chat Completions. Local project tools remain enabled; use OpenAI Responses or Anthropic for hosted search.",
            );
        }
    }

    fn initial_transcript(&self, req: &ChatRequest) -> Result<Vec<Value>, ModelError> {
        chat_initial(req)
    }

    fn tool_specs(&self, req: &ChatRequest, _web_budget: i64) -> Vec<Value> {
        let changeset = req
            .provider_tools()
            .find(|tool| tool.name == crate::changeset::schema::TOOL_NAME)
            .map(response_function)
            .unwrap_or_else(|| json!({}));
        req.agent_tools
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
            .collect()
    }

    async fn round(
        &self,
        req: &ChatRequest,
        spec: RoundSpec<'_>,
        sink: &mut dyn Sink,
    ) -> Result<Round, ModelError> {
        let completed = self
            .provider
            .stream_messages(
                spec.base_url,
                spec.model,
                spec.transcript,
                &spec.tools,
                json!("auto"),
                sink,
            )
            .await;
        let completed = match completed {
            Ok(completed) => completed,
            // A server that rejects function tools outright can still answer
            // the request; it just cannot explore the project first. Falling
            // back once, and saying so, beats failing the turn.
            Err(error) if spec.round == 1 && tools_unsupported(&error) => {
                self.notice(
                    "This custom provider rejected function tools. DevAssist is continuing once with proposal-only Chat Completions; project exploration tools are unavailable for this turn.",
                );
                self.provider.stream_chat(req, sink).await?
            }
            Err(error) => return Err(error),
        };
        Ok(Round {
            output: Vec::new(),
            tool_calls: completed.tool_calls,
            citations: Vec::new(),
            web_search_calls: 0,
            usage: completed.usage,
        })
    }

    async fn finalize(
        &self,
        spec: FinalSpec<'_>,
        sink: &mut dyn Sink,
    ) -> Result<Usage, ModelError> {
        let mut messages = Vec::with_capacity(spec.transcript.len() + 1);
        messages.push(json!({"role":"system","content":spec.system}));
        // The loop's own system message opens the transcript; the finalization
        // system prompt replaces it rather than arguing with it.
        messages.extend(
            spec.transcript
                .iter()
                .skip(usize::from(
                    spec.transcript
                        .first()
                        .and_then(|first| first.get("role"))
                        .and_then(Value::as_str)
                        == Some("system"),
                ))
                .cloned(),
        );
        let completed = self
            .provider
            .stream_messages(
                spec.base_url,
                spec.model,
                &messages,
                &[],
                json!("none"),
                sink,
            )
            .await?;
        Ok(completed.usage)
    }

    fn append_assistant(&self, transcript: &mut Vec<Value>, round: &Round, prose: &str) {
        if round.tool_calls.is_empty() {
            transcript.push(json!({"role":"assistant","content":prose}));
            return;
        }
        transcript.push(json!({
            "role":"assistant",
            "content": Value::Null,
            "tool_calls": round.tool_calls.iter().map(|call| json!({
                "id":call.call_id,
                "type":"function",
                "function":{"name":call.name,"arguments":call.arguments},
            })).collect::<Vec<_>>(),
        }));
    }

    fn append_tool_results(&self, transcript: &mut Vec<Value>, results: Vec<ToolResult>) {
        for result in results {
            transcript.push(json!({
                "role":"tool",
                "tool_call_id":result.call_id,
                "content":result.output,
            }));
        }
    }

    fn append_user_text(&self, transcript: &mut Vec<Value>, text: &str) {
        transcript.push(json!({"role":"user","content":text}));
    }

    fn prune_oldest_tool_result(&self, transcript: &mut [Value]) -> Option<Pruned> {
        let placeholder = pruned_placeholder();
        for message in transcript.iter_mut() {
            if message.get("role").and_then(Value::as_str) != Some("tool") {
                continue;
            }
            let call_id = message
                .get("tool_call_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let current = message.get("content").and_then(Value::as_str).unwrap_or("");
            if current.len() <= placeholder.len() {
                continue;
            }
            let reclaimed = current.len() - placeholder.len();
            message["content"] = json!(placeholder);
            return Some(Pruned { call_id, reclaimed });
        }
        None
    }
}

/// Whether a Chat Completions server is saying it does not do function tools.
fn tools_unsupported(error: &ModelError) -> bool {
    let text = error.to_string().to_ascii_lowercase();
    text.contains("tool")
        && (text.contains("unsupported")
            || text.contains("not support")
            || text.contains("unknown"))
        || text.contains("function calling") && text.contains("not")
        || text.contains("parallel_tool_calls")
}

/// The current user turn for the Responses API, as a plain string when there
/// are no images, or as `input_text` / `input_image` blocks when there are.
fn responses_user_input(req: &ChatRequest) -> Value {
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

pub fn response_function(tool: &crate::model::ToolSpec) -> Value {
    json!({"type":"function","name":tool.name,"description":tool.description,"parameters":tool.parameters,"strict":tool.strict})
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

#[cfg(test)]
mod tests {
    use super::*;

    fn round_with(calls: Vec<ToolCall>) -> Round {
        Round {
            output: Vec::new(),
            tool_calls: calls,
            citations: Vec::new(),
            web_search_calls: 0,
            usage: Usage::default(),
        }
    }

    fn call(id: &str) -> ToolCall {
        ToolCall {
            call_id: id.to_owned(),
            name: "read_project_files".to_owned(),
            arguments: "{}".to_owned(),
        }
    }

    fn results(ids: &[&str], body: &str) -> Vec<ToolResult> {
        ids.iter()
            .map(|id| ToolResult {
                call_id: (*id).to_owned(),
                output: body.to_owned(),
            })
            .collect()
    }

    /// The three transcripts differ in shape, but every one of them has to
    /// come back through pruning naming the call whose result it dropped —
    /// that name is what lets the loop make the call repeatable again.
    #[test]
    fn every_transport_prunes_its_oldest_result_and_names_the_call() {
        let body = "x".repeat(4_000);

        let responses = ResponsesTransport::new("openai");
        let mut transcript = Vec::new();
        responses.append_assistant(&mut transcript, &round_with(vec![call("a"), call("b")]), "");
        responses.append_tool_results(&mut transcript, results(&["a", "b"], &body));
        let pruned = responses
            .prune_oldest_tool_result(&mut transcript)
            .expect("a result to prune");
        assert_eq!(pruned.call_id, "a");
        assert!(pruned.reclaimed > 3_000);
        assert_eq!(
            responses
                .prune_oldest_tool_result(&mut transcript)
                .expect("the second result")
                .call_id,
            "b"
        );
        assert!(responses
            .prune_oldest_tool_result(&mut transcript)
            .is_none());

        let anthropic = AnthropicTransport::new("anthropic");
        let mut transcript = Vec::new();
        anthropic.append_assistant(&mut transcript, &round_with(vec![call("a")]), "");
        anthropic.append_tool_results(&mut transcript, results(&["a", "b"], &body));
        assert_eq!(
            anthropic
                .prune_oldest_tool_result(&mut transcript)
                .expect("a result to prune")
                .call_id,
            "a"
        );
        assert_eq!(
            anthropic
                .prune_oldest_tool_result(&mut transcript)
                .expect("the second result")
                .call_id,
            "b"
        );
        assert!(anthropic
            .prune_oldest_tool_result(&mut transcript)
            .is_none());
    }

    /// Anthropic pairs one assistant turn with exactly one user turn, however
    /// many calls it made; the other two carry one message per result.
    #[test]
    fn results_are_grouped_the_way_each_api_requires() {
        let anthropic = AnthropicTransport::new("anthropic");
        let mut transcript = Vec::new();
        anthropic.append_tool_results(&mut transcript, results(&["a", "b", "c"], "ok"));
        assert_eq!(transcript.len(), 1);
        assert_eq!(transcript[0]["content"].as_array().unwrap().len(), 3);

        let responses = ResponsesTransport::new("openai");
        let mut transcript = Vec::new();
        responses.append_tool_results(&mut transcript, results(&["a", "b", "c"], "ok"));
        assert_eq!(transcript.len(), 3);
    }

    /// Chat Completions returns no assistant output of its own, so a round
    /// that ended in prose has to be reconstructed from the streamed text —
    /// otherwise the continuation nudge would follow an empty assistant turn.
    #[test]
    fn a_chat_round_without_tool_calls_keeps_its_prose() {
        let app = crate::test_support::app();
        let chat = ChatCompletionsTransport::new(&app, "custom", 1);
        let mut transcript = Vec::new();
        chat.append_assistant(
            &mut transcript,
            &round_with(Vec::new()),
            "next I will read it",
        );
        assert_eq!(transcript[0]["role"], "assistant");
        assert_eq!(transcript[0]["content"], "next I will read it");

        let mut transcript = Vec::new();
        chat.append_assistant(&mut transcript, &round_with(vec![call("a")]), "ignored");
        assert_eq!(transcript[0]["tool_calls"][0]["id"], "a");
    }
}
