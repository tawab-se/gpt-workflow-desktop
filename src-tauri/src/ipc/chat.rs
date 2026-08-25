//! Chat commands. AGENTS.md section 19: `send_message` persists the user
//! row, resolves context, spawns the stream on tokio, and returns the
//! assistant message id immediately — the streamed text and completion
//! arrive as events, not as this command's return value.

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use super::error::IpcError;
use crate::context::pins;
use crate::ipc::inflight::InflightMessages;
use crate::logging;
use crate::model::openai::OpenAiProvider;
use crate::model::prompt::{self, ContextFile};
use crate::model::{ChatRequest, ModelError, Provider, Sink};
use crate::store::context::{self as store_context, ExcludedReason};
use crate::store::logs::Level;
use crate::store::messages::{self, Message, Role};
use crate::store::projects;
use crate::store::settings;
use crate::store::usage::{self, Usage as StoreUsage};
use crate::store::{conversations, Db};

#[tauri::command]
pub fn list_conversations(
    db: State<'_, Db>,
    project_id: i64,
) -> Result<Vec<conversations::Conversation>, IpcError> {
    Ok(db.with(|conn| conversations::list(conn, project_id))?)
}

#[tauri::command]
pub fn get_conversation(
    db: State<'_, Db>,
    id: i64,
) -> Result<(conversations::Conversation, Vec<Message>), IpcError> {
    let conversation = db
        .with(|conn| conversations::get(conn, id))?
        .ok_or_else(|| IpcError::NotFound(format!("conversation {id}")))?;
    let messages = db.with(|conn| messages::list(conn, id))?;
    Ok((conversation, messages))
}

/// Title starts as "New conversation"; the frontend renames it locally to the
/// first 60 characters of the first user message (W5) via `update` — there is
/// no dedicated rename command because that is the only place a title ever
/// changes in this phase.
#[tauri::command]
pub fn create_conversation(
    db: State<'_, Db>,
    project_id: i64,
) -> Result<conversations::Conversation, IpcError> {
    let conversation =
        db.with(|conn| conversations::create(conn, project_id, "New conversation"))?;
    logging::audit(
        &db,
        Level::Info,
        "chat",
        "conversation created",
        Some(&serde_json::json!({ "id": conversation.id, "projectId": project_id }).to_string()),
    );
    Ok(conversation)
}

#[tauri::command]
pub fn archive_conversation(db: State<'_, Db>, id: i64) -> Result<(), IpcError> {
    db.with(|conn| conversations::archive(conn, id))?;
    Ok(())
}

#[tauri::command]
pub fn rename_conversation(db: State<'_, Db>, id: i64, title: String) -> Result<(), IpcError> {
    db.with(|conn| conversations::rename(conn, id, &title))?;
    Ok(())
}

