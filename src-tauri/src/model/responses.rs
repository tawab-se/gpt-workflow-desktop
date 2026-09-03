//! OpenAI Responses API transport. It is intentionally only transport:
//! filesystem tools and the multi-round loop live in `agent/`.

use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::retry;
use super::{ModelError, Sink, Usage};
use crate::secrets;

#[derive(Debug, Clone)]
pub struct ResponsesRequest {
    pub base_url: String,
    pub model: String,
    pub instructions: String,
    pub input: Vec<Value>,
    pub tools: Vec<Value>,
    pub tool_choice: Value,
    pub max_tool_calls: Option<i64>,
    /// A stable key for this conversation's cached prefix.
    ///
    /// Prefix caching is best-effort and routing-dependent: without a key the
    /// rounds of one turn can land on different backends, and each one rewrites
    /// a prefix the previous round had already paid to write. The key asks for
    /// them to be routed together, which is the difference between reading a
    /// cached prefix at a tenth of the price and writing it again.
    pub cache_key: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FunctionCall {
    pub call_id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Citation {
    pub start_index: i64,
    pub end_index: i64,
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, Default)]
pub struct ResponsesCompletion {
    pub output: Vec<Value>,
    pub function_calls: Vec<FunctionCall>,
    pub citations: Vec<Citation>,
    pub web_search_calls: usize,
    pub usage: Usage,
}

pub struct ResponsesProvider {
    client: reqwest::Client,
    account: String,
}

impl ResponsesProvider {
    pub fn new(account: impl Into<String>) -> Self {
        Self {
            client: retry::client(),
            account: account.into(),
        }
    }

    pub async fn stream(
        &self,
        req: &ResponsesRequest,
        sink: &mut dyn Sink,
    ) -> Result<ResponsesCompletion, ModelError> {
        let key = secrets::read_api_key(&self.account)
            .map_err(|e| ModelError::Provider(e.to_string()))?
            .ok_or(ModelError::MissingApiKey)?;
        let base = req.base_url.trim().trim_end_matches('/');
        if base.is_empty() {
            return Err(ModelError::InvalidBaseUrl("the base URL is empty".into()));
        }
        let url = format!("{base}/responses");
        let body = WireRequest {
            model: &req.model,
            instructions: &req.instructions,
            input: &req.input,
            tools: &req.tools,
            tool_choice: &req.tool_choice,
            include: [
                "web_search_call.action.sources",
                "reasoning.encrypted_content",
            ],
            stream: true,
            store: false,
            // See the note in `openai.rs`: the round loop handles a list of
            // calls, and only a forced terminal call must stand alone.
            parallel_tool_calls: req.tool_choice.as_str() == Some("auto"),
            max_tool_calls: req.max_tool_calls,
            prompt_cache_key: req.cache_key.as_deref(),
        };

        // Two counters, because the two failures are paced differently: a
        // provider saying "not now" gets a few quick attempts, a network that
        // is simply absent gets five minutes. See `model::retry`.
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
                    // The request never reached the provider, so nothing was
                    // charged and nothing was acted on — waiting for the
                    // network to come back is safe and usually works. The
                    // orchestrator's cancellation select wraps this whole
                    // call, so Stop interrupts the wait.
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
                return consume(response, sink).await;
            }
            let text = response.text().await.unwrap_or_default();
            status_attempt += 1;
            if (status.as_u16() == 429 || status.is_server_error())
                && status_attempt < retry::MAX_STATUS_RETRIES
            {
                tokio::time::sleep(retry::backoff(status_attempt)).await;
                continue;
            }
            let message = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v.pointer("/error/message")?.as_str().map(str::to_owned))
                .unwrap_or_else(|| {
                    if text.trim().is_empty() {
                        status.to_string()
                    } else {
                        text.clone()
                    }
                });
            if super::is_context_overflow(status, &text, &message) {
                return Err(ModelError::ContextOverflow(super::bounded_error(message)));
            }
            return Err(ModelError::Provider(super::bounded_error(message)));
        }
    }
}

