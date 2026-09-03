//! OpenAI Chat Completions, and anything that speaks the same API (Azure
//! OpenAI, OpenRouter, local servers) via a user-set base URL. Decision C1:
//! Chat Completions rather than the Responses API, because it is the surface
//! every "OpenAI-compatible" endpoint actually implements.

use base64::Engine;
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};

use super::retry;
use crate::model::{
    ChatRequest, Completion, ModelError, Provider, Sink, ToolCall, ToolChoice, Usage,
};
use crate::secrets;
use crate::store::messages::Role;

pub struct OpenAiProvider {
    client: reqwest::Client,
    /// Fixed validated keyring account (`openai` or `custom`).
    account: String,
}

impl OpenAiProvider {
    pub fn new(account: impl Into<String>) -> Self {
        Self {
            client: retry::client(),
            account: account.into(),
        }
    }

    fn api_key(&self) -> Result<String, ModelError> {
        secrets::read_api_key(&self.account)
            .map_err(|e| ModelError::Provider(e.to_string()))?
            .ok_or(ModelError::MissingApiKey)
    }

    /// One OpenAI-compatible Chat Completions tool-loop round. Values are
    /// built by the Agent layer because only it owns tool-result history.
    pub async fn stream_messages(
        &self,
        base_url: &str,
        model: &str,
        messages: &[serde_json::Value],
        tools: &[serde_json::Value],
        tool_choice: serde_json::Value,
        sink: &mut dyn Sink,
    ) -> Result<Completion, ModelError> {
        let key = self.api_key()?;
        let url = join_url(base_url, "chat/completions")?;
        let body = serde_json::json!({
            "model": model,
            "messages": messages,
            "stream": true,
            "stream_options": {"include_usage": true},
            "tools": tools,
            "tool_choice": tool_choice,
            // The round loop already dispatches, audits, and budgets a list of
            // calls, so one call per round was a self-imposed limit: scaffolding
            // ten files cost ten rounds and ran out before the proposal. Forced
            // tool choice stays serial, because the terminal call must be alone
            // in its round.
            "parallel_tool_calls": tool_choice == serde_json::json!("auto"),
        });
        // See `model::retry`: a provider declining gets a few quick attempts,
        // a network that is absent gets five minutes.
        let mut status_attempt = 0u32;
        let mut network_attempt = 0u32;
        let waiting_since = std::time::Instant::now();
        loop {
            let sent = self
                .client
                .post(&url)
                .bearer_auth(&key)
                .json(&body)
                .send()
                .await;
            let response = match sent {
                Ok(response) => response,
                Err(error) => {
                    if !retry::is_network_failure(&error)
                        || !retry::within_budget(waiting_since.elapsed())
                    {
                        return Err(error.into());
                    }
                    network_attempt += 1;
                    // Say why, and that it is still trying: "Thinking…" for
                    // five minutes describes the one thing that is not
                    // happening.
                    sink.on_status(&retry::network_status(
                        &error,
                        network_attempt,
                        waiting_since.elapsed(),
                    ));
                    tokio::time::sleep(retry::backoff(network_attempt)).await;
                    continue;
                }
            };
            let status = response.status();
            if status.is_success() {
                return consume_stream(response, sink).await;
            }
            let text = response.text().await.unwrap_or_default();
            status_attempt += 1;
            if (status.as_u16() == 429 || status.is_server_error())
                && status_attempt < retry::MAX_STATUS_RETRIES
            {
                tokio::time::sleep(retry::backoff(status_attempt)).await;
                continue;
            }
            return Err(provider_error(status, &text));
        }
    }
}

