//! Provider clients, prompt assembly, streaming. AGENTS.md section 16.
//!
//! The shared request/usage boundary is implemented by native OpenAI and
//! Anthropic transports; Custom reuses the OpenAI-compatible transport.

pub mod anthropic;
pub mod history;
pub mod openai;
pub mod prompt;
pub mod responses;
pub mod retry;

use crate::store::messages::Role;

#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error("no API key is stored for this provider")]
    MissingApiKey,

    #[error("the provider returned an error: {0}")]
    Provider(String),

    #[error("the provider stream ended before completion")]
    IncompleteStream,

    #[error("cancelled")]
    Cancelled,

    #[error("{message}")]
    Budget { code: String, message: String },

    #[error("{message}")]
    AgentLimit { code: String, message: String },

    #[error("persistence failed: {0}")]
    Persistence(String),

    #[error("could not reach the provider: {0}")]
    Transport(#[from] reqwest::Error),

    #[error("the provider's response could not be parsed: {0}")]
    Parse(String),

    #[error("the request base URL is invalid: {0}")]
    InvalidBaseUrl(String),

    /// The prompt no longer fits the model's context window.
    ///
    /// Named separately from `Provider` because it is the one provider refusal
    /// the agent can act on by itself: the transcript it sent is too long, and
    /// dropping the oldest tool results makes the same request fit. Everything
    /// else a provider refuses needs a human.
    #[error("the conversation no longer fits the model's context window ({0})")]
    ContextOverflow(String),

    /// The provider stopped before finishing — usually the model's own output
    /// ceiling, reached while writing a whole file. Named separately because
    /// the remedy is the user's, not the model's: ask for the change in
    /// smaller pieces, or use a model with more room.
    #[error(
        "the model ran out of room before it finished writing ({0}). Ask for the change in          smaller pieces — one section or one file at a time — or switch to a larger model."
    )]
    Truncated(String),
}

pub const MAX_PROVIDER_ERROR_CHARS: usize = 4_000;

pub fn bounded_error(message: impl AsRef<str>) -> String {
    let message = message.as_ref().trim();
    if message.chars().count() <= MAX_PROVIDER_ERROR_CHARS {
        return message.to_owned();
    }
    let mut out = message
        .chars()
        .take(MAX_PROVIDER_ERROR_CHARS)
        .collect::<String>();
    out.push_str("… [truncated]");
    out
}

/// Whether a provider's refusal is "your prompt is too long".
///
/// Every provider says this differently and none of them says it in a
/// machine-readable field that all three share: OpenAI sends
/// `context_length_exceeded` in `error.code`, Anthropic sends a
/// `prompt is too long: N tokens > M maximum` message with an
/// `invalid_request_error` type, and OpenAI-compatible servers vary. The text
/// is what they agree on, so the text is what is matched — conservatively, so
/// that a miss leaves the old behaviour (a plain provider error) untouched.
pub fn is_context_overflow(status: reqwest::StatusCode, body: &str, message: &str) -> bool {
    // Only ever a 400-class refusal. A 429 or a 5xx that happens to mention
    // tokens is a rate limit or an outage, and pruning would not help.
    if status.as_u16() != 400 && status.as_u16() != 413 {
        return false;
    }
    let haystack = format!("{body} {message}").to_ascii_lowercase();
    const SIGNALS: [&str; 6] = [
        "context_length_exceeded",
        "context length",
        "context window",
        "prompt is too long",
        "too many tokens",
        "maximum context",
    ];
    SIGNALS.iter().any(|signal| haystack.contains(signal))
}

/// One line of conversation history handed to the provider. Deliberately not
/// `store::messages::Message` — the wire shape (role + text) is narrower than
/// the stored row (id, timestamps, changeset_id), and the model layer must
/// not depend on storage's shape (AGENTS.md section 4).
#[derive(Debug, Clone)]
pub struct HistoryMessage {
    pub role: Role,
    pub content: String,
}

/// A tool the model may call (decision C1). `parameters` is a JSON schema;
/// `strict` asks the provider to enforce it where supported (decision C2).
#[derive(Debug, Clone)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
    pub strict: bool,
}

/// Whether the model chooses (`Auto`) or must call the named tool
/// (`Required`) — the latter drives section 9's reformat attempt.
#[derive(Debug, Clone)]
pub enum ToolChoice {
    Auto,
    Required(String),
}

/// One image sent alongside the current user message — a design screenshot,
/// a mockup, anything the user wants the model to look at rather than
/// describe. Only ever attached to the *current* turn (never replayed into
/// `history` as an image) — keeping the history a plain-text list is what
/// lets every existing provider transport keep treating it as a `String`.
#[derive(Debug, Clone)]
pub struct ImageAttachment {
    pub mime_type: String,
    /// Raw bytes, not yet base64-encoded — each transport encodes at the
    /// point it builds its own wire format.
    pub data: Vec<u8>,
}