#[derive(Serialize)]
struct WireRequest<'a> {
    model: &'a str,
    instructions: &'a str,
    input: &'a [Value],
    tools: &'a [Value],
    tool_choice: &'a Value,
    include: [&'static str; 2],
    stream: bool,
    store: bool,
    parallel_tool_calls: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tool_calls: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_key: Option<&'a str>,
}

async fn consume(
    response: reqwest::Response,
    sink: &mut dyn Sink,
) -> Result<ResponsesCompletion, ModelError> {
    let mut completion = ResponsesCompletion::default();
    let mut completed_event = false;
    let mut stream = response.bytes_stream().eventsource();
    while let Some(event) = stream.next().await {
        let event = event.map_err(|e| ModelError::Parse(e.to_string()))?;
        let data = event.data.trim();
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        let value: Value = serde_json::from_str(data)
            .map_err(|e| ModelError::Parse(format!("could not parse Responses event: {e}")))?;
        match value.get("type").and_then(Value::as_str).unwrap_or("") {
            "response.output_text.delta" => {
                if let Some(delta) = value.get("delta").and_then(Value::as_str) {
                    sink.on_delta(delta);
                }
            }
            "response.output_item.done" => {
                if let Some(item) = value.get("item") {
                    completion.output.push(item.clone());
                }
            }
            "response.completed" => {
                completed_event = true;
                if let Some(resp) = value.get("response") {
                    if completion.output.is_empty() {
                        completion.output = resp
                            .get("output")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default();
                    }
                    completion.usage = parse_usage(resp.get("usage"));
                }
            }
            // The provider stopped the response before it finished — almost
            // always because the output hit the model's own ceiling. Left
            // unhandled it reads as a normal completion whose fields are
            // simply absent, and a whole-file `replace` then arrives with a
            // null `content`, which the changeset rejects with a message
            // about a missing field rather than the truncation that caused it.
            "response.incomplete" => {
                let reason = value
                    .pointer("/response/incomplete_details/reason")
                    .and_then(Value::as_str)
                    .unwrap_or("the response was cut short");
                return Err(ModelError::Truncated(reason.to_owned()));
            }
            "response.failed" | "error" => {
                let message = value
                    .pointer("/response/error/message")
                    .or_else(|| value.pointer("/error/message"))
                    .and_then(Value::as_str)
                    .unwrap_or("Responses stream failed");
                return Err(ModelError::Provider(super::bounded_error(message)));
            }
            _ => {}
        }
    }
    if !completed_event {
        return Err(ModelError::IncompleteStream);
    }
    parse_output(&mut completion);
    Ok(completion)
}

fn parse_usage(value: Option<&Value>) -> Usage {
    let Some(v) = value else {
        return Usage::default();
    };
    Usage {
        prompt_tokens: v.get("input_tokens").and_then(Value::as_i64).unwrap_or(0),
        completion_tokens: v.get("output_tokens").and_then(Value::as_i64).unwrap_or(0),
        cached_tokens: v
            .pointer("/input_tokens_details/cached_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        // OpenAI caches automatically and bills no write premium.
        cache_write_tokens: 0,
        reasoning_tokens: v
            .pointer("/output_tokens_details/reasoning_tokens")
            .and_then(Value::as_i64)
            .unwrap_or(0),
    }
}

fn parse_output(completion: &mut ResponsesCompletion) {
    for item in &completion.output {
        match item.get("type").and_then(Value::as_str) {
            Some("function_call") => completion.function_calls.push(FunctionCall {
                call_id: item
                    .get("call_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                name: item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                arguments: item
                    .get("arguments")
                    .and_then(Value::as_str)
                    .unwrap_or("{}")
                    .to_owned(),
            }),
            Some("web_search_call") => completion.web_search_calls += 1,
            Some("message") => {
                for part in item
                    .get("content")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    for ann in part
                        .get("annotations")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        if ann.get("type").and_then(Value::as_str) != Some("url_citation") {
                            continue;
                        }
                        let Some(url) = ann.get("url").and_then(Value::as_str) else {
                            continue;
                        };
                        if !is_public_http_url(url) {
                            continue;
                        }
                        completion.citations.push(Citation {
                            start_index: ann
                                .get("start_index")
                                .and_then(Value::as_i64)
                                .unwrap_or(0),
                            end_index: ann.get("end_index").and_then(Value::as_i64).unwrap_or(0),
                            title: ann
                                .get("title")
                                .and_then(Value::as_str)
                                .unwrap_or(url)
                                .to_owned(),
                            url: url.to_owned(),
                        });
                    }
                }
            }
            _ => {}
        }
    }
}

