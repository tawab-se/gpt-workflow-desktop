//! Chat commands. AGENTS.md section 19: `send_message` persists the user
//! row, resolves context, spawns the stream on tokio, and returns the
//! assistant message id immediately — the streamed text and completion
//! arrive as events, not as this command's return value.
//!
//! Phase 6: context is resolved by `context::discover` (discovery + pins)
//! and recorded *before* the request is assembled (section 16). The turn
//! itself lives in `runner::turn`, shared with the repair loop.

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use super::error::IpcError;
use crate::context::assemble::{Mode, ResolvedContext};
use crate::context::discover::{self, DiscoveryInputs};
use crate::ipc::inflight::InflightMessages;
use crate::logging;
use crate::model::openai::OpenAiProvider;
use crate::model::prompt::ContextFile;
use crate::model::{Provider, ToolChoice};
use crate::runner::turn::{self, TurnSpec};
use crate::store::changesets::Origin;
use crate::store::logs::Level;
use crate::store::messages::{self, Message, Role};
use crate::store::projects;
use crate::store::settings;
use crate::store::usage;
use crate::store::{conversations, Db};

#[tauri::command]
pub fn list_conversations(
    db: tauri::State<'_, Db>,
    project_id: i64,
) -> Result<Vec<conversations::Conversation>, IpcError> {
    Ok(db.with(|conn| conversations::list(conn, project_id))?)
}

#[tauri::command]
pub fn get_conversation(
    db: tauri::State<'_, Db>,
    id: i64,
) -> Result<(conversations::Conversation, Vec<Message>), IpcError> {
    let conversation = db
        .with(|conn| conversations::get(conn, id))?
        .ok_or_else(|| IpcError::NotFound(format!("conversation {id}")))?;
    let messages = db.with(|conn| messages::list(conn, id))?;
    Ok((conversation, messages))
}

/// One message row (Phase 3 W6).
#[tauri::command]
pub fn get_message(db: tauri::State<'_, Db>, id: i64) -> Result<Message, IpcError> {
    db.with(|conn| messages::get(conn, id))?
        .ok_or_else(|| IpcError::NotFound(format!("message {id}")))
}

