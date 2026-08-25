//! Validation against the working tree. AGENTS.md section 9's rules, run
//! before the diff is shown and again immediately before writing.
//!
//! Edits are validated in order against an in-memory overlay of the tree,
//! so a second edit to the same file sees the first one's result — the same
//! order `apply` writes in. The outcome carries the computed new text, so
//! `diff` and `apply` never recompute a patch differently from what was
//! validated.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::paths::{self, PathEscape};
use super::schema::{Changeset, Edit, PatchBlock};
use crate::store::changesets::ValidationStatus;

#[derive(Debug, Clone)]
pub struct EditOutcome {
    pub edit: Edit,
    /// Normalised project-relative path, or the model's raw string when the
    /// path was rejected.
    pub relative: String,
    /// Where on disk the edit resolves; `None` when the path was rejected.
    pub absolute: Option<PathBuf>,
    pub status: ValidationStatus,
    /// Human-readable failure, in the words sent back to the model.
    pub reason: Option<String>,
    /// Current on-disk text (empty for a `create` or a missing file).
    pub old_text: String,
    /// Text after the edit — `None` for `delete` or an invalid edit.
    pub new_text: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Validation {
    pub edits: Vec<EditOutcome>,
    pub all_valid: bool,
    /// Every failure, one line each, for the reformat request and the card.
    pub reasons: Vec<String>,
}

/// `None` in the overlay means "does not exist" (deleted, or never did).
type Overlay = HashMap<String, Option<String>>;

/// Where a file's current text comes from: `(relative, absolute)` →
/// content, or `None` when it does not exist. The working tree for a
/// proposal; a checkpoint for an applied changeset's Diff tab.
pub type TextSource<'a> = &'a dyn Fn(&str, &Path) -> Option<String>;

/// Validation against the working tree — the section 9 default.
pub fn validate(root: &Path, changeset: &Changeset) -> Validation {
    validate_with(root, changeset, &disk_text)
}

pub fn validate_with(root: &Path, changeset: &Changeset, source: TextSource<'_>) -> Validation {
    let mut outcomes = Vec::with_capacity(changeset.edits.len());
    let mut reasons = Vec::new();
    let mut overlay: Overlay = HashMap::new();

    if changeset.edits.is_empty() {
        reasons.push("the changeset contains no edits".to_owned());
    }

    for edit in &changeset.edits {
        let outcome = validate_one(root, edit, &mut overlay, source);
        if let Some(reason) = &outcome.reason {
            reasons.push(reason.clone());
        }
        outcomes.push(outcome);
    }

    let all_valid =
        !changeset.edits.is_empty() && outcomes.iter().all(|o| o.status == ValidationStatus::Valid);

    Validation {
        edits: outcomes,
        all_valid,
        reasons,
    }
}

fn validate_one(
    root: &Path,
    edit: &Edit,
    overlay: &mut Overlay,
    source: TextSource<'_>,
) -> EditOutcome {
    let resolved = match paths::resolve(root, edit.path()) {
        Ok(r) => r,
        Err(escape) => return rejected(edit, escape),
    };

    let current = current_text(&resolved.relative, &resolved.absolute, overlay, source);
    let exists = current.is_some();
    let old_text = current.clone().unwrap_or_default();

    let (status, reason, new_text) = match edit {
        Edit::Create { content, .. } => {
            if exists {
                fail(
                    ValidationStatus::FileExists,
                    format!(
                        "{}: cannot create — the file already exists",
                        resolved.relative
                    ),
                )
            } else {
                (ValidationStatus::Valid, None, Some(content.clone()))
            }
        }
        Edit::Replace { content, .. } => {
            if exists {
                (ValidationStatus::Valid, None, Some(content.clone()))
            } else {
                missing(&resolved.relative, "replace")
            }
        }
        Edit::Delete { .. } => {
            if exists {
                (ValidationStatus::Valid, None, None)
            } else {
                missing(&resolved.relative, "delete")
            }
        }
        Edit::Patch { blocks, .. } => match current {
            None => missing(&resolved.relative, "patch"),
            Some(text) => apply_blocks(&resolved.relative, &text, blocks),
        },
    };

    // Feed the overlay so a later edit to the same path sees this result.
    let next = match (status, edit) {
        (ValidationStatus::Valid, Edit::Delete { .. }) => Some(None),
        (ValidationStatus::Valid, _) => Some(new_text.clone()),
        _ => None,
    };
    if let Some(value) = next {
        overlay.insert(resolved.relative.clone(), value);
    }

    EditOutcome {
        edit: edit.clone(),
        relative: resolved.relative,
        absolute: Some(resolved.absolute),
        status,
        reason,
        old_text,
        new_text,
    }
}

/// Section 9: each `search` must occur exactly once; blocks apply in order,
/// each against the result of the previous.
fn apply_blocks(
    relative: &str,
    text: &str,
    blocks: &[PatchBlock],
) -> (ValidationStatus, Option<String>, Option<String>) {
    if blocks.is_empty() {
        return fail(
            ValidationStatus::NoMatch,
            format!("{relative}: patch has no blocks"),
        );
    }
    let mut working = text.to_owned();
    for (index, block) in blocks.iter().enumerate() {
        let n = index + 1;
        if block.search.is_empty() {
            return fail(
                ValidationStatus::NoMatch,
                format!("{relative}: patch block {n} has an empty search string"),
            );
        }
        let count = working.matches(&block.search).count();
        match count {
            0 => {
                return fail(
                    ValidationStatus::NoMatch,
                    format!("{relative}: patch block {n} search text was not found in the file"),
                )
            }
            1 => working = working.replacen(&block.search, &block.replace, 1),
            _ => {
                return fail(
                    ValidationStatus::AmbiguousMatch,
                    format!(
                        "{relative}: patch block {n} search text matched {count} times; it must be unique"
                    ),
                )
            }
        }
    }
    (ValidationStatus::Valid, None, Some(working))
}

fn current_text(
    relative: &str,
    absolute: &Path,
    overlay: &Overlay,
    source: TextSource<'_>,
) -> Option<String> {
    if let Some(entry) = overlay.get(relative) {
        return entry.clone();
    }
    source(relative, absolute)
}

fn disk_text(_relative: &str, absolute: &Path) -> Option<String> {
    if !absolute.is_file() {
        return None;
    }
    let bytes = std::fs::read(absolute).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn rejected(edit: &Edit, escape: PathEscape) -> EditOutcome {
    EditOutcome {
        edit: edit.clone(),
        relative: edit.path().to_owned(),
        absolute: None,
        status: ValidationStatus::PathEscape,
        reason: Some(format!("{}: {escape}", edit.path())),
        old_text: String::new(),
        new_text: None,
    }
}

fn missing(relative: &str, verb: &str) -> (ValidationStatus, Option<String>, Option<String>) {
    fail(
        ValidationStatus::FileMissing,
        format!("{relative}: cannot {verb} — the file does not exist"),
    )
}

fn fail(
    status: ValidationStatus,
    reason: String,
) -> (ValidationStatus, Option<String>, Option<String>) {
    (status, Some(reason), None)
}
