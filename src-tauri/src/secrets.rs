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
    // Two shapes the token pass cannot see, because it splits on the very
    // characters they are made of: a connection string is broken at `:` and
    // `/`, and a PEM header at its spaces. Both are handled per line first.
    let out = redact_lines(&out);
    redact_key_shaped_tokens(&out)
}

/// Redact whole lines whose shape only reads as a secret intact.
fn redact_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split_inclusive('\n').enumerate() {
        let _ = index;
        let trimmed = line.trim_end_matches(['\n', '\r']);
        let tail = &line[trimmed.len()..];
        if trimmed.contains("-----BEGIN") {
            // The header names the key type; the body is what must not survive.
            out.push_str(REDACTED);
            out.push_str(tail);
        } else if let Some(cleaned) = redact_url_credentials(trimmed) {
            out.push_str(&cleaned);
            out.push_str(tail);
        } else {
            out.push_str(line);
        }
    }
    out
}

/// Replace the userinfo of any `scheme://user:password@host` in a line.
///
/// Only the credential is removed, so the host and path stay readable — a
/// failing build's connection error is still diagnosable without the password.
fn redact_url_credentials(line: &str) -> Option<String> {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    let mut found = false;
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        let authority_end = after
            .find(['/', '?', '#', ' ', '"', '\''])
            .unwrap_or(after.len());
        let authority = &after[..authority_end];
        match authority.split_once('@') {
            Some((userinfo, host)) if userinfo.contains(':') && !host.is_empty() => {
                out.push_str(before);
                out.push_str(REDACTED);
                out.push('@');
                out.push_str(host);
                found = true;
            }
            _ => {
                out.push_str(before);
                out.push_str(authority);
            }
        }
        rest = &after[authority_end..];
    }
    if found {
        out.push_str(rest);
        Some(out)
    } else {
        None
    }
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

/// Credential shapes worth redacting on sight, for a secret that was never
/// registered — a provider quoting a key back in an error, or a build command
/// echoing its environment.
///
/// Case-sensitive prefixes, because every one of these formats is issued in a
/// fixed case and lowercasing would match ordinary prose.
const KEY_PREFIXES: &[&str] = &[
    "sk-",         // OpenAI, Anthropic
    "sk_",         // Stripe secret
    "rk_",         // Stripe restricted
    "pk_live_",    // Stripe live publishable
    "AKIA",        // AWS access key id
    "ASIA",        // AWS temporary
    "ghp_",        // GitHub personal
    "gho_",        // GitHub OAuth
    "ghs_",        // GitHub server
    "github_pat_", // GitHub fine-grained
    "glpat-",      // GitLab
    "xoxb-",       // Slack bot
    "xoxp-",       // Slack user
    "xoxa-",       // Slack app
    "AIza",        // Google API
    "ya29.",       // Google OAuth
    "dop_v1_",     // DigitalOcean
    "shpat_",      // Shopify
    "npm_",        // npm automation
    "hf_",         // Hugging Face
    "eyJ",         // a JWT's base64 header
];

/// Whether a token is shaped like a credential.
///
/// Length alone is not enough — a git OID and a base64 asset are both long and
/// harmless — so a known issuer prefix is required. A URL carrying userinfo is
/// caught separately because its secret is in the middle, not the start.
fn looks_like_api_key(token: &str) -> bool {
    if token.len() < 20 {
        return url_with_credentials(token);
    }
    KEY_PREFIXES.iter().any(|prefix| token.starts_with(prefix))
        || token.starts_with("-----BEGIN")
        || url_with_credentials(token)
}

/// A connection string carrying a password, e.g. `postgres://u:pw@host/db`.
///
/// The whole token is redacted rather than the password alone: a host is not
/// worth the risk of a partial match leaving the credential in place.
fn url_with_credentials(token: &str) -> bool {
    let Some((scheme, rest)) = token.split_once("://") else {
        return false;
    };
    if scheme.is_empty() || scheme.len() > 32 {
        return false;
    }
    // Userinfo ends at the first `@`, and only counts before the path.
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    authority
        .split_once('@')
        .is_some_and(|(userinfo, host)| userinfo.contains(':') && !host.is_empty())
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

#[cfg(test)]
mod redaction_tests {
    use super::*;

    /// The heuristic is the last defence for a secret that was never
    /// registered — a provider quoting a key back, or a build echoing its
    /// environment. It used to recognise only `sk-`.
    #[test]
    fn common_credential_formats_are_redacted() {
        for secret in [
            "sk-proj-abcdefghijklmnopqrstuvwxyz",
            "AKIAIOSFODNN7EXAMPLE1234",
            "ghp_abcdefghijklmnopqrstuvwxyz1234",
            "github_pat_11ABCDEFG0abcdefghijkl",
            "glpat-abcdefghijklmnopqrst",
            "xoxb-123456789012-abcdefghijkl",
            "AIzaSyA1234567890abcdefghijklmnop",
            "dop_v1_abcdefghijklmnopqrstuvwxyz",
        ] {
            let line = format!("error: rejected token {secret}");
            let out = redact(&line);
            assert!(!out.contains(secret), "{secret} survived: {out}");
            assert!(out.contains(REDACTED), "{out}");
        }
    }

    #[test]
    fn a_connection_string_password_is_redacted() {
        let out = redact("DATABASE_URL=postgres://admin:s3cretpw@db.internal:5432/app");
        assert!(!out.contains("s3cretpw"), "{out}");
    }

    #[test]
    fn a_private_key_header_is_redacted() {
        let out = redact("-----BEGIN RSA PRIVATE KEY-----MIIEowIBAAK");
        assert!(out.contains(REDACTED), "{out}");
    }

    /// Over-redaction is its own failure: a build log full of `[redacted]` is
    /// useless for a repair, and a git OID is long but harmless.
    #[test]
    fn ordinary_output_is_left_alone() {
        for benign in [
            "Compiled successfully in 3.2s",
            "at Server.listen (node:net:2067:7)",
            "493d716f8a1c4e2b9d0f7a6c5e3b1d8f9a2c4e60",
            "https://api.example.test/v1/things?page=2",
            "src/components/layout/Header.tsx",
        ] {
            let out = redact(benign);
            assert_eq!(out, benign, "redacted something harmless");
        }
    }
}
