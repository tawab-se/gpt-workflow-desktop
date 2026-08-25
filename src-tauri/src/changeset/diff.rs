//! Diff generation with `similar` (AGENTS.md section 5). The frontend
//! renders the diff itself from `old_text`/`new_text` (the Phase 2 W7
//! contract); Rust supplies the texts, the language, and the line counts.
//! Decision C9: counts are computed live from the validated result, never
//! stored.

use serde::Serialize;
use similar::{ChangeTag, TextDiff};

use super::validate::Validation;
use crate::store::changesets::{EditOp, ValidationStatus};

/// Mirrors `FileDiff` in `src/lib/ipc.ts`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiff {
    pub path: String,
    pub op: EditOp,
    pub language: String,
    pub old_text: String,
    pub new_text: String,
    pub additions: i64,
    pub deletions: i64,
}

/// Mirrors `ChangesetFile` in `src/lib/ipc.ts` — what the card lists.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSummary {
    pub path: String,
    pub op: EditOp,
    pub additions: i64,
    pub deletions: i64,
    pub validation_status: ValidationStatus,
    pub reason: Option<String>,
}

pub fn file_diffs(validation: &Validation) -> Vec<FileDiff> {
    validation
        .edits
        .iter()
        .map(|outcome| {
            let new_text = outcome.new_text.clone().unwrap_or_default();
            let (additions, deletions) = line_counts(&outcome.old_text, &new_text);
            FileDiff {
                path: outcome.relative.clone(),
                op: outcome.edit.op(),
                language: language_for(&outcome.relative).to_owned(),
                old_text: outcome.old_text.clone(),
                new_text,
                additions,
                deletions,
            }
        })
        .collect()
}

pub fn file_summaries(validation: &Validation) -> Vec<FileSummary> {
    validation
        .edits
        .iter()
        .map(|outcome| {
            let new_text = outcome.new_text.as_deref().unwrap_or_default();
            let (additions, deletions) = line_counts(&outcome.old_text, new_text);
            FileSummary {
                path: outcome.relative.clone(),
                op: outcome.edit.op(),
                additions,
                deletions,
                validation_status: outcome.status,
                reason: outcome.reason.clone(),
            }
        })
        .collect()
}

fn line_counts(old: &str, new: &str) -> (i64, i64) {
    let diff = TextDiff::from_lines(old, new);
    let mut additions = 0;
    let mut deletions = 0;
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Insert => additions += 1,
            ChangeTag::Delete => deletions += 1,
            ChangeTag::Equal => {}
        }
    }
    (additions, deletions)
}

/// Maps onto the pinned Shiki grammar set in `src/lib/constants.ts`
/// (`DIFF_HIGHLIGHT_LANGS`); anything else renders unhighlighted as `text`.
fn language_for(path: &str) -> &'static str {
    let ext = path.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "ts" | "mts" | "cts" => "ts",
        "tsx" => "tsx",
        "js" | "mjs" | "cjs" => "js",
        "jsx" => "jsx",
        "json" => "json",
        "java" => "java",
        "xml" | "csproj" | "sln" | "props" | "targets" => "xml",
        "html" | "htm" => "html",
        "css" => "css",
        "yaml" | "yml" => "yaml",
        "md" | "markdown" => "markdown",
        "rs" => "rust",
        "cs" => "csharp",
        "toml" => "toml",
        _ => "text",
    }
}
