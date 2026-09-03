//! Native Anthropic Messages API transport.

use std::collections::BTreeMap;

use base64::Engine;
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use serde_json::{json, Value};

use super::retry;
use super::{ChatRequest, Completion, ModelError, Provider, Sink, ToolCall, ToolChoice, Usage};
use crate::secrets;
use crate::store::messages::Role;

const ANTHROPIC_VERSION: &str = "2023-06-01";
const DEFAULT_MAX_TOKENS: i64 = 16_384;

pub struct AnthropicProvider {
    client: reqwest::Client,
    account: String,
}

impl AnthropicProvider {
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
            "system": cached_system(&req.system),
            "messages": cached_messages(&req.messages),
            "tools": cached_tools(&req.tools),
            "tool_choice": req.tool_choice,
            "stream": true,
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
                .header("x-api-key", &key)
                .header("anthropic-version", ANTHROPIC_VERSION)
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

/// Prompt-cache breakpoints.
///
/// The Messages API matches an exact byte prefix in `tools` -> `system` ->
/// `messages` order and allows at most four `cache_control` markers per
/// request. An agent turn re-sends the whole accumulated transcript on every
/// round, so without markers round 16 pays full input price for everything
/// rounds 1..15 produced. Two markers pin the static head (the tool schemas
/// and the system prompt) and two roll along the tail, which is what makes a
/// long turn affordable: each round reads the prefix the previous round wrote.
///
/// A write costs 1.25x base input and a read 0.1x, so a single-round turn
/// pays a small premium. Turns here run seven to sixteen rounds, which clears
/// the two-request break-even comfortably.
const MAX_ROLLING_BREAKPOINTS: usize = 2;

/// Content-block types a `cache_control` marker may sit on. `thinking` blocks
/// are not eligible, so a marker aimed at an assistant turn has to walk back
/// past them to the nearest block that is.
const CACHEABLE_BLOCKS: [&str; 5] = ["text", "image", "tool_use", "tool_result", "document"];

fn ephemeral() -> Value {
    // The default five-minute TTL, not `1h`: rounds start seconds apart, and
    // every read refreshes the timer, so the cheaper write premium is the
    // right one. A one-hour entry would double the write cost to buy a window
    // this loop never uses.
    json!({"type": "ephemeral"})
}

/// Renders the system prompt as a single cached text block. `tools` render
/// ahead of `system`, so this one marker covers both.
fn cached_system(system: &str) -> Value {
    if system.is_empty() {
        return json!([]);
    }
    json!([{"type": "text", "text": system, "cache_control": ephemeral()}])
}

/// Marks the last *client-defined* tool.
///
/// Server tools carry a `type` and are appended after the client tools, and
/// the web-search tool's `max_uses` counts down as the turn spends its search
/// budget. Marking the last untyped tool therefore leaves that volatile
/// definition outside the cached prefix: the large, stable schema block still
/// gets a read point even on a turn that searches the web.
fn cached_tools(tools: &[Value]) -> Vec<Value> {
    let mut out = tools.to_vec();
    if let Some(tool) = out
        .iter_mut()
        .rev()
        .find(|tool| tool.get("type").is_none())
        .and_then(Value::as_object_mut)
    {
        tool.insert("cache_control".into(), ephemeral());
    }
    out
}

/// Puts a rolling marker on each of the last two markable turns.
///
/// The older marker is the read point for the current request; the newer one
/// writes the round that was just appended. Keeping two means a retried or
/// rewritten final turn still leaves a valid read point behind it.
fn cached_messages(messages: &[Value]) -> Vec<Value> {
    let mut out = messages.to_vec();
    let mut marked = 0;
    for message in out.iter_mut().rev() {
        if marked == MAX_ROLLING_BREAKPOINTS {
            break;
        }
        if mark_last_block(message) {
            marked += 1;
        }
    }
    out
}

/// Marks the last cacheable content block of one message, promoting string
/// content to a text block so it can carry the marker. Returns whether a
/// marker was placed.
fn mark_last_block(message: &mut Value) -> bool {
    let Some(content) = message.get_mut("content") else {
        return false;
    };
    if let Some(text) = content.as_str() {
        if text.is_empty() {
            return false;
        }
        *content = json!([{"type": "text", "text": text, "cache_control": ephemeral()}]);
        return true;
    }
    let Some(blocks) = content.as_array_mut() else {
        return false;
    };
    for block in blocks.iter_mut().rev() {
        let is_cacheable = block
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|kind| CACHEABLE_BLOCKS.contains(&kind));
        if is_cacheable {
            if let Some(object) = block.as_object_mut() {
                object.insert("cache_control".into(), ephemeral());
                return true;
            }
        }
    }
    false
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
                let field =
                    |name: &str| usage.get(name).and_then(Value::as_i64).unwrap_or(0).max(0);
                // Anthropic reports `input_tokens` as the *uncached remainder*
                // only, so the prompt total has to be reassembled from all
                // three counters. The Cost layer's contract — shared with the
                // OpenAI transports — is that `prompt_tokens` is the whole
                // prompt and `cached_tokens` is a subset of it, so reads and
                // writes cannot both be folded into `cached_tokens`: only a
                // read earns the discounted rate, and a total that omitted the
                // cached tokens would under-report the turn by roughly the
                // cache hit rate and defeat the run budget guard.
                let cache_read = field("cache_read_input_tokens");
                let cache_written = field("cache_creation_input_tokens");
                completed.usage.prompt_tokens = field("input_tokens") + cache_read + cache_written;
                completed.usage.cached_tokens = cache_read;
                completed.usage.cache_write_tokens = cache_written;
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
    if super::is_context_overflow(status, body, &message) {
        return ModelError::ContextOverflow(super::bounded_error(message));
    }
    ModelError::Provider(super::bounded_error(message))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker_count(value: &Value) -> usize {
        match value {
            Value::Object(map) => {
                let here = usize::from(map.contains_key("cache_control"));
                here + map.values().map(marker_count).sum::<usize>()
            }
            Value::Array(items) => items.iter().map(marker_count).sum(),
            _ => 0,
        }
    }

