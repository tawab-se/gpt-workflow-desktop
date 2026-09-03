//! File listing and Phase 2's context resolution (pinned files only —
//! automatic discovery is Phase 6). AGENTS.md section 15/section 4: this
//! module is business logic, not `store/` (it touches the filesystem, not
//! the database) and not `ipc/` (it is not a thin command handler).

use std::fs;
use std::path::Path;

use ignore::WalkBuilder;
use serde::Serialize;

use crate::constants::{MAX_CONTEXT_FILES, MAX_CONTEXT_TOKENS};
use crate::context::denylist;
use crate::store::context::{ExcludedReason, NewSelection, SelectionSource};

const MAX_LISTED_FILES: usize = 5_000;

/// One project-relative candidate, flagged rather than hidden if denylisted
/// (W3) so the UI can say why it cannot be pinned.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFile {
    pub path: String,
    pub denylisted: bool,
    pub denylist_pattern: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFileMetadata {
    pub path: String,
    pub extension: Option<String>,
    pub size_bytes: u64,
    pub denylist_pattern: Option<&'static str>,
}

/// A gitignore-aware walk of the project, capped at `MAX_LISTED_FILES`,
/// project-relative paths, substring-matched on `query` (case-insensitive).
pub fn list_project_files(root: &Path, query: &str) -> Vec<ProjectFile> {
    list_project_file_metadata(root, query, None, &[], MAX_LISTED_FILES)
        .into_iter()
        .map(|file| ProjectFile {
            path: file.path,
            denylisted: file.denylist_pattern.is_some(),
            denylist_pattern: file.denylist_pattern,
        })
        .collect()
}

/// Shared deterministic walker used by the Files dialog and the bounded Agent
/// listing tool. The caller is responsible for validating `path_prefix` and
/// applying project-specific exclusion/deny rules.
pub fn list_project_file_metadata(
    root: &Path,
    query: &str,
    path_prefix: Option<&str>,
    extensions: &[String],
    max_results: usize,
) -> Vec<ProjectFileMetadata> {
    let query_lower = query.to_lowercase();
    let extensions = extensions
        .iter()
        .map(|value| value.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>();
    let mut out = Vec::new();

    // See `context::skip`: pruned by name so a project without a
    // `.gitignore` does not pay for its dependency tree.
    let mut builder = WalkBuilder::new(root);
    builder.hidden(false).git_ignore(true).git_exclude(true);
    let walker = crate::context::skip::configure(&mut builder).build();

    for entry in walker {
        if out.len() >= MAX_LISTED_FILES {
            break;
        }
        let Ok(entry) = entry else { continue };
        if entry.file_type().is_none_or(|ft| !ft.is_file()) {
            continue;
        }
        let Ok(relative) = entry.path().strip_prefix(root) else {
            continue;
        };
        let path = relative.to_string_lossy().replace('\\', "/");

        if path_prefix
            .is_some_and(|prefix| path != prefix && !path.starts_with(&format!("{prefix}/")))
        {
            continue;
        }

        if !query_lower.is_empty() && !path.to_lowercase().contains(&query_lower) {
            continue;
        }

        let extension = relative
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase);
        if !extensions.is_empty()
            && !extension
                .as_ref()
                .is_some_and(|value| extensions.contains(value))
        {
            continue;
        }

        let denylist_pattern = denylist::matching_pattern(&path);
        out.push(ProjectFileMetadata {
            path,
            extension,
            size_bytes: entry.metadata().map(|value| value.len()).unwrap_or(0),
            denylist_pattern,
        });
    }

    out.sort_by(|a, b| a.path.cmp(&b.path));
    out.truncate(max_results.min(MAX_LISTED_FILES));
    out
}

/// chars/4 (documented as a stand-in — Phase 7 may replace it).
pub fn estimate_tokens(content: &str) -> i64 {
    (content.chars().count() as i64 / 4).max(1)
}

/// One resolved file, ready to be recorded and (if included) sent.
pub struct ResolvedFile {
    pub path: String,
    pub content: String,
    pub token_count: i64,
}

