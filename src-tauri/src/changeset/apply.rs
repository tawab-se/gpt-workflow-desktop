//! Writing a validated changeset to disk. Decision C11: all-or-nothing.
//!
//! Every final file body is already in the `Validation` (computed once, by
//! `validate`), so this module never recomputes a patch. Writes go through a
//! temp file and rename in the same directory. If the disk fails part-way,
//! files already written are restored from their in-memory pre-images and
//! the error is returned naming the file — the checkpoint the Runner made
//! first remains the authoritative recovery (section 11).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use super::validate::Validation;
use super::ChangesetError;
use crate::store::changesets::ValidationStatus;

#[derive(Debug, Clone, Default)]
pub struct Applied {
    pub written: Vec<String>,
    pub deleted: Vec<String>,
}

struct PlannedWrite {
    relative: String,
    absolute: PathBuf,
    /// `None` deletes the file.
    body: Option<String>,
    /// `None` when the file did not exist before this changeset.
    pre_image: Option<Vec<u8>>,
}

pub fn apply(validation: &Validation) -> Result<Applied, ChangesetError> {
    if !validation.all_valid {
        return Err(ChangesetError::NotValid);
    }

    // Plan everything before touching anything.
    let mut plan = Vec::with_capacity(validation.edits.len());
    for outcome in &validation.edits {
        if outcome.status != ValidationStatus::Valid {
            return Err(ChangesetError::NotValid);
        }
        let absolute = outcome.absolute.clone().ok_or(ChangesetError::NotValid)?;
        let pre_image = if absolute.is_file() {
            Some(
                fs::read(&absolute)
                    .map_err(|source| io_error("read", &outcome.relative, source))?,
            )
        } else {
            None
        };
        plan.push(PlannedWrite {
            relative: outcome.relative.clone(),
            absolute,
            body: outcome.new_text.clone(),
            pre_image,
        });
    }

    let mut done: Vec<&PlannedWrite> = Vec::with_capacity(plan.len());
    let mut applied = Applied::default();

    for step in &plan {
        let result = match &step.body {
            Some(text) => write_atomic(&step.absolute, text.as_bytes()),
            None => fs::remove_file(&step.absolute),
        };
        if let Err(source) = result {
            rollback(&done);
            let action = if step.body.is_some() {
                "write"
            } else {
                "delete"
            };
            return Err(io_error(action, &step.relative, source));
        }
        done.push(step);
        match &step.body {
            Some(_) => applied.written.push(step.relative.clone()),
            None => applied.deleted.push(step.relative.clone()),
        }
    }

    Ok(applied)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_owned());
    let tmp = path.with_file_name(format!(".devloop-tmp-{file_name}"));
    // Write, flush to the disk, then rename. Without the fsync the rename can
    // land before the bytes do, and a machine that loses power mid-apply comes
    // back with a file that exists, is the right length, and is full of
    // zeroes — worse than either the old content or none.
    let durable = (|| {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(error) = durable {
        let _ = fs::remove_file(&tmp);
        return Err(error);
    }
    if let Err(error) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(error);
    }
    Ok(())
}

/// Best effort: put back what was there. Errors here are swallowed on
/// purpose — the caller is already returning the original failure, and the
/// checkpoint exists for exactly this case.
fn rollback(done: &[&PlannedWrite]) {
    for step in done.iter().rev() {
        match &step.pre_image {
            Some(bytes) => {
                let _ = write_atomic(&step.absolute, bytes);
            }
            None => {
                let _ = fs::remove_file(&step.absolute);
            }
        }
    }
}

fn io_error(action: &'static str, path: &str, source: std::io::Error) -> ChangesetError {
    ChangesetError::Io {
        action,
        path: path.to_owned(),
        source,
    }
}
