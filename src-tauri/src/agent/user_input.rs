//! Typed pause/resume bridge for one focused agent question.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UserInputOption {
    pub label: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInputRequestEvent {
    pub request_id: String,
    pub conversation_id: i64,
    pub message_id: i64,
    pub question: String,
    pub options: Vec<UserInputOption>,
}

struct Pending {
    request_id: String,
    conversation_id: i64,
    sender: oneshot::Sender<Result<String, String>>,
}

#[derive(Default)]
pub struct UserInputRequests {
    pending: Mutex<HashMap<i64, Pending>>,
}

impl UserInputRequests {
    #[allow(clippy::too_many_arguments)]
    pub async fn request<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        conversation_id: i64,
        message_id: i64,
        call_id: &str,
        question: String,
        options: Vec<UserInputOption>,
        cancellation: &CancellationToken,
    ) -> Result<String, String> {
        let request_id = format!("{message_id}:{call_id}");
        let (sender, receiver) = oneshot::channel();
        {
            let mut pending = self
                .pending
                .lock()
                .map_err(|_| "interaction_unavailable: input state is unavailable".to_owned())?;
            if pending.contains_key(&message_id)
                || pending
                    .values()
                    .any(|request| request.conversation_id == conversation_id)
            {
                return Err(
                    "input_already_pending: this turn already has a pending question".into(),
                );
            }
            pending.insert(
                message_id,
                Pending {
                    request_id: request_id.clone(),
                    conversation_id,
                    sender,
                },
            );
        }
        if let Err(error) = app.emit(
            "agent:user_input_requested",
            UserInputRequestEvent {
                request_id: request_id.clone(),
                conversation_id,
                message_id,
                question,
                options,
            },
        ) {
            if let Ok(mut pending) = self.pending.lock() {
                pending.remove(&message_id);
            }
            return Err(format!("interaction_unavailable: {error}"));
        }

        let result = tokio::select! {
            biased;
            _ = cancellation.cancelled() => Err("cancelled: user interrupted the turn".to_owned()),
            result = receiver => result.unwrap_or_else(|_| Err("cancelled: input request closed".to_owned())),
        };
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&message_id);
        }
        app.emit(
            "agent:user_input_resolved",
            serde_json::json!({"requestId":request_id,"messageId":message_id}),
        )
        .ok();
        result
    }

    pub fn respond(&self, message_id: i64, request_id: &str, answer: String) -> Result<(), String> {
        let answer = answer.trim().to_owned();
        if answer.is_empty() || answer.chars().count() > 2_000 {
            return Err("Answer must contain 1–2000 characters.".into());
        }
        let pending = {
            let mut requests = self
                .pending
                .lock()
                .map_err(|_| "Input state is unavailable.".to_owned())?;
            let current = requests
                .get(&message_id)
                .ok_or_else(|| "This question is no longer pending.".to_owned())?;
            if current.request_id != request_id {
                return Err("This answer belongs to a stale question.".into());
            }
            requests
                .remove(&message_id)
                .ok_or_else(|| "This question is no longer pending.".to_owned())?
        };
        pending
            .sender
            .send(Ok(answer))
            .map_err(|_| "The waiting turn is no longer active.".to_owned())
    }

    pub fn cancel(&self, message_id: i64, request_id: &str) -> Result<(), String> {
        let pending = {
            let mut requests = self
                .pending
                .lock()
                .map_err(|_| "Input state is unavailable.".to_owned())?;
            let current = requests
                .get(&message_id)
                .ok_or_else(|| "This question is no longer pending.".to_owned())?;
            if current.request_id != request_id {
                return Err("This cancellation belongs to a stale question.".into());
            }
            requests
                .remove(&message_id)
                .ok_or_else(|| "This question is no longer pending.".to_owned())?
        };
        pending
            .sender
            .send(Err("cancelled: user dismissed the question".into()))
            .map_err(|_| "The waiting turn is no longer active.".to_owned())
    }
}

pub async fn request<R: Runtime>(
    app: &AppHandle<R>,
    conversation_id: i64,
    message_id: i64,
    call_id: &str,
    question: String,
    options: Vec<UserInputOption>,
    cancellation: &CancellationToken,
) -> Result<String, String> {
    let requests = app.state::<UserInputRequests>();
    requests
        .request(
            app,
            conversation_id,
            message_id,
            call_id,
            question,
            options,
            cancellation,
        )
        .await
}
