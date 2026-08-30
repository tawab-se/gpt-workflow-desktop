//! Native Anthropic Messages API transport.

use std::collections::BTreeMap;
use std::time::Duration;

use base64::Engine;
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use serde_json::{json, Value};

use super::{ChatRequest, Completion, ModelError, Provider, Sink, ToolCall, ToolChoice, Usage};
use crate::secrets;
use crate::store::messages::Role;

const ANTHROPIC_VERSION: &str = "2023-06-01";
const MAX_RETRIES: u32 = 3;
const DEFAULT_MAX_TOKENS: i64 = 16_384;

pub struct AnthropicProvider {
    client: reqwest::Client,
    account: String,
}

impl AnthropicProvider {
    pub fn new(account: impl Into<String>) -> Self {
        Self {
            client: reqwest::Client::new(),
            account: account.into(),
        }
    }

    fn api_key(&self) -> Result<String, ModelError> {
        secrets::read_api_key(&self.account)
            .map_err(|e| ModelError::Provider(e.to_string()))?
            .ok_or(ModelError::MissingApiKey)
    }

    pub async fn stream_messages(
        &self,
        req: &AnthropicRequest,
        sink: &mut dyn Sink,
    ) -> Result<AnthropicCompletion, ModelError> {
        let key = self.api_key()?;
        let base = req.base_url.trim().trim_end_matches('/');
        if base.is_empty() {
            return Err(ModelError::InvalidBaseUrl("the base URL is empty".into()));
        }
        let url = format!("{base}/messages");
        let body = json!({
            "model": req.model,
            "max_tokens": req.max_tokens,
            "system": req.system,
            "messages": req.messages,
            "tools": req.tools,
            "tool_choice": req.tool_choice,
            "stream": true,
        });

        for attempt in 1..=MAX_RETRIES {
            let response = self
                .client
                .post(&url)
                .header("x-api-key", &key)
                .header("anthropic-version", ANTHROPIC_VERSION)
                .json(&body)
                .send()
                .await?;
            let status = response.status();
            if status.is_success() {
                return consume_stream(response, sink).await;
            }
            let text = response.text().await.unwrap_or_default();
            if (status.as_u16() == 429 || status.is_server_error()) && attempt < MAX_RETRIES {
                tokio::time::sleep(Duration::from_millis(500 * 2u64.pow(attempt - 1))).await;
                continue;
            }
            return Err(provider_error(status, &text));
        }
        Err(ModelError::Provider(
            "Anthropic request exhausted retries".into(),
        ))
    }
}

impl Provider for AnthropicProvider {
    async fn list_models(&self, base_url: &str) -> Result<Vec<String>, ModelError> {
        let key = self.api_key()?;
        let base = base_url.trim().trim_end_matches('/');
        if base.is_empty() {
            return Err(ModelError::InvalidBaseUrl("the base URL is empty".into()));
        }
        let response = self
            .client
            .get(format!("{base}/models"))
            .header("x-api-key", key)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            return Err(provider_error(
                status,
                &response.text().await.unwrap_or_default(),
            ));
        }
        let body: Value = response
            .json()
            .await
            .map_err(|e| ModelError::Parse(e.to_string()))?;
        let mut models = body
            .get("data")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| item.get("id").and_then(Value::as_str).map(str::to_owned))
            .collect::<Vec<_>>();
        models.sort();
        models.dedup();
        Ok(models)
    }

    async fn stream_chat(
        &self,
        req: &ChatRequest,
        sink: &mut dyn Sink,
    ) -> Result<Completion, ModelError> {
        let request = AnthropicRequest {
            base_url: req.base_url.clone(),
            model: req.model.clone(),
            system: req.system_prompt(),
            messages: initial_messages(req)?,
            tools: req.provider_tools().map(anthropic_tool).collect(),
            tool_choice: match &req.tool_choice {
                ToolChoice::Auto => json!({"type":"auto","disable_parallel_tool_use":false}),
                ToolChoice::Required(name) => {
                    json!({"type":"tool","name":name,"disable_parallel_tool_use":true})
                }
            },
            max_tokens: DEFAULT_MAX_TOKENS,
        };
        let completed = self.stream_messages(&request, sink).await?;
        Ok(Completion {
            usage: completed.usage,
            tool_calls: completed.tool_calls,
        })
    }
}

