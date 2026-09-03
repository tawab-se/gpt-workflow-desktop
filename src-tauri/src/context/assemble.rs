//! Assembly and precedence (AGENTS.md section 15; Phase 6 F6/F7/F9/F10).
//!
//! Candidates are merged in this order, highest priority first:
//! pinned → error-trace hits → files touched by the changeset under repair
//! → search results in rank order → the symbol map (whole or not at all).
//! Fill until `max_context_files` or `max_context_tokens` binds; never split
//! a block; every candidate — included or not — becomes a
//! `context_selections` row. A user exclusion beats everything, including
//! an error-trace hit; a pin beats a search rank but never the denylist.
//!
//! Deterministic: the same message against the same tree yields the same
//! set. Rank ties break on path ascending, then start line.
//!
//! This module is database-free: it takes pins and excludes as slices and
//! returns rows for the caller to record. The sidecar is optional — when it
//! is missing or fails, `unavailable` carries the reason and the result is
//! pins (and, in repair, touched files) only. Discovery failing never blocks
//! a message, an apply, or a run.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use super::denylist;
use super::error_trace;
use super::pins::estimate_tokens;
use super::query;
use super::sidecar::{DiscoveryError, Sidecar};
use super::symbol_map::{self, SymbolMap};
use crate::changeset::paths;
use crate::store::context::{ExcludedReason, NewSelection, SelectionSource};

/// The symbol map's row path — it is one block, not a file.
pub const SYMBOL_MAP_PATH: &str = "(symbol map)";

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_files: usize,
    pub max_tokens: i64,
    pub max_map_tokens: i64,
    pub max_search_results: usize,
    pub timeout: Duration,
}

pub enum Mode<'a> {
    Chat,
    AgentChat,
    Repair {
        excerpt: &'a str,
        touched: &'a [String],
    },
    AgentRepair {
        excerpt: &'a str,
        touched: &'a [String],
    },
}

pub struct ResolveRequest<'a> {
    pub root: &'a Path,
    pub message: &'a str,
    pub mode: Mode<'a>,
    pub pins: &'a [String],
    pub excludes: &'a [String],
    pub custom_denies: &'a [String],
    pub discovery_enabled: bool,
    pub include_symbol_map: bool,
    pub sidecar: Option<Sidecar>,
    pub limits: Limits,
}

/// One candidate's fate — always recorded.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextRow {
    pub path: String,
    pub source: SelectionSource,
    pub rank_score: Option<f64>,
    pub token_count: i64,
    pub included: bool,
    pub excluded_reason: Option<ExcludedReason>,
    pub denylist_pattern: Option<String>,
    pub lines: Option<(i64, i64)>,
}

/// One included block, ready for the prompt.
#[derive(Debug, Clone)]
pub struct ContextBlock {
    pub path: String,
    pub text: String,
    pub lines: Option<(i64, i64)>,
    pub source: SelectionSource,
}