/// Initial OpenAI-compatible message list for the bounded Agent loop.
pub fn initial_messages(req: &ChatRequest) -> Result<Vec<serde_json::Value>, ModelError> {
    let evidence = req.evidence_messages();
    let mut messages = Vec::with_capacity(req.history.len() + evidence.len() + 2);
    messages.push(serde_json::json!({"role":"system","content":req.system_prompt()}));
    for message in &req.history {
        messages.push(
            serde_json::json!({"role":role_wire_name(message.role),"content":message.content}),
        );
    }
    for message in evidence {
        let content =
            crate::model::prompt::render_message_content(message).map_err(ModelError::Parse)?;
        messages.push(serde_json::json!({"role":"user","content":content}));
    }
    let current = user_message(req);
    messages
        .push(serde_json::to_value(current).map_err(|error| ModelError::Parse(error.to_string()))?);
    Ok(messages)
}

impl Provider for OpenAiProvider {
    async fn list_models(&self, base_url: &str) -> Result<Vec<String>, ModelError> {
        let key = self.api_key()?;
        let url = join_url(base_url, "models")?;

        let resp = self.client.get(&url).bearer_auth(&key).send().await?;

        if !resp.status().is_success() {
            return Err(provider_error(
                resp.status(),
                &resp.text().await.unwrap_or_default(),
            ));
        }

        let body: ModelsResponse = resp
            .json()
            .await
            .map_err(|e| ModelError::Parse(e.to_string()))?;

        let mut ids: Vec<String> = body.data.into_iter().map(|m| m.id).collect();
        ids.sort();
        Ok(ids)
    }

    async fn stream_chat(
        &self,
        req: &ChatRequest,
        sink: &mut dyn Sink,
    ) -> Result<Completion, ModelError> {
        let key = self.api_key()?;
        let url = join_url(&req.base_url, "chat/completions")?;
        let body = build_request_body(req)?;

        let mut status_attempt = 0u32;
        let mut network_attempt = 0u32;
        let waiting_since = std::time::Instant::now();
        loop {
            let sent = self
                .client
                .post(&url)
                .bearer_auth(&key)
                .json(&body)
                .send()
                .await;
            let resp = match sent {
                Ok(resp) => resp,
                Err(error) => {
                    if !retry::is_network_failure(&error)
                        || !retry::within_budget(waiting_since.elapsed())
                    {
                        return Err(error.into());
                    }
                    network_attempt += 1;
                    // Say why, and that it is still trying: "Thinking…" for
                    // five minutes describes the one thing that is not
                    // happening.
                    sink.on_status(&retry::network_status(
                        &error,
                        network_attempt,
                        waiting_since.elapsed(),
                    ));
                    tokio::time::sleep(retry::backoff(network_attempt)).await;
                    continue;
                }
            };

            let status = resp.status();
            if status.is_success() {
                return consume_stream(resp, sink).await;
            }

            let text = resp.text().await.unwrap_or_default();
            let retryable = status.as_u16() == 429 || status.is_server_error();
            status_attempt += 1;
            if retryable && status_attempt < retry::MAX_STATUS_RETRIES {
                tokio::time::sleep(retry::backoff(status_attempt)).await;
                continue;
            }
            return Err(provider_error(status, &text));
        }
    }
}