#[derive(Debug, Clone)]
pub struct AnthropicRequest {
    pub base_url: String,
    pub model: String,
    pub system: String,
    pub messages: Vec<Value>,
    pub tools: Vec<Value>,
    pub tool_choice: Value,
    pub max_tokens: i64,
}

#[derive(Debug, Clone, Default)]
pub struct AnthropicCompletion {
    pub output: Vec<Value>,
    pub tool_calls: Vec<ToolCall>,
    pub citations: Vec<crate::model::responses::Citation>,
    pub web_search_calls: usize,
    pub usage: Usage,
}

#[derive(Default)]
struct ToolBlock {
    id: String,
    name: String,
    input: String,
}

async fn consume_stream(
    response: reqwest::Response,
    sink: &mut dyn Sink,
) -> Result<AnthropicCompletion, ModelError> {
    let mut completed = AnthropicCompletion::default();
    let mut blocks: BTreeMap<i64, Value> = BTreeMap::new();
    let mut tool_blocks: BTreeMap<i64, ToolBlock> = BTreeMap::new();
    let mut stopped = false;
    let mut stream = response.bytes_stream().eventsource();

    while let Some(event) = stream.next().await {
        let event = event.map_err(|e| ModelError::Parse(e.to_string()))?;
        if event.data.trim().is_empty() {
            continue;
        }
        let value: Value = serde_json::from_str(&event.data)
            .map_err(|e| ModelError::Parse(format!("could not parse Anthropic SSE: {e}")))?;
        match value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
        {
            "message_start" => {
                let usage = value.pointer("/message/usage").unwrap_or(&Value::Null);
                completed.usage.prompt_tokens = usage
                    .get("input_tokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let cache_read = usage
                    .get("cache_read_input_tokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let cache_created = usage
                    .get("cache_creation_input_tokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                completed.usage.cached_tokens = cache_read + cache_created;
            }
            "content_block_start" => {
                let index = value.get("index").and_then(Value::as_i64).unwrap_or(0);
                let block = value.get("content_block").cloned().unwrap_or(Value::Null);
                match block
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                {
                    "tool_use" => {
                        let input = block
                            .get("input")
                            .filter(|value| {
                                !value.is_null()
                                    && value.as_object().is_none_or(|object| !object.is_empty())
                            })
                            .map(Value::to_string)
                            .unwrap_or_default();
                        tool_blocks.insert(
                            index,
                            ToolBlock {
                                id: block
                                    .get("id")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_owned(),
                                name: block
                                    .get("name")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_owned(),
                                input,
                            },
                        );
                    }
                    "server_tool_use" => {
                        if block.get("name").and_then(Value::as_str) == Some("web_search") {
                            completed.web_search_calls += 1;
                        }
                        blocks.insert(index, block);
                    }
                    _ => {
                        if let Some(text) = block.get("text").and_then(Value::as_str) {
                            if !text.is_empty() {
                                sink.on_delta(text);
                            }
                        }
                        blocks.insert(index, block);
                    }
                }
            }
            "content_block_delta" => {
                let index = value.get("index").and_then(Value::as_i64).unwrap_or(0);
                let delta = value.get("delta").unwrap_or(&Value::Null);
                match delta
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                {
                    "text_delta" => {
                        if let Some(text) = delta.get("text").and_then(Value::as_str) {
                            sink.on_delta(text);
                            if let Some(block) = blocks.get_mut(&index) {
                                let existing = block
                                    .get("text")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default();
                                block["text"] = Value::String(format!("{existing}{text}"));
                            }
                        }
                    }
                    "input_json_delta" => {
                        if let Some(partial) = delta.get("partial_json").and_then(Value::as_str) {
                            tool_blocks
                                .entry(index)
                                .or_default()
                                .input
                                .push_str(partial);
                        }
                    }
                    "citations_delta" => {
                        if let Some(citation) = parse_citation(delta.get("citation")) {
                            completed.citations.push(citation);
                        }
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let index = value.get("index").and_then(Value::as_i64).unwrap_or(0);
                if let Some(tool) = tool_blocks.remove(&index) {
                    let arguments = if tool.input.trim().is_empty() {
                        "{}".to_owned()
                    } else {
                        tool.input
                    };
                    completed.tool_calls.push(ToolCall {
                        call_id: tool.id.clone(),
                        name: tool.name.clone(),
                        arguments: arguments.clone(),
                    });
                    blocks.insert(
                        index,
                        json!({"type":"tool_use","id":tool.id,"name":tool.name,"input":serde_json::from_str::<Value>(&arguments).unwrap_or_else(|_| json!({}))}),
                    );
                }
            }
            "message_delta" => {
                completed.usage.completion_tokens = value
                    .pointer("/usage/output_tokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(completed.usage.completion_tokens);
            }
            "message_stop" => stopped = true,
            "error" => {
                let message = value
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("Anthropic stream failed");
                return Err(ModelError::Provider(super::bounded_error(message)));
            }
            _ => {}
        }
    }
    if !stopped {
        return Err(ModelError::IncompleteStream);
    }
    completed.output = blocks.into_values().collect();
    Ok(completed)
}

pub fn initial_messages(req: &ChatRequest) -> Result<Vec<Value>, ModelError> {
    let mut messages = Vec::new();
    for message in &req.history {
        let role = match message.role {
            Role::Assistant => "assistant",
            Role::System | Role::User | Role::ToolResult => "user",
        };
        messages.push(json!({"role":role,"content":message.content}));
    }
    // V3 Phase 3: project guidance and evidence become user turns placed
    // before the current user request, so untrusted repository content never
    // enters the `system` blocks and the current request stays distinct.
    for evidence in req.evidence_messages() {
        let content =
            crate::model::prompt::render_message_content(evidence).map_err(ModelError::Parse)?;
        messages.push(json!({"role": "user", "content": content}));
    }
    messages.push(user_message(req));
    Ok(messages)
}

/// The current user turn, as a plain string when there are no images, or as
/// an array of `{type: "text"}` / `{type: "image"}` blocks when there are —
/// the Anthropic Messages API vision format.
fn user_message(req: &ChatRequest) -> Value {
    if req.user_images.is_empty() {
        return json!({"role": "user", "content": req.user_message});
    }
    let mut blocks = vec![json!({"type": "text", "text": req.user_message})];
    for image in &req.user_images {
        blocks.push(json!({
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": image.mime_type,
                "data": base64::engine::general_purpose::STANDARD.encode(&image.data),
            },
        }));
    }
    json!({"role": "user", "content": blocks})
}

pub fn anthropic_tool(tool: &super::ToolSpec) -> Value {
    json!({
        "name": tool.name,
        "description": tool.description,
        "input_schema": tool.parameters,
        "strict": tool.strict,
    })
}

fn parse_citation(value: Option<&Value>) -> Option<crate::model::responses::Citation> {
    let value = value?;
    Some(crate::model::responses::Citation {
        start_index: value
            .get("start_char_index")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        end_index: value
            .get("end_char_index")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        title: value
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        url: value.get("url").and_then(Value::as_str)?.to_owned(),
    })
}

fn provider_error(status: reqwest::StatusCode, body: &str) -> ModelError {
    let message = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| {
            value
                .pointer("/error/message")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| {
            if body.trim().is_empty() {
                status.to_string()
            } else {
                body.to_owned()
            }
        });
    ModelError::Provider(super::bounded_error(message))
}