impl ContextBlock {
    /// The block's heading in the prompt: the path, plus the line range when
    /// it is a block rather than the whole file.
    pub fn label(&self) -> String {
        match self.lines {
            Some((start, end)) => format!("{} (lines {start}–{end})", self.path),
            None => self.path.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Withheld {
    pub path: String,
    pub pattern: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedContext {
    #[serde(skip)]
    pub blocks: Vec<ContextBlock>,
    pub rows: Vec<ContextRow>,
    #[serde(skip)]
    pub symbol_map: Option<String>,
    pub symbol_map_tokens: i64,
    pub symbol_map_included: bool,
    pub total_tokens: i64,
    pub withheld: Vec<Withheld>,
    /// Set when the sidecar was needed and could not be used (F10).
    pub unavailable: Option<String>,
    /// Error-trace references that did not resolve inside the root.
    pub dropped_trace_paths: usize,
}

struct Candidate {
    path: String,
    source: SelectionSource,
    rank_score: Option<f64>,
    lines: Option<(i64, i64)>,
    /// `None` means "read the whole file".
    text: Option<String>,
}

pub async fn resolve(req: ResolveRequest<'_>) -> ResolvedContext {
    let mut out = ResolvedContext {
        blocks: Vec::new(),
        rows: Vec::new(),
        symbol_map: None,
        symbol_map_tokens: 0,
        symbol_map_included: false,
        total_tokens: 0,
        withheld: Vec::new(),
        unavailable: None,
        dropped_trace_paths: 0,
    };

    let mut candidates: Vec<Candidate> = Vec::new();

    // 1. Pinned — whole files.
    for pin in req.pins {
        candidates.push(Candidate {
            path: pin.clone(),
            source: SelectionSource::Pinned,
            rank_score: None,
            lines: None,
            text: None,
        });
    }

    let sidecar = if req.discovery_enabled {
        req.sidecar.as_ref()
    } else {
        None
    };
    let mut sidecar_failed: Option<DiscoveryError> = None;

    // 2. Error-trace hits (repair only) — whole enclosing blocks, or the
    //    whole file when the engine is unavailable.
    let mut trace_paths: Vec<String> = Vec::new();
    if let Mode::Repair { excerpt, .. } | Mode::AgentRepair { excerpt, .. } = req.mode {
        let parsed = error_trace::parse(excerpt, req.root);
        out.dropped_trace_paths = parsed.dropped;
        trace_paths = parsed.hits.iter().map(|h| h.path.clone()).collect();

        let mut extracted = false;
        if let Some(sidecar) = sidecar {
            let targets: Vec<String> = parsed
                .hits
                .iter()
                .map(|h| match h.line {
                    Some(line) => format!("{}:{line}", h.path),
                    None => h.path.clone(),
                })
                .collect();
            match sidecar
                .extract(req.root, &targets, req.limits.timeout)
                .await
            {
                Ok(hits) => {
                    extracted = true;
                    for hit in hits {
                        if let Some(relative) = relative_to(req.root, &hit.file) {
                            candidates.push(Candidate {
                                path: relative,
                                source: SelectionSource::ErrorTrace,
                                rank_score: None,
                                lines: Some((hit.start, hit.end)),
                                text: Some(hit.code),
                            });
                        }
                    }
                }
                Err(err) => sidecar_failed = Some(err),
            }
        }
        if !extracted {
            for hit in &parsed.hits {
                candidates.push(Candidate {
                    path: hit.path.clone(),
                    source: SelectionSource::ErrorTrace,
                    rank_score: None,
                    lines: None,
                    text: None,
                });
            }
        }
    }

    // 3. Files touched by the changeset under repair — whole files.
    if let Mode::Repair { touched, .. } | Mode::AgentRepair { touched, .. } = req.mode {
        for path in touched {
            candidates.push(Candidate {
                path: path.clone(),
                source: SelectionSource::Changeset,
                rank_score: None,
                lines: None,
                text: None,
            });
        }
    }

    // 4. Search results, rank order (ties: path, then start line).
    let mut search_hit_paths: Vec<String> = Vec::new();
    if !matches!(req.mode, Mode::AgentChat | Mode::AgentRepair { .. }) {
        if let (Some(sidecar), None) = (sidecar, &sidecar_failed) {
            let terms = match req.mode {
                Mode::Chat => query::build(req.message),
                Mode::Repair { excerpt, .. } => {
                    query::for_repair(excerpt, &trace_paths, req.message)
                }
                Mode::AgentChat | Mode::AgentRepair { .. } => Vec::new(),
            };
            if !terms.is_empty() {
                let q = query::join(&terms);
                match sidecar
                    .search(
                        req.root,
                        &q,
                        req.limits.max_search_results,
                        req.limits.timeout,
                    )
                    .await
                {
                    Ok(mut hits) => {
                        hits.sort_by(|a, b| {
                            b.score
                                .partial_cmp(&a.score)
                                .unwrap_or(std::cmp::Ordering::Equal)
                                .then_with(|| a.file.cmp(&b.file))
                                .then_with(|| a.start.cmp(&b.start))
                        });
                        for (index, hit) in hits.into_iter().enumerate() {
                            let Some(relative) = relative_to(req.root, &hit.file) else {
                                continue;
                            };
                            if !search_hit_paths.contains(&relative) {
                                search_hit_paths.push(relative.clone());
                            }
                            candidates.push(Candidate {
                                path: relative,
                                source: SelectionSource::Search,
                                // Rank position is what the UI shows; the raw
                                // score is kept for the log.
                                rank_score: Some(if hit.score > 0.0 {
                                    hit.score
                                } else {
                                    -(index as f64)
                                }),
                                lines: Some((hit.start, hit.end)),
                                text: Some(hit.code),
                            });
                        }
                    }
                    Err(err) => sidecar_failed = Some(err),
                }
            }
        }
    }

    if let Some(err) = &sidecar_failed {
        out.unavailable = Some(err.to_string());
    } else if req.discovery_enabled && req.sidecar.is_none() {
        out.unavailable = Some("the discovery engine is not installed".to_owned());
    }

    // --- Fill, in order, under the limits -------------------------------
    let mut seen: HashSet<String> = HashSet::new();
    let mut total_tokens: i64 = 0;
    let mut included_files: usize = 0;
    let mut included_paths: HashSet<String> = HashSet::new();

    for candidate in candidates {
        let key = match candidate.lines {
            Some((s, e)) => format!("{}#{s}-{e}", candidate.path),
            None => candidate.path.clone(),
        };
        if !seen.insert(key) {
            continue;
        }
        // A whole file already included makes any block of it redundant.
        if candidate.lines.is_some() && included_paths.contains(&candidate.path) {
            continue;
        }

        let mut row = ContextRow {
            path: candidate.path.clone(),
            source: candidate.source,
            rank_score: candidate.rank_score,
            token_count: 0,
            included: false,
            excluded_reason: None,
            denylist_pattern: None,
            lines: candidate.lines,
        };

        let resolved = match paths::resolve(req.root, &candidate.path) {
            Ok(r) if r.absolute.is_file() => r,
            _ => {
                row.excluded_reason = Some(ExcludedReason::Unreadable);
                out.rows.push(row);
                continue;
            }
        };
        row.path = resolved.relative.clone();

        let text = match candidate.text {
            Some(text) => text,
            // Read on a blocking thread: this loop runs inside an async
            // command, and a synchronous read per candidate held the runtime
            // for the whole assembly — on Windows enough to delay the send and
            // stall the activity events waiting behind it.
            None => {
                let path = resolved.absolute.clone();
                match tokio::task::spawn_blocking(move || std::fs::read(&path)).await {
                    Ok(Ok(bytes)) => String::from_utf8_lossy(&bytes).into_owned(),
                    _ => {
                        row.excluded_reason = Some(ExcludedReason::Unreadable);
                        out.rows.push(row);
                        continue;
                    }
                }
            }
        };

        match denylist::prompt_denial(&resolved.relative, &text, req.excludes, req.custom_denies) {
            Some(denylist::PromptDenial::UserExcluded) => {
                row.excluded_reason = Some(ExcludedReason::UserExcluded);
                out.rows.push(row);
                continue;
            }
            Some(denylist::PromptDenial::Secret(pattern)) => {
                row.excluded_reason = Some(ExcludedReason::Denylisted);
                row.denylist_pattern = Some(pattern.clone());
                out.withheld.push(Withheld {
                    path: resolved.relative.clone(),
                    pattern,
                });
                out.rows.push(row);
                continue;
            }
            None => {}
        }

        let tokens = estimate_tokens(&text);
        row.token_count = tokens;

        if included_files >= req.limits.max_files {
            row.excluded_reason = Some(ExcludedReason::OverFileLimit);
            out.rows.push(row);
            continue;
        }
        if total_tokens + tokens > req.limits.max_tokens {
            row.excluded_reason = Some(ExcludedReason::OverTokenLimit);
            out.rows.push(row);
            continue;
        }

        total_tokens += tokens;
        included_files += 1;
        if candidate.lines.is_none() {
            included_paths.insert(resolved.relative.clone());
        }
        row.included = true;
        out.rows.push(row);
        out.blocks.push(ContextBlock {
            path: resolved.relative,
            text,
            lines: candidate.lines,
            source: candidate.source,
        });
    }

    // 5. The symbol map — trimmed last, whole or not at all.
    if req.include_symbol_map {
        if let (Some(sidecar), None) = (sidecar, &sidecar_failed) {
            let files = symbol_map::candidate_files(req.root, &search_hit_paths).await;
            let remaining = (req.limits.max_tokens - total_tokens).max(0);
            let budget = req.limits.max_map_tokens.min(remaining);
            match symbol_map::build(sidecar, req.root, &files, budget, req.limits.timeout).await {
                Ok(Some(SymbolMap { text, tokens, .. })) => {
                    total_tokens += tokens;
                    out.symbol_map_tokens = tokens;
                    out.symbol_map_included = true;
                    out.symbol_map = Some(text);
                    out.rows.push(ContextRow {
                        path: SYMBOL_MAP_PATH.to_owned(),
                        source: SelectionSource::SymbolMap,
                        rank_score: None,
                        token_count: tokens,
                        included: true,
                        excluded_reason: None,
                        denylist_pattern: None,
                        lines: None,
                    });
                }
                Ok(None) => {
                    out.rows.push(ContextRow {
                        path: SYMBOL_MAP_PATH.to_owned(),
                        source: SelectionSource::SymbolMap,
                        rank_score: None,
                        token_count: 0,
                        included: false,
                        excluded_reason: Some(ExcludedReason::OverTokenLimit),
                        denylist_pattern: None,
                        lines: None,
                    });
                }
                Err(err) => {
                    if out.unavailable.is_none() {
                        out.unavailable = Some(err.to_string());
                    }
                }
            }
        }
    }

    out.total_tokens = total_tokens;
    out
}

fn relative_to(root: &Path, absolute: &str) -> Option<String> {
    let path = PathBuf::from(absolute);
    let canonical_root = root.canonicalize().ok()?;
    let rel = path
        .strip_prefix(&canonical_root)
        .or_else(|_| path.strip_prefix(root))
        .ok()?;
    let rel = rel.to_string_lossy().replace('\\', "/");
    if rel.is_empty() {
        None
    } else {
        Some(rel)
    }
}

/// Rows for `record_selection` — every candidate, included or not.
pub fn selection_rows<'a>(
    conversation_id: i64,
    message_id: i64,
    run_id: Option<i64>,
    attempt: i64,
    resolved: &'a ResolvedContext,
) -> Vec<NewSelection<'a>> {
    resolved
        .rows
        .iter()
        .map(|row| NewSelection {
            conversation_id,
            message_id,
            run_id,
            attempt,
            path: &row.path,
            source: row.source,
            rank_score: row.rank_score,
            token_count: row.token_count,
            included: row.included,
            excluded_reason: row.excluded_reason,
            denylist_pattern: row.denylist_pattern.as_deref(),
        })
        .collect()
}