/// A fully assembled request, per section 16's prompt order: base contract,
/// project instructions, changeset and mode guidance, resolved context,
/// history, current user message. The typed prompt bundle selects the system
/// sections; provider transports use its legacy renderer during V3 Phase 1.
#[derive(Debug, Clone)]
pub struct ChatRequest {
    pub provider: String,
    pub provider_transport: String,
    pub web_search_requested: bool,
    pub base_url: String,
    pub model: String,
    /// The model for this turn's mechanical steps (reformat). Already
    /// resolved: it equals `model` when the user configured no utility model,
    /// so callers never repeat the blank check.
    pub utility_model: String,
    pub prompt_bundle: prompt::PromptBundle,
    /// Built from the same inputs as `prompt_bundle`, but selected with the
    /// typed reformat mode. It replaces the active bundle only for section 9's
    /// single validation retry.
    pub(crate) reformat_prompt_bundle: prompt::PromptBundle,
    pub history: Vec<HistoryMessage>,
    pub user_message: String,
    /// Images attached to this turn only (see `ImageAttachment`). Empty for
    /// almost every request.
    pub user_images: Vec<ImageAttachment>,
    /// Provider-neutral schema catalog. `agent_tools` is the authority that
    /// filters this catalog for the active request.
    pub tools: Vec<ToolSpec>,
    pub tool_choice: ToolChoice,
    pub agent: crate::agent::AgentConfig,
    pub agent_tools: crate::agent::tools::ToolRegistry,
}

impl ChatRequest {
    pub fn system_prompt(&self) -> String {
        prompt::render_system_instructions(&self.prompt_bundle)
    }

    /// The ordered project-guidance and evidence messages for this request
    /// (V3 Phase 3). Renderers place them after conversation history and
    /// before the current user request, never inside system instructions.
    pub fn evidence_messages(&self) -> &[prompt::PromptMessage] {
        &self.prompt_bundle.messages
    }

    pub fn provider_tools(&self) -> impl Iterator<Item = &ToolSpec> {
        self.tools
            .iter()
            .filter(|tool| self.agent_tools.allows(&tool.name))
    }
}

/// One completed tool call, assembled from streamed argument deltas
/// (section 16: parsed from the completed output, never from the stream).
#[derive(Debug, Clone)]
pub struct ToolCall {
    pub call_id: String,
    pub name: String,
    pub arguments: String,
}

/// What a finished stream yields: the provider's usage and any tool calls.
#[derive(Debug, Clone, Default)]
pub struct Completion {
    pub usage: Usage,
    pub tool_calls: Vec<ToolCall>,
}

/// Usage reported by the provider's own `usage` object — never estimated
/// (section 17).
#[derive(Debug, Clone, Copy, Default)]
pub struct Usage {
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    /// Prompt tokens served from a cache read, billed at the discounted rate.
    /// A subset of `prompt_tokens`, never an addition to it.
    pub cached_tokens: i64,
    /// Prompt tokens written to a cache this call, billed at a premium over
    /// the base input rate. Also a subset of `prompt_tokens`, disjoint from
    /// `cached_tokens`. Only the Anthropic transport reports these; OpenAI
    /// caches automatically and does not charge for the write.
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
}

/// Where streamed text deltas go. The trait is generic over this so the
/// implementation never needs to know about Tauri events — `ipc::chat` is
/// the only place that constructs a `Sink` that emits them.
pub trait Sink: Send {
    fn on_delta(&mut self, text: &str);

    /// Something worth saying that is not model output.
    ///
    /// A provider waiting out a network outage can retry for minutes, and
    /// with only `on_delta` to speak through it had no way to say so — the
    /// interface showed "Thinking…" throughout, which is the one thing that
    /// was definitely not happening. This carries that state to wherever the
    /// turn's progress is displayed.
    ///
    /// Default empty so a sink that only collects text — the reformat and
    /// utility paths — is unaffected.
    fn on_status(&mut self, _status: &str) {}
}

/// One HTTP call, no retry logic inside the trait — `openai.rs` retries
/// internally per section 16 (429/5xx, backoff, max 3, never on 400) because
/// that behaviour is specific to how each provider signals a retryable
/// failure, not something a generic trait boundary should dictate.
#[allow(async_fn_in_trait)]
pub trait Provider {
    async fn list_models(&self, base_url: &str) -> Result<Vec<String>, ModelError>;

    async fn stream_chat(
        &self,
        req: &ChatRequest,
        sink: &mut dyn Sink,
    ) -> Result<Completion, ModelError>;
}
