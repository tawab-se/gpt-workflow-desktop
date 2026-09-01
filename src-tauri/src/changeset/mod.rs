//! Edit parsing, validation against disk, diff generation, and application.
//! AGENTS.md section 4's Changeset layer; sections 9 and 10 are the spec.
//!
//! Nothing here is called by the Model layer, which only returns a proposal.
//! IPC calls `validate` and `diff` to show the user what would happen; only
//! the Runner calls `apply`, and only after a checkpoint exists.

pub mod apply;
pub mod dependencies;
pub mod diff;
pub mod paths;
pub mod schema;
pub mod validate;

use crate::store::changesets::{EditOp, EditRow, NewEdit, ValidationStatus};

pub use schema::{Changeset, Edit, PatchBlock};
pub use validate::{EditOutcome, Validation};

#[derive(Debug, thiserror::Error)]
pub enum ChangesetError {
    /// The structured output did not match section 9's shape.
    #[error("the changeset could not be parsed: {0}")]
    Parse(String),

    /// A stored edit row could not be rebuilt into a `Changeset` — only
    /// possible if the database was edited by hand.
    #[error("stored edit {path} is malformed: {reason}")]
    MalformedRow { path: String, reason: String },

    /// `apply` was asked to write a changeset that is not fully valid.
    #[error("the changeset is not valid and cannot be applied")]
    NotValid,

    #[error("could not {action} {path}: {source}")]
    Io {
        action: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },
}

/// Rebuilds the section 9 shape from stored rows so re-validation at apply
/// time and the Diff tab work from the same object the model produced.
pub fn from_rows(summary: &str, rows: &[EditRow]) -> Result<Changeset, ChangesetError> {
    let mut edits = Vec::with_capacity(rows.len());
    for row in rows {
        let path = row.path.clone();
        let edit = match row.op {
            EditOp::Create => Edit::Create {
                path,
                content: row
                    .content
                    .clone()
                    .ok_or_else(|| malformed(row, "no content"))?,
            },
            EditOp::Replace => Edit::Replace {
                path,
                content: row
                    .content
                    .clone()
                    .ok_or_else(|| malformed(row, "no content"))?,
            },
            EditOp::Patch => {
                let raw = row
                    .blocks_json
                    .as_deref()
                    .ok_or_else(|| malformed(row, "no blocks"))?;
                let blocks: Vec<PatchBlock> =
                    serde_json::from_str(raw).map_err(|e| malformed(row, &e.to_string()))?;
                Edit::Patch { path, blocks }
            }
            EditOp::Delete => Edit::Delete { path },
        };
        edits.push(edit);
    }
    Ok(Changeset {
        summary: summary.to_owned(),
        edits,
    })
}

/// The rows to persist for a validated proposal. Paths are the normalised
/// project-relative form from `paths::resolve` when the path was accepted,
/// and the model's raw string when it was not — so an escape attempt is
/// stored as what the model actually sent.
pub fn to_new_edits(validation: &Validation) -> Vec<NewEdit> {
    validation
        .edits
        .iter()
        .map(|outcome| {
            let (content, blocks_json) = match &outcome.edit {
                Edit::Create { content, .. } | Edit::Replace { content, .. } => {
                    (Some(content.clone()), None)
                }
                Edit::Patch { blocks, .. } => (
                    None,
                    Some(serde_json::to_string(blocks).unwrap_or_else(|_| "[]".to_owned())),
                ),
                Edit::Delete { .. } => (None, None),
            };
            // The resolved bodies, which used to be computed and dropped.
            // Only a valid outcome has a trustworthy `new_text`; for anything
            // else the edit was never going to be written, so recording a body
            // for it would describe a state the project never reached.
            //
            // `new_text` is `None` for a delete, and that is the correct
            // resolved content: the file is absent afterwards. `bodies_captured`
            // is what distinguishes that from "not recorded".
            let captured = outcome.status == ValidationStatus::Valid;
            NewEdit {
                path: outcome.relative.clone(),
                op: outcome.edit.op(),
                content,
                blocks_json,
                validation_status: outcome.status,
                pre_content: captured.then(|| outcome.old_text.clone()),
                resolved_content: if captured {
                    outcome.new_text.clone()
                } else {
                    None
                },
                bodies_captured: captured,
            }
        })
        .collect()
}

fn malformed(row: &EditRow, reason: &str) -> ChangesetError {
    ChangesetError::MalformedRow {
        path: row.path.clone(),
        reason: reason.to_owned(),
    }
}