    #[test]
    fn system_renders_as_one_cached_text_block() {
        let system = cached_system("core contract");
        assert_eq!(system[0]["type"], "text");
        assert_eq!(system[0]["text"], "core contract");
        assert_eq!(system[0]["cache_control"]["type"], "ephemeral");
        assert!(cached_system("").as_array().unwrap().is_empty());
    }

    #[test]
    fn tools_marker_lands_before_the_volatile_server_tool() {
        // `max_uses` counts down as the turn spends its search budget, so a
        // marker on the web-search tool would write an entry no later round
        // can read.
        let tools = vec![
            json!({"name":"read_project_files","input_schema":{}}),
            json!({"name":"create_file","input_schema":{}}),
            json!({"type":"web_search_20260318","name":"web_search","max_uses":3}),
        ];
        let cached = cached_tools(&tools);
        assert!(cached[0].get("cache_control").is_none());
        assert_eq!(cached[1]["cache_control"]["type"], "ephemeral");
        assert!(cached[2].get("cache_control").is_none());
    }

    #[test]
    fn rolling_markers_cover_the_last_two_turns_only() {
        let messages = vec![
            json!({"role":"user","content":"first"}),
            json!({"role":"assistant","content":[{"type":"text","text":"second"}]}),
            json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"a","content":"third"}]}),
        ];
        let cached = cached_messages(&messages);
        assert!(marker_count(&cached[0]) == 0, "oldest turn stays unmarked");
        assert_eq!(
            cached[1]["content"][0]["cache_control"]["type"],
            "ephemeral"
        );
        assert_eq!(
            cached[2]["content"][0]["cache_control"]["type"],
            "ephemeral"
        );
    }

    #[test]
    fn string_content_is_promoted_so_it_can_carry_a_marker() {
        let cached = cached_messages(&[json!({"role":"user","content":"continue"})]);
        assert_eq!(cached[0]["content"][0]["type"], "text");
        assert_eq!(cached[0]["content"][0]["text"], "continue");
        assert_eq!(
            cached[0]["content"][0]["cache_control"]["type"],
            "ephemeral"
        );
    }

    #[test]
    fn marker_walks_back_past_ineligible_thinking_blocks() {
        let messages = vec![json!({"role":"assistant","content":[
            {"type":"text","text":"plan"},
            {"type":"thinking","thinking":"..."}
        ]})];
        let cached = cached_messages(&messages);
        assert_eq!(
            cached[0]["content"][0]["cache_control"]["type"],
            "ephemeral"
        );
        assert!(cached[0]["content"][1].get("cache_control").is_none());
    }

    #[test]
    fn a_full_request_stays_within_the_four_breakpoint_ceiling() {
        let tools: Vec<Value> = (0..14)
            .map(|i| json!({"name":format!("tool_{i}"),"input_schema":{}}))
            .collect();
        let messages: Vec<Value> = (0..16)
            .map(|i| json!({"role":"user","content":[{"type":"text","text":format!("round {i}")}]}))
            .collect();
        let total = marker_count(&json!(cached_tools(&tools)))
            + marker_count(&cached_system("core"))
            + marker_count(&json!(cached_messages(&messages)));
        assert!(
            total <= 4,
            "{total} breakpoints exceeds the API ceiling of 4"
        );
    }
}
