//! Tracks the `CancellationToken` for each in-flight streamed message
//! (AGENTS.md section 19: `cancel_message`), held in Tauri managed state.

use std::collections::HashMap;
use std::sync::Mutex;

use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub struct InflightMessages {
    tokens: Mutex<HashMap<i64, CancellationToken>>,
}

impl InflightMessages {
    pub fn register(&self, message_id: i64) -> CancellationToken {
        let token = CancellationToken::new();
        if let Ok(mut map) = self.tokens.lock() {
            map.insert(message_id, token.clone());
        }
        token
    }

    /// Registers an existing token under a second message id — the reformat
    /// reply (decision C6) streams into a new row but shares the first
    /// call's cancellation, so Stop works whichever id the UI holds.
    pub fn register_alias(&self, message_id: i64, token: &CancellationToken) {
        if let Ok(mut map) = self.tokens.lock() {
            map.insert(message_id, token.clone());
        }
    }

    pub fn cancel(&self, message_id: i64) {
        if let Ok(mut map) = self.tokens.lock() {
            if let Some(token) = map.remove(&message_id) {
                token.cancel();
            }
        }
    }

    pub fn finish(&self, message_id: i64) {
        if let Ok(mut map) = self.tokens.lock() {
            map.remove(&message_id);
        }
    }
}
