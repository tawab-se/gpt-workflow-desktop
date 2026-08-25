//! Checkpoint before the first write of a run. AGENTS.md section 11,
//! steps 1–5.
//!
//! Git project: a clean tree records `HEAD`; a dirty tree (including
//! untracked, excluding ignored) is staged in full and committed as
//! `devloop: checkpoint before run <id>`; an unborn `HEAD` gets that same
//! commit with no parent. Non-Git project: the touched files are copied to
//! `<runs_dir>/<run_id>/snapshot/`, preserving relative paths.
//!
//! Any failure is returned before a byte of the changeset is written — the
//! Runner treats it as a failed run (step 5).

use std::fs;
use std::path::{Path, PathBuf};

use git2::{IndexAddOption, Repository, Signature, StatusOptions};
use serde::{Deserialize, Serialize};

/// Fallback identity when the repository has no `user.name`/`user.email`.
const FALLBACK_NAME: &str = "DevLoop";
const FALLBACK_EMAIL: &str = "devloop@local";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checkpoint {
    /// A commit (or the existing `HEAD`) the run can be reset to.
    Git { sha: String },
    /// A file snapshot; `missing` lists touched paths that did not exist,
    /// so a restore knows to delete them.
    Snapshot { dir: PathBuf, missing: Vec<String> },
}

impl Checkpoint {
    pub fn sha(&self) -> Option<&str> {
        match self {
            Checkpoint::Git { sha } => Some(sha),
            Checkpoint::Snapshot { .. } => None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CheckpointError {
    #[error("git: {0}")]
    Git(#[from] git2::Error),

    #[error("could not snapshot {path}: {source}")]
    Snapshot {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

pub struct CheckpointRequest<'a> {
    pub root: &'a Path,
    pub is_git: bool,
    pub run_id: i64,
    /// Project-relative paths the changeset touches (snapshot path only).
    pub touched: &'a [String],
    pub runs_dir: &'a Path,
}

pub fn create_checkpoint(req: CheckpointRequest<'_>) -> Result<Checkpoint, CheckpointError> {
    if req.is_git {
        git_checkpoint(req.root, req.run_id).map(|sha| Checkpoint::Git { sha })
    } else {
        snapshot_checkpoint(req.root, req.run_id, req.touched, req.runs_dir)
    }
}

fn git_checkpoint(root: &Path, run_id: i64) -> Result<String, CheckpointError> {
    let repo = Repository::open(root)?;

    let mut opts = StatusOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false);
    let statuses = repo.statuses(Some(&mut opts))?;
    let head = repo.head().ok().and_then(|h| h.target());

    // Section 11 step 3: clean tree, born HEAD — record HEAD, commit nothing.
    if statuses.is_empty() {
        if let Some(oid) = head {
            return Ok(oid.to_string());
        }
    }

    // Steps 2 and 4: stage everything and commit, with or without a parent.
    let mut index = repo.index()?;
    index.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)?;
    index.write()?;
    let tree_oid = index.write_tree()?;
    let tree = repo.find_tree(tree_oid)?;

    let signature = repo
        .signature()
        .or_else(|_| Signature::now(FALLBACK_NAME, FALLBACK_EMAIL))?;
    let message = format!("devloop: checkpoint before run {run_id}");

    let oid = match head {
        Some(parent_oid) => {
            let parent = repo.find_commit(parent_oid)?;
            repo.commit(
                Some("HEAD"),
                &signature,
                &signature,
                &message,
                &tree,
                &[&parent],
            )?
        }
        None => repo.commit(Some("HEAD"), &signature, &signature, &message, &tree, &[])?,
    };
    Ok(oid.to_string())
}

fn snapshot_checkpoint(
    root: &Path,
    run_id: i64,
    touched: &[String],
    runs_dir: &Path,
) -> Result<Checkpoint, CheckpointError> {
    let dir = runs_dir.join(run_id.to_string()).join("snapshot");
    fs::create_dir_all(&dir).map_err(|source| snapshot_error(&dir, source))?;

    let mut files = Vec::new();
    let mut missing = Vec::new();
    for relative in touched {
        let source_path = root.join(relative);
        if !source_path.is_file() {
            missing.push(relative.clone());
            continue;
        }
        let target = dir.join(relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|source| snapshot_error(parent, source))?;
        }
        fs::copy(&source_path, &target).map_err(|source| snapshot_error(&source_path, source))?;
        files.push(relative.clone());
    }

    // Phase 4 D2: the restore needs to know what to put back and what to
    // delete, after a restart, without the run's edits in hand.
    let manifest = SnapshotManifest {
        files,
        missing: missing.clone(),
    };
    let manifest_path = dir.join(MANIFEST_FILE);
    let json = serde_json::to_string_pretty(&manifest)
        .map_err(|e| snapshot_error(&manifest_path, std::io::Error::other(e)))?;
    fs::write(&manifest_path, json).map_err(|source| snapshot_error(&manifest_path, source))?;

    Ok(Checkpoint::Snapshot { dir, missing })
}

/// The snapshot directory's index. `files` were copied; `missing` did not
/// exist at checkpoint time (a `create`) and are deleted on restore.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotManifest {
    pub files: Vec<String>,
    pub missing: Vec<String>,
}

pub const MANIFEST_FILE: &str = "manifest.json";

pub fn read_manifest(dir: &Path) -> Result<SnapshotManifest, CheckpointError> {
    let path = dir.join(MANIFEST_FILE);
    let raw = fs::read_to_string(&path).map_err(|source| snapshot_error(&path, source))?;
    serde_json::from_str(&raw).map_err(|e| snapshot_error(&path, std::io::Error::other(e)))
}

/// The file's content as of a checkpoint commit — the pre-image the Diff
/// tab shows for an applied changeset. `None` when the file did not exist
/// in that tree.
pub fn read_at_commit(root: &Path, sha: &str, relative: &str) -> Option<String> {
    let repo = Repository::open(root).ok()?;
    let oid = git2::Oid::from_str(sha).ok()?;
    let commit = repo.find_commit(oid).ok()?;
    let tree = commit.tree().ok()?;
    let entry = tree.get_path(Path::new(relative)).ok()?;
    let blob = repo.find_blob(entry.id()).ok()?;
    Some(String::from_utf8_lossy(blob.content()).into_owned())
}

/// Where `snapshot_checkpoint` put a run's pre-images.
pub fn snapshot_dir(runs_dir: &Path, run_id: i64) -> PathBuf {
    runs_dir.join(run_id.to_string()).join("snapshot")
}

/// The snapshot's copy of a file, or `None` if it did not exist before the
/// run.
pub fn read_snapshot(dir: &Path, relative: &str) -> Option<String> {
    let path = dir.join(relative);
    if !path.is_file() {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn snapshot_error(path: &Path, source: std::io::Error) -> CheckpointError {
    CheckpointError::Snapshot {
        path: path.display().to_string(),
        source,
    }
}