/// Reads the SSE stream, forwarding each content delta to `sink`,
/// accumulating tool-call argument deltas by index (they never reach the
/// sink — decision C1), and returning the usage object from the final chunk
/// (`stream_options.include_usage`).
async fn consume_stream(
    resp: reqwest::Response,
    sink: &mut dyn Sink,
) -> Result<Completion, ModelError> {
    let mut usage = Usage::default();
    let mut tool_calls: Vec<ToolCall> = Vec::new();
    let mut done = false;
    let mut stream = resp.bytes_stream().eventsource();

    while let Some(event) = stream.next().await {
        let event = event.map_err(|e| ModelError::Parse(e.to_string()))?;
        let data = event.data.trim();
        if data.is_empty() {
            continue;
        }
        if data == "[DONE]" {
            done = true;
            break;
        }

        let chunk: ChatCompletionChunk = serde_json::from_str(data)
            .map_err(|e| ModelError::Parse(format!("could not parse a streamed chunk: {e}")))?;

        if let Some(choice) = chunk.choices.first() {
            if let Some(text) = &choice.delta.content {
                if !text.is_empty() {
                    sink.on_delta(text);
                }
            }
            for delta in &choice.delta.tool_calls {
                let index = delta.index.unwrap_or(0);
                while tool_calls.len() <= index {
                    tool_calls.push(ToolCall {
                        call_id: String::new(),
                        name: String::new(),
                        arguments: String::new(),
                    });
                }
                let call = &mut tool_calls[index];
                if let Some(id) = &delta.id {
                    call.call_id.push_str(id);
                }
                if let Some(function) = &delta.function {
                    if let Some(name) = &function.name {
                        call.name.push_str(name);
                    }
                    if let Some(arguments) = &function.arguments {
                        call.arguments.push_str(arguments);
                    }
                }
            }
        }

        if let Some(u) = chunk.usage {
            usage = Usage {
                prompt_tokens: u.prompt_tokens,
                completion_tokens: u.completion_tokens,
                cached_tokens: u
                    .prompt_tokens_details
                    .and_then(|d| d.cached_tokens)
                    .unwrap_or(0),
                // OpenAI caches automatically and bills no write premium.
                cache_write_tokens: 0,
                reasoning_tokens: u
                    .completion_tokens_details
                    .and_then(|d| d.reasoning_tokens)
                    .unwrap_or(0),
            };
        }
    }

    if !done {
        return Err(ModelError::IncompleteStream);
    }
    Ok(Completion { usage, tool_calls })
}

fn build_request_body(req: &ChatRequest) -> Result<ChatCompletionRequest, ModelError> {
    let evidence = req.evidence_messages();
    let mut messages = Vec::with_capacity(req.history.len() + evidence.len() + 2);
    messages.push(text_message("system", req.system_prompt()));
    for m in &req.history {
        messages.push(text_message(role_wire_name(m.role), m.content.clone()));
    }
    // V3 Phase 3: project guidance and evidence are typed synthetic user
    // messages placed before the current user request, never merged into the
    // system message or into the user's own turn.
    for message in evidence {
        let content =
            crate::model::prompt::render_message_content(message).map_err(ModelError::Parse)?;
        messages.push(text_message("user", content));
    }
    messages.push(user_message(req));

    let tools: Vec<WireTool> = req
        .provider_tools()
        .map(|t| WireTool {
            kind: "function",
            function: WireFunction {
                name: t.name.clone(),
                description: t.description.clone(),
                parameters: t.parameters.clone(),
                strict: t.strict,
            },
        })
        .collect();
    let tool_choice = if tools.is_empty() {
        None
    } else {
        Some(match &req.tool_choice {
            ToolChoice::Auto => serde_json::json!("auto"),
            ToolChoice::Required(name) => serde_json::json!({
                "type": "function",
                "function": { "name": name }
            }),
        })
    };

    Ok(ChatCompletionRequest {
        model: req.model.clone(),
        messages,
        stream: true,
        stream_options: StreamOptions {
            include_usage: true,
        },
        tools,
        tool_choice,
    })
}

/// `tool_result` (Phase 5's repair feedback) has no Chat Completions role of
/// its own; it is sent as a `user` turn describing what happened, since
/// Phase 2 never produces one and this mapping only needs to not panic on a
/// row that predates Phase 5.
fn role_wire_name(role: Role) -> &'static str {
    match role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::ToolResult => "user",
    }
}

fn join_url(base: &str, path: &str) -> Result<String, ModelError> {
    let base = base.trim();
    if base.is_empty() {
        return Err(ModelError::InvalidBaseUrl("the base URL is empty".into()));
    }
    let base = base.trim_end_matches('/');
    Ok(format!("{base}/{path}"))
}

