//! Revert to a checkpoint. AGENTS.md section 11: `git reset --hard
//! <checkpoint_sha>` for Git projects, snapshot restore otherwise.
//!
//! Phase 4 decision D1: a hard reset leaves untracked files alone, and every
//! `create` edit is an untracked file, so the files the run's changeset
//! created are removed as well. Nothing else is cleaned. Decision D2: the
//! snapshot restore is driven by `manifest.json`, so it works after a
//! restart without the run's edits in hand.
//!
//! Every path — the created list and the manifest entries — goes through
//! `changeset::paths::resolve` before a delete or a write (section 22).

use std::fs;
use std::path::Path;

use git2::{ObjectType, Oid, Repository, ResetType};

use super::checkpoint::{self, SnapshotManifest};
use crate::changeset::paths;

#[derive(Debug, thiserror::Error)]
pub enum RevertError {
    #[error("git: {0}")]
    Git(#[from] git2::Error),

    #[error("could not {action} {path}: {source}")]
    Io {
        action: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("the snapshot for this run could not be read: {0}")]
    Manifest(String),

    #[error("refused to touch `{0}`: it resolves outside the project root")]
    PathEscape(String),
}

/// `reset --hard` to the checkpoint, then delete `created` (D1). Never
/// touches remotes, branches, or refs other than `HEAD`.
pub fn revert_to_commit(root: &Path, sha: &str, created: &[String]) -> Result<(), RevertError> {
    let repo = Repository::open(root)?;
    let oid = Oid::from_str(sha)?;
    let object = repo.find_object(oid, Some(ObjectType::Commit))?;
    repo.reset(&object, ResetType::Hard, None)?;

    for relative in created {
        let resolved = paths::resolve(root, relative)
            .map_err(|_| RevertError::PathEscape(relative.clone()))?;
        if resolved.absolute.is_file() {
            fs::remove_file(&resolved.absolute).map_err(|source| RevertError::Io {
                action: "delete",
                path: resolved.relative.clone(),
                source,
            })?;
        }
    }
    Ok(())
}

/// Copies every manifest `files` entry back over the project and deletes
/// every `missing` entry (D2).
pub fn restore_snapshot(root: &Path, dir: &Path) -> Result<(), RevertError> {
    if !dir.is_dir() {
        return Err(RevertError::Manifest(format!(
            "no snapshot directory at {}",
            dir.display()
        )));
    }
    let manifest: SnapshotManifest =
        checkpoint::read_manifest(dir).map_err(|e| RevertError::Manifest(e.to_string()))?;

    for relative in &manifest.files {
        let resolved = paths::resolve(root, relative)
            .map_err(|_| RevertError::PathEscape(relative.clone()))?;
        let source_path = dir.join(&resolved.relative);
        if !source_path.is_file() {
            return Err(RevertError::Manifest(format!(
                "the snapshot lists `{}` but the copy is missing",
                resolved.relative
            )));
        }
        if let Some(parent) = resolved.absolute.parent() {
            fs::create_dir_all(parent).map_err(|source| RevertError::Io {
                action: "create the directory for",
                path: resolved.relative.clone(),
                source,
            })?;
        }
        fs::copy(&source_path, &resolved.absolute).map_err(|source| RevertError::Io {
            action: "restore",
            path: resolved.relative.clone(),
            source,
        })?;
    }

    for relative in &manifest.missing {
        let resolved = paths::resolve(root, relative)
            .map_err(|_| RevertError::PathEscape(relative.clone()))?;
        if resolved.absolute.is_file() {
            fs::remove_file(&resolved.absolute).map_err(|source| RevertError::Io {
                action: "delete",
                path: resolved.relative.clone(),
                source,
            })?;
        }
    }
    Ok(())
}
