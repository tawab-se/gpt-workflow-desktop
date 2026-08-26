//! Discovery orchestration: what `assemble::resolve` needs from the store
//! and the settings, and how its result is recorded. Shared by the chat
//! command and the Runner's repair path (AGENTS.md section 4: Context is
//! called by the Runner before a request is dispatched, never by the Model
//! layer). SQL stays in `store/`; this module only calls it.

use std::path::Path;
use std::time::Duration;

use tauri::{AppHandle, Emitter};

use super::assemble::{self, Limits, Mode, ResolveRequest, ResolvedContext};
use super::sidecar::Sidecar;
use super::symbol_map;
use crate::logging;
use crate::store::context::{self as store_context, RuleKind};
use crate::store::conversations;
use crate::store::logs::Level;
use crate::store::projects::Project;
use crate::store::settings::GuardSettings;
use crate::store::{Db, StoreError};

/// Pins, excludes, limits, and the sidecar — loaded once per request.
pub struct DiscoveryInputs {
    pub pins: Vec<String>,
    pub excludes: Vec<String>,
    pub custom_denies: Vec<String>,
    pub limits: Limits,
    pub sidecar: Option<Sidecar>,
    pub sidecar_error: Option<String>,
}

impl DiscoveryInputs {
    pub fn load(db: &Db, project: &Project, guards: &GuardSettings) -> Result<Self, StoreError> {
        let pins = db
            .with(|conn| store_context::list_rules_by_kind(conn, project.id, RuleKind::Pin))?
            .into_iter()
            .map(|r| r.pattern)
            .collect();
        let excludes = db
            .with(|conn| store_context::list_rules_by_kind(conn, project.id, RuleKind::Exclude))?
            .into_iter()
            .map(|r| r.pattern)
            .collect();
        let custom_denies = db
            .with(|conn| store_context::list_rules_by_kind(conn, project.id, RuleKind::Deny))?
            .into_iter()
            .map(|r| r.pattern)
            .collect();
        let (sidecar, sidecar_error) = if project.discovery_enabled {
            match Sidecar::locate() {
                Ok(s) => (Some(s), None),
                Err(e) => (None, Some(e.to_string())),
            }
        } else {
            (None, None)
        };
        Ok(Self {
            pins,
            excludes,
            custom_denies,
            limits: limits_from(guards),
            sidecar,
            sidecar_error,
        })
    }

    /// `context_paths` are the files the user explicitly selected for this
    /// message: they take section 15's precedence-1 slot ahead of any
    /// persistent pin, deduplicated, and go through the same denylist and
    /// path gates as everything else.
    pub async fn resolve(
        &self,
        project: &Project,
        message: &str,
        mode: Mode<'_>,
        include_symbol_map: bool,
        context_paths: &[String],
    ) -> ResolvedContext {
        let mut pins: Vec<String> = Vec::with_capacity(context_paths.len() + self.pins.len());
        for path in context_paths.iter().chain(self.pins.iter()) {
            let cleaned = path.trim().replace('\\', "/");
            if !cleaned.is_empty() && !pins.contains(&cleaned) {
                pins.push(cleaned);
            }
        }
        let mut resolved = assemble::resolve(ResolveRequest {
            root: Path::new(&project.root_path),
            message,
            mode,
            pins: &pins,
            excludes: &self.excludes,
            custom_denies: &self.custom_denies,
            discovery_enabled: project.discovery_enabled,
            include_symbol_map,
            sidecar: self.sidecar.clone(),
            limits: self.limits,
        })
        .await;
        if resolved.unavailable.is_none() {
            if let Some(err) = &self.sidecar_error {
                resolved.unavailable = Some(err.clone());
            }
        }
        resolved
    }
}

pub fn limits_from(guards: &GuardSettings) -> Limits {
    Limits {
        max_files: usize::try_from(guards.max_context_files).unwrap_or(20),
        max_tokens: guards.max_context_tokens,
        max_map_tokens: guards.max_map_tokens,
        max_search_results: usize::try_from(guards.max_search_results).unwrap_or(40),
        timeout: Duration::from_secs(guards.discovery_timeout_seconds.max(1) as u64),
    }
}

/// Section 15 mode 1: the symbol map goes with the first message of a
/// conversation and whenever the file set changed since it was last sent.
/// Returns `(due, fingerprint)`.
pub fn symbol_map_due(
    db: &Db,
    project: &Project,
    conversation_id: Option<i64>,
) -> Result<(bool, String), StoreError> {
    if !project.discovery_enabled {
        return Ok((false, String::new()));
    }
    let fingerprint = symbol_map::fingerprint(Path::new(&project.root_path));
    let Some(conversation_id) = conversation_id else {
        return Ok((true, fingerprint));
    };
    let last = db.with(|conn| conversations::symbol_map_hash(conn, conversation_id))?;
    Ok((last.as_deref() != Some(fingerprint.as_str()), fingerprint))
}

/// Writes the `context_selections` rows, logs withheld files and discovery
/// failures (section 15: never silent), and emits `context:resolved` /
/// `context:unavailable`.
#[allow(clippy::too_many_arguments)]
pub fn record_resolution(
    app: &AppHandle,
    db: &Db,
    project: &Project,
    conversation_id: i64,
    message_id: i64,
    run_id: Option<i64>,
    attempt: i64,
    resolved: &ResolvedContext,
) -> Result<(), StoreError> {
    for row in assemble::selection_rows(conversation_id, message_id, run_id, attempt, resolved) {
        db.with(|conn| store_context::record_selection(conn, &row))?;
    }
    for withheld in &resolved.withheld {
        logging::audit(
            db,
            Level::Warn,
            "context",
            "file withheld by Secret protection",
            Some(
                &serde_json::json!({
                    "projectId": project.id,
                    "conversationId": conversation_id,
                    "messageId": message_id,
                    "path": withheld.path,
                    "pattern": withheld.pattern,
                })
                .to_string(),
            ),
        );
    }
    if let Some(reason) = &resolved.unavailable {
        logging::audit(
            db,
            Level::Error,
            "context",
            "discovery unavailable — pinned files only",
            Some(
                &serde_json::json!({
                    "projectId": project.id,
                    "conversationId": conversation_id,
                    "reason": reason,
                })
                .to_string(),
            ),
        );
        app.emit(
            "context:unavailable",
            &serde_json::json!({ "conversationId": conversation_id, "reason": reason }),
        )
        .ok();
    }
    let included = resolved.rows.iter().filter(|r| r.included).count();
    logging::audit(
        db,
        Level::Info,
        "context",
        "context resolved",
        Some(
            &serde_json::json!({
                "projectId": project.id,
                "conversationId": conversation_id,
                "messageId": message_id,
                "included": included,
                "candidates": resolved.rows.len(),
                "tokens": resolved.total_tokens,
                "symbolMap": resolved.symbol_map_included,
                "withheld": resolved.withheld.len(),
                "droppedTracePaths": resolved.dropped_trace_paths,
            })
            .to_string(),
        ),
    );
    app.emit(
        "context:resolved",
        &serde_json::json!({
            "messageId": message_id,
            "fileCount": included,
            "tokens": resolved.total_tokens,
            "withheld": resolved.withheld,
        }),
    )
    .ok();
    Ok(())
}