/// Surfaces the provider's own message verbatim (section 16), falling back to
/// the status line only when the body is empty.
fn provider_error(status: reqwest::StatusCode, body: &str) -> ModelError {
    let message = extract_error_message(body).unwrap_or_else(|| {
        if body.trim().is_empty() {
            status.to_string()
        } else {
            body.to_owned()
        }
    });
    if crate::model::is_context_overflow(status, body, &message) {
        return ModelError::ContextOverflow(crate::model::bounded_error(message));
    }
    ModelError::Provider(crate::model::bounded_error(message))
}

fn extract_error_message(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    value
        .get("error")?
        .get("message")?
        .as_str()
        .map(str::to_owned)
}

// --- wire types ----------------------------------------------------------

#[derive(Debug, Serialize)]
struct ChatCompletionRequest {
    model: String,
    messages: Vec<WireMessage>,
    stream: bool,
    stream_options: StreamOptions,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<WireTool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<serde_json::Value>,
}

#[derive(Debug, Serialize)]
struct WireMessage {
    role: &'static str,
    /// A plain string for every text-only turn; an array of content blocks
    /// only for the current user turn when it carries an image — Chat
    /// Completions accepts either shape for `content` interchangeably.
    content: serde_json::Value,
}

fn text_message(role: &'static str, content: String) -> WireMessage {
    WireMessage {
        role,
        content: serde_json::Value::String(content),
    }
}

/// The current user turn, as a plain string when there are no images, or as
/// an array of `{type: "text"}` / `{type: "image_url"}` blocks when there
/// are — the OpenAI Chat Completions vision format.
fn user_message(req: &ChatRequest) -> WireMessage {
    if req.user_images.is_empty() {
        return text_message("user", req.user_message.clone());
    }
    let mut blocks = vec![serde_json::json!({
        "type": "text",
        "text": req.user_message,
    })];
    for image in &req.user_images {
        blocks.push(serde_json::json!({
            "type": "image_url",
            "image_url": {
                "url": format!(
                    "data:{};base64,{}",
                    image.mime_type,
                    base64::engine::general_purpose::STANDARD.encode(&image.data),
                ),
            },
        }));
    }
    WireMessage {
        role: "user",
        content: serde_json::Value::Array(blocks),
    }
}

#[derive(Debug, Serialize)]
struct StreamOptions {
    include_usage: bool,
}

#[derive(Debug, Serialize)]
struct WireTool {
    #[serde(rename = "type")]
    kind: &'static str,
    function: WireFunction,
}

#[derive(Debug, Serialize)]
struct WireFunction {
    name: String,
    description: String,
    parameters: serde_json::Value,
    strict: bool,
}

#[derive(Debug, Deserialize)]
struct ChatCompletionChunk {
    choices: Vec<ChunkChoice>,
    #[serde(default)]
    usage: Option<WireUsage>,
}

#[derive(Debug, Deserialize)]
struct ChunkChoice {
    delta: ChunkDelta,
}

#[derive(Debug, Deserialize, Default)]
struct ChunkDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<ToolCallDelta>,
}

#[derive(Debug, Deserialize)]
struct ToolCallDelta {
    #[serde(default)]
    index: Option<usize>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<FunctionDelta>,
}

#[derive(Debug, Deserialize)]
struct FunctionDelta {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireUsage {
    prompt_tokens: i64,
    completion_tokens: i64,
    #[serde(default)]
    prompt_tokens_details: Option<PromptTokensDetails>,
    #[serde(default)]
    completion_tokens_details: Option<CompletionTokensDetails>,
}

#[derive(Debug, Deserialize)]
struct PromptTokensDetails {
    #[serde(default)]
    cached_tokens: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct CompletionTokensDetails {
    #[serde(default)]
    reasoning_tokens: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct ModelsResponse {
    data: Vec<ModelEntry>,
}

#[derive(Debug, Deserialize)]
struct ModelEntry {
    id: String,
}