/// The outcome of resolving one candidate path — always recorded to
/// `context_selections`, whether or not it ends up included (section 6:
/// "written even when a file is excluded").
pub struct ResolutionRow {
    pub path: String,
    pub included: bool,
    pub token_count: i64,
    pub excluded_reason: Option<ExcludedReason>,
    pub denylist_pattern: Option<&'static str>,
}

pub struct ResolvedContext {
    pub files: Vec<ResolvedFile>,
    pub rows: Vec<ResolutionRow>,
}

/// Phase 2's `resolve_context`: pinned files, denylist re-checked, each read
/// and token-counted, stopped at `MAX_CONTEXT_FILES` / `MAX_CONTEXT_TOKENS`,
/// dropping whole files lowest-pinned-last (i.e. the files pinned earliest
/// are kept; a file pinned later that would exceed the ceiling is dropped
/// whole, never truncated mid-file).
pub fn resolve_pinned(root: &Path, pinned_paths: &[String]) -> ResolvedContext {
    let mut files = Vec::new();
    let mut rows = Vec::new();
    let mut total_tokens: usize = 0;

    for path in pinned_paths {
        if let Some(pattern) = denylist::matching_pattern(path) {
            rows.push(ResolutionRow {
                path: path.clone(),
                included: false,
                token_count: 0,
                excluded_reason: Some(ExcludedReason::Denylisted),
                denylist_pattern: Some(pattern),
            });
            continue;
        }

        if files.len() >= MAX_CONTEXT_FILES {
            rows.push(ResolutionRow {
                path: path.clone(),
                included: false,
                token_count: 0,
                excluded_reason: Some(ExcludedReason::OverFileLimit),
                denylist_pattern: None,
            });
            continue;
        }

        let full_path = root.join(path);
        let content = match read_within_root(root, &full_path) {
            Some(content) => content,
            None => {
                rows.push(ResolutionRow {
                    path: path.clone(),
                    included: false,
                    token_count: 0,
                    excluded_reason: Some(ExcludedReason::Unreadable),
                    denylist_pattern: None,
                });
                continue;
            }
        };

        let token_count = estimate_tokens(&content) as usize;
        if total_tokens + token_count > MAX_CONTEXT_TOKENS {
            rows.push(ResolutionRow {
                path: path.clone(),
                included: false,
                token_count: token_count as i64,
                excluded_reason: Some(ExcludedReason::OverTokenLimit),
                denylist_pattern: None,
            });
            continue;
        }

        total_tokens += token_count;
        rows.push(ResolutionRow {
            path: path.clone(),
            included: true,
            token_count: token_count as i64,
            excluded_reason: None,
            denylist_pattern: None,
        });
        files.push(ResolvedFile {
            path: path.clone(),
            content,
            token_count: token_count as i64,
        });
    }

    ResolvedContext { files, rows }
}

/// Re-validates the path resolves inside `root` (the same canonicalisation
/// rule as section 9) before reading — a denylist check on the string is not
/// a path-safety check, and section 22 never trusts one without the other.
fn read_within_root(root: &Path, full_path: &Path) -> Option<String> {
    let canonical_root = root.canonicalize().ok()?;
    let canonical_file = full_path.canonicalize().ok()?;
    if !canonical_file.starts_with(&canonical_root) {
        return None;
    }
    fs::read_to_string(canonical_file).ok()
}

/// Builds the `NewSelection` rows for `record_selection`, from a resolved
/// context. Kept separate from `resolve_pinned` so the pure resolution logic
/// has no database types in its signature.
pub fn selection_rows<'a>(
    conversation_id: i64,
    message_id: i64,
    resolved: &'a ResolvedContext,
) -> Vec<NewSelection<'a>> {
    resolved
        .rows
        .iter()
        .map(|row| NewSelection {
            conversation_id,
            message_id,
            run_id: None,
            attempt: 0,
            path: &row.path,
            source: SelectionSource::Pinned,
            rank_score: None,
            token_count: row.token_count,
            included: row.included,
            excluded_reason: row.excluded_reason,
            denylist_pattern: row.denylist_pattern,
        })
        .collect()
}