fn is_public_http_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let Some(rest) = rest else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = if host_port.starts_with('[') {
        host_port
            .split(']')
            .next()
            .unwrap_or("")
            .trim_start_matches('[')
    } else {
        host_port.split(':').next().unwrap_or("")
    }
    .to_ascii_lowercase();
    if host.is_empty()
        || host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
    {
        return false;
    }
    if host == "::1"
        || host.starts_with("fc")
        || host.starts_with("fd")
        || host.starts_with("fe80:")
    {
        return false;
    }
    let octets: Vec<u8> = host.split('.').filter_map(|p| p.parse().ok()).collect();
    if octets.len() == 4 {
        let [a, b, _, _] = [octets[0], octets[1], octets[2], octets[3]];
        if a == 0
            || a == 10
            || a == 127
            || (a == 169 && b == 254)
            || (a == 172 && (16..=31).contains(&b))
            || (a == 192 && b == 168)
        {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod cache_key_tests {
    use super::*;
    use serde_json::json;

    /// A cut-off reply used to arrive as a normal completion with its fields
    /// simply absent, so a whole-file rewrite surfaced as "requires content"
    /// rather than as the truncation that caused it.
    #[test]
    fn a_truncated_response_is_named_as_one() {
        let error = ModelError::Truncated("max_output_tokens".to_owned());
        let text = error.to_string();
        assert!(text.contains("ran out of room"), "{text}");
        assert!(text.contains("smaller pieces"), "names the way out: {text}");
        assert!(
            text.contains("larger model"),
            "and the other way out: {text}"
        );
    }

    /// Prefix caching is routing-dependent, so a request without a key can be
    /// answered by a backend that holds no prefix — every round then rewrites
    /// what the last one paid to write. The key must reach the wire.
    #[test]
    fn the_cache_key_is_serialised_when_present() {
        let body = WireRequest {
            model: "gpt-5.4",
            instructions: "",
            input: &[],
            tools: &[],
            tool_choice: &json!("auto"),
            include: [
                "web_search_call.action.sources",
                "reasoning.encrypted_content",
            ],
            stream: true,
            store: false,
            parallel_tool_calls: true,
            max_tool_calls: None,
            prompt_cache_key: Some("p2-c14"),
        };
        let wire = serde_json::to_string(&body).unwrap();
        assert!(wire.contains("\"prompt_cache_key\":\"p2-c14\""), "{wire}");
    }

    #[test]
    fn no_key_sends_no_field() {
        // An absent key must not become `null`: the field is omitted entirely
        // so a provider that does not know it cannot reject the request.
        let body = WireRequest {
            model: "gpt-5.4",
            instructions: "",
            input: &[],
            tools: &[],
            tool_choice: &json!("auto"),
            include: [
                "web_search_call.action.sources",
                "reasoning.encrypted_content",
            ],
            stream: true,
            store: false,
            parallel_tool_calls: true,
            max_tool_calls: None,
            prompt_cache_key: None,
        };
        let wire = serde_json::to_string(&body).unwrap();
        assert!(!wire.contains("prompt_cache_key"), "{wire}");
    }
}
