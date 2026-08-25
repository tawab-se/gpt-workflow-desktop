//! Provider clients, prompt assembly, streaming. AGENTS.md section 16.
//!
//! One trait, one implementation at launch (`openai.rs`), so a second
//! provider is an addition rather than a refactor.

pub mod openai;
pub mod prompt;

use crate::store::messages::Role;

#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error("no API key is stored for this provider")]
    MissingApiKey,

    #[error("the provider returned an error: {0}")]
    Provider(String),

    #[error("could not reach the provider: {0}")]
    Transport(#[from] reqwest::Error),

    #[error("the provider's response could not be parsed: {0}")]
    Parse(String),

    #[error("the request base URL is invalid: {0}")]
    InvalidBaseUrl(String),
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

/// A fully assembled request, per section 16's prompt order: base system
/// prompt, project instructions, (schema: Phase 3), resolved context,
/// history, current user message. `prompt::assemble` builds this from the
/// pieces named in `AGENTS.md` section 16's prompt-assembly paragraph.
#[derive(Debug, Clone)]
pub struct ChatRequest {
    pub base_url: String,
    pub model: String,
    pub system_prompt: String,
    pub history: Vec<HistoryMessage>,
    pub user_message: String,
}

/// Usage reported by the provider's own `usage` object — never estimated
/// (section 17).
#[derive(Debug, Clone, Copy, Default)]
pub struct Usage {
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub cached_tokens: i64,
    pub reasoning_tokens: i64,
}

/// Where streamed text deltas go. The trait is generic over this so the
/// implementation never needs to know about Tauri events — `ipc::chat` is
/// the only place that constructs a `Sink` that emits them.
pub trait Sink: Send {
    fn on_delta(&mut self, text: &str);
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
    ) -> Result<Usage, ModelError>;
}