/// Title starts as "New conversation"; the frontend renames it to the
/// first 60 characters of the first user message (W5) via
/// `rename_conversation`.
#[tauri::command]
pub fn create_conversation(
    db: tauri::State<'_, Db>,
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
pub fn archive_conversation(db: tauri::State<'_, Db>, id: i64) -> Result<(), IpcError> {
    db.with(|conn| conversations::archive(conn, id))?;
    Ok(())
}

#[tauri::command]
pub fn rename_conversation(
    db: tauri::State<'_, Db>,
    id: i64,
    title: String,
) -> Result<(), IpcError> {
    db.with(|conn| conversations::rename(conn, id, &title))?;
    Ok(())
}

/// `preview_context`: full discovery on `draft`, returned but not recorded
/// (Phase 6 F11). `conversation_id` decides whether the symbol map would be
/// sent; `None` previews as a first message.
#[tauri::command]
pub async fn preview_context(
    app: AppHandle,
    project_id: i64,
    conversation_id: Option<i64>,
    draft: String,
    attached_paths: Vec<String>,
) -> Result<ResolvedContext, IpcError> {
    let db = app.state::<Db>();
    let project = db
        .with(|conn| projects::get(conn, project_id))?
        .ok_or_else(|| IpcError::NotFound(format!("project {project_id}")))?;
    let guards = db.with(settings::get)?.guards;
    let (include_map, _) = discover::symbol_map_due(&db, &project, conversation_id)?;
    let inputs = DiscoveryInputs::load(&db, &project, &guards)?;
    Ok(inputs
        .resolve(&project, &draft, Mode::Chat, include_map, &attached_paths)
        .await)
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendMessageInput {
    pub conversation_id: i64,
    pub project_id: i64,
    pub content: String,
    /// Files attached to this message only (UX change U5/U6) — resolved at
    /// section 15's precedence-1 slot, recorded as `pinned`.
    #[serde(default)]
    pub attached_paths: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendMessageResult {
    pub user_message: Message,
    pub assistant_message_id: i64,
}

/// Persists the user message, resolves and records context (discovery +
/// pins — section 16: "resolved and persisted before the request is
/// assembled"), creates a placeholder assistant row, spawns the turn on
/// tokio, and returns. Streamed text arrives via `message:delta` events;
/// completion via `message:complete` or `message:error`.
#[tauri::command]
pub async fn send_message(
    app: AppHandle,
    input: SendMessageInput,
) -> Result<SendMessageResult, IpcError> {
    let db = app.state::<Db>();
    let inflight = app.state::<InflightMessages>();

    let content = input.content.trim().to_owned();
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
        db.with(|conn| messages::create(conn, input.conversation_id, Role::User, &content))?;
    logging::audit(
        &db,
        Level::Info,
        "chat",
        "message sent",
        Some(
            &serde_json::json!({
                "conversationId": input.conversation_id,
                "projectId": project.id,
                "messageId": user_message.id,
                "chars": content.len(),
            })
            .to_string(),
        ),
    );

    app.emit("context:resolving", &input.conversation_id).ok();

    let (include_map, fingerprint) =
        discover::symbol_map_due(&db, &project, Some(input.conversation_id))?;
    let inputs = DiscoveryInputs::load(&db, &project, &settings.guards)?;
    let resolved = inputs
        .resolve(
            &project,
            &content,
            Mode::Chat,
            include_map,
            &input.attached_paths,
        )
        .await;

    discover::record_resolution(
        &app,
        &db,
        &project,
        input.conversation_id,
        user_message.id,
        0,
        &resolved,
    )?;
    if resolved.symbol_map_included {
        db.with(|conn| {
            conversations::set_symbol_map_hash(conn, input.conversation_id, &fingerprint)
        })?;
    }

    let labels: Vec<String> = resolved.blocks.iter().map(|b| b.label()).collect();
    let context_files: Vec<ContextFile<'_>> = resolved
        .blocks
        .iter()
        .zip(labels.iter())
        .map(|(b, label)| ContextFile {
            path: label,
            content: &b.text,
        })
        .collect();

    // The user row just written is `req.user_message`, not part of history —
    // section 16's "history... and the current user message" are distinct.
    let req = turn::build_request(
        &db,
        &project,
        &settings,
        input.conversation_id,
        Some(user_message.id),
        &content,
        resolved.symbol_map.as_deref(),
        &context_files,
        ToolChoice::Auto,
    )?;

    // Section 14 / Phase 7 G4: a send that would pass the daily ceiling is
    // refused before dispatch, with the request in hand for the estimate.
    let prices = app.state::<crate::cost::PriceTable>();
    let prompt_tokens = crate::cost::estimate_prompt_tokens(&req);
    match db.with(|conn| {
        crate::cost::budget::check_message(
            conn,
            &prices,
            &settings.model,
            prompt_tokens,
            &settings.guards,
        )
    })? {
        crate::cost::budget::Verdict::Blocked(guard) => {
            logging::audit(
                &db,
                Level::Warn,
                "cost",
                "guard triggered: daily budget",
                Some(
                    &serde_json::json!({
                        "conversationId": input.conversation_id,
                        "detail": guard.message(),
                    })
                    .to_string(),
                ),
            );
            return Err(IpcError::BudgetExceeded(format!(
                "{} Raise the daily budget in Settings → Limits, or wait for tomorrow.",
                guard.message()
            )));
        }
        crate::cost::budget::Verdict::Unpriced => {
            logging::audit(
                &db,
                Level::Warn,
                "cost",
                "guard triggered: budget not enforceable for unpriced model",
                Some(
                    &serde_json::json!({
                        "conversationId": input.conversation_id,
                        "model": settings.model,
                    })
                    .to_string(),
                ),
            );
        }
        crate::cost::budget::Verdict::Ok { .. } => {}
    }

    let assistant_message =
        db.with(|conn| messages::create(conn, input.conversation_id, Role::Assistant, ""))?;

    let token = inflight.register(assistant_message.id);
    let spec = TurnSpec {
        conversation_id: input.conversation_id,
        project_id: project.id,
        root: project.root_path.clone(),
        model_name: settings.model.clone(),
        origin: Origin::UserRequest,
        repair_attempt: 0,
        run_id: None,
    };
    let app_for_task = app.clone();
    let message_id = assistant_message.id;

    tauri::async_runtime::spawn(async move {
        turn::run_turn(app_for_task, spec, message_id, req, token).await;
    });

    Ok(SendMessageResult {
        user_message,
        assistant_message_id: assistant_message.id,
    })
}

#[tauri::command]
pub fn cancel_message(
    inflight: tauri::State<'_, InflightMessages>,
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
    db: tauri::State<'_, Db>,
    conversation_id: i64,
) -> Result<usage::UsageSummary, IpcError> {
    Ok(db.with(|conn| usage::summary_for_conversation(conn, conversation_id))?)
}