/// `preview_context`: resolves and returns the context set with token counts,
/// without dispatching a request or writing `context_selections` — a dry run
/// the Files tab can call while composing.
#[tauri::command]
pub fn preview_context(
    db: State<'_, Db>,
    project_id: i64,
) -> Result<Vec<ContextPreviewEntry>, IpcError> {
    let project = db
        .with(|conn| projects::get(conn, project_id))?
        .ok_or_else(|| IpcError::NotFound(format!("project {project_id}")))?;
    let pinned = db.with(|conn| {
        store_context::list_rules_by_kind(conn, project_id, store_context::RuleKind::Pin)
    })?;
    let pinned_paths: Vec<String> = pinned.into_iter().map(|r| r.pattern).collect();

    let resolved = pins::resolve_pinned(std::path::Path::new(&project.root_path), &pinned_paths);
    Ok(resolved
        .rows
        .into_iter()
        .map(|row| ContextPreviewEntry {
            path: row.path,
            included: row.included,
            token_count: row.token_count,
            excluded_reason: row.excluded_reason,
        })
        .collect())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextPreviewEntry {
    pub path: String,
    pub included: bool,
    pub token_count: i64,
    pub excluded_reason: Option<ExcludedReason>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendMessageInput {
    pub conversation_id: i64,
    pub project_id: i64,
    pub content: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendMessageResult {
    pub user_message: Message,
    pub assistant_message_id: i64,
}

/// Persists the user message, resolves pinned context, records
/// `context_selections`, creates a placeholder assistant row, spawns the
/// provider call on tokio, and returns immediately. Streamed text arrives via
/// `message:delta` events; completion via `message:complete` or
/// `message:error`.
#[tauri::command]
pub fn send_message(
    app: AppHandle,
    db: State<'_, Db>,
    inflight: State<'_, InflightMessages>,
    input: SendMessageInput,
) -> Result<SendMessageResult, IpcError> {
    let content = input.content.trim();
    if content.is_empty() {
        return Err(IpcError::InvalidInput(
            "The message cannot be empty.".into(),
        ));
    }

    let project = db
        .with(|conn| projects::get(conn, input.project_id))?
        .ok_or_else(|| IpcError::NotFound(format!("project {}", input.project_id)))?;

    let settings = db.with(settings::get)?;
    if settings.model.trim().is_empty() {
        return Err(IpcError::InvalidInput(
            "Choose a model in Settings before sending a message.".into(),
        ));
    }

    let user_message =
        db.with(|conn| messages::create(conn, input.conversation_id, Role::User, content))?;

    app.emit("context:resolving", &input.conversation_id).ok();

    let pinned = db.with(|conn| {
        store_context::list_rules_by_kind(conn, input.project_id, store_context::RuleKind::Pin)
    })?;
    let pinned_paths: Vec<String> = pinned.into_iter().map(|r| r.pattern).collect();
    let resolved = pins::resolve_pinned(std::path::Path::new(&project.root_path), &pinned_paths);

    let selection_rows = pins::selection_rows(input.conversation_id, user_message.id, &resolved);
    for row in &selection_rows {
        db.with(|conn| store_context::record_selection(conn, row))?;
    }

    app.emit(
        "context:resolved",
        &serde_json::json!({
            "messageId": user_message.id,
            "fileCount": resolved.files.len(),
        }),
    )
    .ok();

    let history = db.with(|conn| messages::list(conn, input.conversation_id))?;
    // Exclude the user row just written — it is `req.user_message`, not part
    // of `history`, matching section 16's "history... and the current user
    // message" as two distinct pieces.
    let history_without_current = history
        .into_iter()
        .filter(|m| m.id != user_message.id)
        .collect::<Vec<_>>();

    let context_files: Vec<ContextFile<'_>> = resolved
        .files
        .iter()
        .map(|f| ContextFile {
            path: &f.path,
            content: &f.content,
        })
        .collect();
    let system_prompt = prompt::system_prompt(&project.instructions, &context_files);

    let assistant_message =
        db.with(|conn| messages::create(conn, input.conversation_id, Role::Assistant, ""))?;

    let req = ChatRequest {
        base_url: settings.provider_base_url.clone(),
        model: settings.model.clone(),
        system_prompt,
        history: prompt::history_from_messages(&history_without_current),
        user_message: content.to_owned(),
    };

    let token = inflight.register(assistant_message.id);
    let app_for_task = app.clone();
    let message_id = assistant_message.id;
    let conversation_id = input.conversation_id;
    let model_name = settings.model.clone();

    tauri::async_runtime::spawn(async move {
        run_stream(
            app_for_task,
            message_id,
            conversation_id,
            model_name,
            req,
            token,
        )
        .await;
    });

    Ok(SendMessageResult {
        user_message,
        assistant_message_id: assistant_message.id,
    })
}

struct EventSink {
    app: AppHandle,
    message_id: i64,
    buffer: String,
}

impl Sink for EventSink {
    fn on_delta(&mut self, text: &str) {
        self.buffer.push_str(text);
        self.app
            .emit(
                "message:delta",
                &serde_json::json!({ "messageId": self.message_id, "text": text }),
            )
            .ok();
    }
}

/// Runs on a spawned tokio task, outside the command's own return path. Every
/// exit — success, provider error, or cancellation — writes the accumulated
/// text to the `messages` row and emits exactly one terminal event, so the
/// transcript and the database never disagree about what the user saw.
async fn run_stream(
    app: AppHandle,
    message_id: i64,
    conversation_id: i64,
    model_name: String,
    req: ChatRequest,
    token: tokio_util::sync::CancellationToken,
) {
    let db = app.state::<Db>();
    let inflight = app.state::<InflightMessages>();
    let provider = OpenAiProvider::new(crate::constants::DEFAULT_PROVIDER_ACCOUNT);

    let mut sink = EventSink {
        app: app.clone(),
        message_id,
        buffer: String::new(),
    };

    let result = tokio::select! {
        biased;
        _ = token.cancelled() => None,
        result = provider.stream_chat(&req, &mut sink) => Some(result),
    };

    let final_text = sink.buffer;
    let _ = db.with(|conn| messages::set_content(conn, message_id, &final_text));

    match result {
        None => {
            // Cancelled: the partial text is already persisted above. The UI
            // marks this bubble "stopped" itself, since no further text will
            // ever arrive for it — nothing more to distinguish server-side.
            app.emit(
                "message:complete",
                &serde_json::json!({ "messageId": message_id, "usage": null, "stopped": true }),
            )
            .ok();
        }
        Some(Ok(usage)) => {
            let store_usage = StoreUsage {
                prompt_tokens: usage.prompt_tokens,
                completion_tokens: usage.completion_tokens,
                cached_tokens: usage.cached_tokens,
                reasoning_tokens: usage.reasoning_tokens,
            };
            let _ = db.with(|conn| {
                usage::record(conn, conversation_id, "openai", &model_name, &store_usage)
            });
            logging::audit(
                &db,
                Level::Info,
                "chat",
                "model call completed",
                Some(
                    &serde_json::json!({
                        "conversationId": conversation_id,
                        "model": model_name,
                        "promptTokens": usage.prompt_tokens,
                        "completionTokens": usage.completion_tokens,
                    })
                    .to_string(),
                ),
            );
            app.emit(
                "message:complete",
                &serde_json::json!({
                    "messageId": message_id,
                    "usage": store_usage,
                    "stopped": false,
                }),
            )
            .ok();
            app.emit("usage:updated", &conversation_id).ok();
        }
        Some(Err(err)) => {
            let (code, message) = model_error_parts(&err);
            logging::audit(
                &db,
                Level::Error,
                "chat",
                "model call failed",
                Some(
                    &serde_json::json!({ "conversationId": conversation_id, "code": code })
                        .to_string(),
                ),
            );
            app.emit(
                "message:error",
                &serde_json::json!({ "messageId": message_id, "code": code, "message": message }),
            )
            .ok();
        }
    }

    inflight.finish(message_id);
}

fn model_error_parts(err: &ModelError) -> (&'static str, String) {
    match err {
        ModelError::MissingApiKey => ("missing_api_key", err.to_string()),
        ModelError::Provider(_) => ("provider_error", err.to_string()),
        ModelError::Transport(_) => ("transport_error", err.to_string()),
        ModelError::Parse(_) => ("parse_error", err.to_string()),
        ModelError::InvalidBaseUrl(_) => ("invalid_base_url", err.to_string()),
    }
}

#[tauri::command]
pub fn cancel_message(
    inflight: State<'_, InflightMessages>,
    message_id: i64,
) -> Result<(), IpcError> {
    inflight.cancel(message_id);
    Ok(())
}

#[tauri::command]
pub async fn list_models(base_url: String) -> Result<Vec<String>, IpcError> {
    let provider = OpenAiProvider::new(crate::constants::DEFAULT_PROVIDER_ACCOUNT);
    Ok(provider.list_models(&base_url).await?)
}

#[tauri::command]
pub fn get_usage_summary(
    db: State<'_, Db>,
    conversation_id: i64,
) -> Result<usage::UsageSummary, IpcError> {
    Ok(db.with(|conn| usage::summary_for_conversation(conn, conversation_id))?)
}
