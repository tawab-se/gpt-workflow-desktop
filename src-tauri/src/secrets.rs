//! API key storage and log redaction.
//!
//! AGENTS.md sections 21 and 22: the key lives only in the OS credential store,
//! is never written to SQLite, never logged, and never returned to the frontend.
//! There is no `get_api_key`; `has_api_key` returns a boolean.

use std::collections::HashSet;
use std::sync::{OnceLock, RwLock};

use keyring::Entry;

use crate::constants::KEYRING_SERVICE;

/// What a redacted secret is replaced with. Deliberately visible: section 18
/// forbids logging the key, not acknowledging that one was present.
pub const REDACTED: &str = "[REDACTED]";

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("could not reach the OS credential store: {0}")]
    Keyring(#[from] keyring::Error),
}

/// Secrets seen this process, redacted from anything written to a log.
///
/// This covers values set during the session. The `sk-` heuristic below covers
/// keys that arrive from elsewhere — a provider error message quoting the key
/// back, for instance — so the two together do not depend on registration
/// having happened.
fn registry() -> &'static RwLock<HashSet<String>> {
    static REGISTRY: OnceLock<RwLock<HashSet<String>>> = OnceLock::new();
    REGISTRY.get_or_init(|| RwLock::new(HashSet::new()))
}

/// Record a value that must never appear in a log.
pub fn register_secret(value: &str) {
    if value.trim().is_empty() {
        return;
    }
    if let Ok(mut set) = registry().write() {
        set.insert(value.to_owned());
    }
}

/// Remove every known secret and every token that looks like an API key.
///
/// Applied at the single log write path in `store::logs::append` rather than
/// trusted to each caller, because a redaction that depends on discipline is
/// not a control.
pub fn redact(text: &str) -> String {
    let mut out = text.to_owned();
    if let Ok(set) = registry().read() {
        for secret in set.iter() {
            if out.contains(secret.as_str()) {
                out = out.replace(secret.as_str(), REDACTED);
            }
        }
    }
    redact_key_shaped_tokens(&out)
}

/// Replace anything shaped like a provider key, whether or not it was registered.
fn redact_key_shaped_tokens(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut token = String::new();

    for ch in text.chars() {
        if ch.is_alphanumeric() || ch == '-' || ch == '_' {
            token.push(ch);
        } else {
            flush_token(&mut token, &mut out);
            out.push(ch);
        }
    }
    flush_token(&mut token, &mut out);
    out
}

fn flush_token(token: &mut String, out: &mut String) {
    if looks_like_api_key(token) {
        out.push_str(REDACTED);
    } else {
        out.push_str(token);
    }
    token.clear();
}

fn looks_like_api_key(token: &str) -> bool {
    token.len() >= 20 && (token.starts_with("sk-") || token.starts_with("sk_"))
}

fn entry(account: &str) -> Result<Entry, SecretError> {
    Ok(Entry::new(KEYRING_SERVICE, account)?)
}

/// Store the key for a provider account. The value never returns to the caller.
pub fn set_api_key(account: &str, key: &str) -> Result<(), SecretError> {
    entry(account)?.set_password(key)?;
    register_secret(key);
    Ok(())
}

/// Whether a key is stored, without exposing it.
pub fn has_api_key(account: &str) -> Result<bool, SecretError> {
    match entry(account)?.get_password() {
        Ok(existing) => {
            // Registering here means a key set in an earlier session is still
            // redacted from this session's logs.
            register_secret(&existing);
            Ok(true)
        }
        Err(keyring::Error::NoEntry) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Remove the key. Absence is success, not an error.
pub fn clear_api_key(account: &str) -> Result<(), SecretError> {
    match entry(account)?.delete_credential() {
        Ok(()) => Ok(()),
        Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Read the key value for an outbound provider request.
///
/// Deliberately not a `#[tauri::command]` and not exported from `ipc/` —
/// section 21 forbids a `get_api_key` command reaching the frontend, not
/// Rust-internal code reading its own keyring entry to build a request. The
/// caller (`model::openai`) reads this immediately before the HTTP call and
/// does not hold it in a struct that could be logged.
pub fn read_api_key(account: &str) -> Result<Option<String>, SecretError> {
    match entry(account)?.get_password() {
        Ok(key) => {
            register_secret(&key);
            Ok(Some(key))
        }
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.into()),
    }
}
