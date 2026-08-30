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
use crate::model::anthropic::AnthropicProvider;
use crate::model::openai::OpenAiProvider;
use crate::model::prompt::ContextFile;
use crate::model::{Provider, ToolChoice};
use crate::runner::turn::{self, TurnSpec};
use crate::store::agent_tools::{self, AgentToolCall};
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
pub fn list_archived_conversations(
    db: tauri::State<'_, Db>,
    project_id: i64,
) -> Result<Vec<conversations::Conversation>, IpcError> {
    Ok(db.with(|conn| conversations::list_archived(conn, project_id))?)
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

#[tauri::command]
pub fn get_agent_tool_calls(
    db: tauri::State<'_, Db>,
    message_id: i64,
) -> Result<Vec<AgentToolCall>, IpcError> {
    Ok(db.with(|conn| agent_tools::list_for_message(conn, message_id))?)
}

/// Title starts as "New conversation"; the frontend renames it to the
/// first 60 characters of the first user message (W5) via
/// `rename_conversation`.
#[tauri::command]
pub fn create_conversation(
    db: tauri::State<'_, Db>,
    project_id: i64,
) -> Result<conversations::Conversation, IpcError> {
    let project = db
        .with(|conn| projects::get(conn, project_id))?
        .ok_or_else(|| IpcError::NotFound(format!("project {project_id}")))?;
    if project.archived {
        return Err(IpcError::InvalidInput(
            "Restore the project before creating a conversation.".into(),
        ));
    }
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

/// A genuine, permanent delete — a chat is the one thing in this app that
/// isn't only-ever-archived. Refuses if the id doesn't name a real
/// conversation, so a caller learns immediately rather than the delete
/// silently doing nothing.
#[tauri::command]
pub fn delete_conversation(db: tauri::State<'_, Db>, id: i64) -> Result<(), IpcError> {
    let deleted = db.with(|conn| conversations::delete(conn, id))?;
    if !deleted {
        return Err(IpcError::NotFound(format!("conversation {id}")));
    }
    logging::audit(
        &db,
        Level::Info,
        "chat",
        "conversation deleted",
        Some(&serde_json::json!({ "id": id }).to_string()),
    );
    Ok(())
}

#[tauri::command]
pub fn restore_conversation(
    db: tauri::State<'_, Db>,
    id: i64,
    project_id: i64,
) -> Result<conversations::Conversation, IpcError> {
    let restored = db.with(|conn| conversations::restore(conn, id, project_id))?;
    if !restored {
        return Err(IpcError::InvalidInput(
            "The archived conversation does not belong to the active project.".into(),
        ));
    }
    db.with(|conn| conversations::get(conn, id))?
        .ok_or_else(|| IpcError::NotFound(format!("conversation {id}")))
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
    context_paths: Vec<String>,
) -> Result<ResolvedContext, IpcError> {
    let db = app.state::<Db>();
    let project = db
        .with(|conn| projects::get(conn, project_id))?
        .ok_or_else(|| IpcError::NotFound(format!("project {project_id}")))?;
    if let Some(conversation_id) = conversation_id {
        let conversation = db
            .with(|conn| conversations::get(conn, conversation_id))?
            .ok_or_else(|| IpcError::NotFound(format!("conversation {conversation_id}")))?;
        if conversation.project_id != project.id || conversation.archived {
            return Err(IpcError::InvalidInput(
                "The selected conversation does not belong to the active project.".into(),
            ));
        }
    }
    let guards = db.with(settings::get)?.guards;
    let (include_map, _) = discover::symbol_map_due(&db, &project, conversation_id)?;
    let inputs = DiscoveryInputs::load(&db, &project, &guards)?;
    Ok(inputs
        .resolve(&project, &draft, Mode::Chat, include_map, &context_paths)
        .await)
}

/// One image picked from disk for this message, base64-encoded over IPC —
/// the same convention Tauri's own JSON bridge uses for any binary payload,
/// since `invoke` only carries JSON.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentInput {
    pub mime_type: String,
    pub data_base64: String,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendMessageInput {
    pub conversation_id: i64,
    pub project_id: i64,
    pub content: String,
    /// Project files explicitly selected for this message — resolved at
    /// section 15's precedence-1 slot and recorded as `pinned`.
    #[serde(default)]
    pub context_paths: Vec<String>,
    /// Images attached to this message only — never replayed into later
    /// turns' history (see `model::ImageAttachment`).
    #[serde(default)]
    pub attachments: Vec<AttachmentInput>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendMessageResult {
    pub user_message: Message,
    pub assistant_message_id: i64,
}

/// Validates and prices the request before persistence, then records the user
/// message and its resolved context, creates a placeholder assistant row,
/// spawns the turn on tokio, and returns. A rejected preflight therefore
/// cannot leave an orphaned user row behind.
struct DecodedAttachment {
    mime_type: String,
    data: Vec<u8>,
}

/// Base64-decodes and validates every attachment before anything is
/// persisted — a malformed, oversized, or unsupported image is rejected as
/// one input error rather than a partial write.
fn decode_attachments(inputs: &[AttachmentInput]) -> Result<Vec<DecodedAttachment>, IpcError> {
    use base64::Engine;

    if inputs.len() > crate::constants::MAX_ATTACHMENTS_PER_MESSAGE {
        return Err(IpcError::InvalidInput(format!(
            "A message can carry at most {} image{}.",
            crate::constants::MAX_ATTACHMENTS_PER_MESSAGE,
            if crate::constants::MAX_ATTACHMENTS_PER_MESSAGE == 1 {
                ""
            } else {
                "s"
            },
        )));
    }

    inputs
        .iter()
        .map(|input| {
            if !crate::constants::ALLOWED_ATTACHMENT_MIME_TYPES.contains(&input.mime_type.as_str())
            {
                return Err(IpcError::InvalidInput(format!(
                    "\"{}\" is not a supported image type.",
                    input.mime_type
                )));
            }
            let data = base64::engine::general_purpose::STANDARD
                .decode(&input.data_base64)
                .map_err(|_| {
                    IpcError::InvalidInput("An attached image could not be read.".into())
                })?;
            if data.is_empty() {
                return Err(IpcError::InvalidInput("An attached image is empty.".into()));
            }
            if data.len() > crate::constants::MAX_ATTACHMENT_BYTES {
                return Err(IpcError::InvalidInput(format!(
                    "Images must be under {} MB.",
                    crate::constants::MAX_ATTACHMENT_BYTES / (1024 * 1024)
                )));
            }
            Ok(DecodedAttachment {
                mime_type: input.mime_type.clone(),
                data,
            })
        })
        .collect()
}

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

    // Decoded up front so a malformed payload fails before any row is
    // written — the same "reject before persistence" shape as the budget
    // check below.
    let decoded_attachments = decode_attachments(&input.attachments)?;

    let project = db
        .with(|conn| projects::get(conn, input.project_id))?
        .ok_or_else(|| IpcError::NotFound(format!("project {}", input.project_id)))?;
    let conversation = db
        .with(|conn| conversations::get(conn, input.conversation_id))?
        .ok_or_else(|| IpcError::NotFound(format!("conversation {}", input.conversation_id)))?;
    if conversation.project_id != project.id || conversation.archived {
        return Err(IpcError::InvalidInput(
            "The selected conversation does not belong to the active project.".into(),
        ));
    }

    let settings = db.with(settings::get)?;
    if settings.model.trim().is_empty() {
        return Err(IpcError::InvalidInput(
            "Choose a model in Settings before sending a message.".into(),
        ));
    }
    if settings.agentic_retrieval_enabled && !settings.agent_enabled() {
        app.emit("agent:fallback", &serde_json::json!({
            "conversationId": input.conversation_id,
            "message": "Agentic retrieval and hosted web search are unavailable for this provider transport; proactive local discovery is being used."
        })).ok();
    }

    app.emit("context:resolving", &input.conversation_id).ok();

    let (include_map, fingerprint) =
        discover::symbol_map_due(&db, &project, Some(input.conversation_id))?;
    let inputs = DiscoveryInputs::load(&db, &project, &settings.guards)?;
    let resolved = inputs
        .resolve(
            &project,
            &content,
            if settings.agent_enabled() {
                Mode::AgentChat
            } else {
                Mode::Chat
            },
            include_map,
            &input.context_paths,
        )
        .await;

    let context_files: Vec<ContextFile<'_>> = resolved
        .blocks
        .iter()
        .map(|b| ContextFile {
            path: &b.path,
            content: &b.text,
            source: b.source.as_str(),
            revision: crate::model::prompt::content_revision(&b.text),
            line_range: b.lines,
            truncated: false,
        })
        .collect();

    // The current user message is supplied explicitly and has not been
    // persisted yet, so there is no row to exclude from history.
    let req = turn::build_request(
        &db,
        &project,
        &settings,
        input.conversation_id,
        None,
        &content,
        decoded_attachments
            .iter()
            .map(|a| crate::model::ImageAttachment {
                mime_type: a.mime_type.clone(),
                data: a.data.clone(),
            })
            .collect(),
        resolved.symbol_map.as_deref(),
        &context_files,
        crate::model::prompt::PromptMode::Interactive,
        None,
        ToolChoice::Auto,
    )
    .map_err(|error| match error {
        turn::BuildRequestError::Store(store) => IpcError::from(store),
        turn::BuildRequestError::ContextBudgetExceeded { category } => {
            IpcError::BudgetExceeded(format!(
                "This request's mandatory context ({category}) is too large to send. \
                 Reduce it, or raise the context token guard in Settings → Safety & budgets."
            ))
        }
    })?;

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
                "{} Raise the daily budget in Settings → Safety & budgets, or wait for tomorrow.",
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

    // All synchronous preflight work has passed. Persist the truthful
    // transcript and its exact context selection immediately before dispatch.
    let user_message =
        db.with(|conn| messages::create(conn, input.conversation_id, Role::User, &content))?;
    for attachment in &decoded_attachments {
        if let Err(error) = db.with(|conn| {
            crate::store::attachments::create(
                conn,
                user_message.id,
                &attachment.mime_type,
                &attachment.data,
            )
        }) {
            let _ = db.with(|conn| messages::delete(conn, user_message.id));
            return Err(error.into());
        }
    }
    if let Err(error) = discover::record_resolution(
        &app,
        &db,
        &project,
        input.conversation_id,
        user_message.id,
        None,
        0,
        &resolved,
    ) {
        let _ = db.with(|conn| messages::delete(conn, user_message.id));
        return Err(error.into());
    }
    if resolved.symbol_map_included {
        if let Err(error) = db.with(|conn| {
            conversations::set_symbol_map_hash(conn, input.conversation_id, &fingerprint)
        }) {
            let _ = db.with(|conn| messages::delete(conn, user_message.id));
            return Err(error.into());
        }
    }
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

    let assistant_message =
        match db.with(|conn| messages::create(conn, input.conversation_id, Role::Assistant, "")) {
            Ok(message) => message,
            Err(error) => {
                let _ = db.with(|conn| messages::delete(conn, user_message.id));
                return Err(error.into());
            }
        };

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
pub fn respond_to_agent_input(
    requests: tauri::State<'_, crate::agent::user_input::UserInputRequests>,
    message_id: i64,
    request_id: String,
    answer: String,
) -> Result<(), IpcError> {
    requests
        .respond(message_id, &request_id, answer)
        .map_err(IpcError::InvalidInput)
}

#[tauri::command]
pub fn cancel_agent_input(
    requests: tauri::State<'_, crate::agent::user_input::UserInputRequests>,
    message_id: i64,
    request_id: String,
) -> Result<(), IpcError> {
    requests
        .cancel(message_id, &request_id)
        .map_err(IpcError::InvalidInput)
}

#[tauri::command]
pub async fn list_models(provider: String, base_url: String) -> Result<Vec<String>, IpcError> {
    if !crate::constants::PROVIDERS.contains(&provider.as_str()) {
        return Err(IpcError::InvalidInput(format!(
            "`{provider}` is not a supported provider."
        )));
    }
    if provider == "anthropic" {
        Ok(AnthropicProvider::new(&provider)
            .list_models(&base_url)
            .await?)
    } else {
        Ok(OpenAiProvider::new(&provider)
            .list_models(&base_url)
            .await?)
    }
}

#[tauri::command]
pub fn get_usage_summary(
    db: tauri::State<'_, Db>,
    conversation_id: i64,
) -> Result<usage::UsageSummary, IpcError> {
    Ok(db.with(|conn| usage::summary_for_conversation(conn, conversation_id))?)
}

#[tauri::command]
pub fn get_project_usage(
    db: tauri::State<'_, Db>,
    project_id: i64,
) -> Result<usage::ProjectUsage, IpcError> {
    Ok(db.with(|conn| usage::project_usage(conn, project_id))?)
}

/// Account-wide, so it takes no project: one API key pays for all of them.
#[tauri::command]
pub fn get_usage_by_model(db: tauri::State<'_, Db>) -> Result<Vec<usage::ModelCost>, IpcError> {
    Ok(db.with(usage::cost_by_model)?)
}
