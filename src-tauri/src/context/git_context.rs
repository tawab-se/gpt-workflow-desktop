//! Read-only working-tree context for the bounded Agent tool surface.
//! This module never mutates the index, refs, worktree, or remotes.

use std::path::Path;

use git2::{DiffOptions, Repository, Status, StatusOptions};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedPath {
    pub path: String,
    pub staged: bool,
    pub unstaged: bool,
    pub untracked: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSnapshot {
    pub branch: Option<String>,
    pub detached: bool,
    pub head: Option<String>,
    pub changed: Vec<ChangedPath>,
}

pub fn snapshot(root: &Path) -> Result<GitSnapshot, String> {
    let repo = Repository::open(root).map_err(|_| "project is not a Git repository".to_owned())?;
    let head = repo.head().ok();
    let detached = repo.head_detached().unwrap_or(false);
    let branch = head
        .as_ref()
        .and_then(|value| value.shorthand())
        .filter(|_| !detached)
        .map(str::to_owned);
    let oid = head
        .as_ref()
        .and_then(|value| value.target())
        .map(|value| value.to_string().chars().take(12).collect());

    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false)
        .renames_head_to_index(true)
        .renames_index_to_workdir(true);
    let statuses = repo
        .statuses(Some(&mut options))
        .map_err(|e| e.to_string())?;
    let mut changed = statuses
        .iter()
        .filter_map(|entry| {
            let path = entry.path()?.replace('\\', "/");
            let status = entry.status();
            Some(ChangedPath {
                path,
                staged: status.intersects(
                    Status::INDEX_NEW
                        | Status::INDEX_MODIFIED
                        | Status::INDEX_DELETED
                        | Status::INDEX_RENAMED
                        | Status::INDEX_TYPECHANGE,
                ),
                unstaged: status.intersects(
                    Status::WT_MODIFIED
                        | Status::WT_DELETED
                        | Status::WT_RENAMED
                        | Status::WT_TYPECHANGE,
                ),
                untracked: status.contains(Status::WT_NEW),
            })
        })
        .collect::<Vec<_>>();
    changed.sort_by(|a, b| a.path.cmp(&b.path));
    changed.dedup_by(|a, b| a.path == b.path);
    Ok(GitSnapshot {
        branch,
        detached,
        head: oid,
        changed,
    })
}

/// Produce the staged and unstaged patch for one validated relative path.
/// Untracked content is included by libgit2 when requested through the same
/// pathspec. The caller applies denylist/content gates and the final ceiling.
pub fn diff_for_path(root: &Path, relative: &str) -> Result<String, String> {
    let repo = Repository::open(root).map_err(|_| "project is not a Git repository".to_owned())?;
    let mut output = String::new();

    let mut staged_options = DiffOptions::new();
    staged_options.pathspec(relative);
    let head_tree = repo.head().ok().and_then(|head| head.peel_to_tree().ok());
    let staged = repo
        .diff_tree_to_index(head_tree.as_ref(), None, Some(&mut staged_options))
        .map_err(|e| e.to_string())?;
    append_patch(&staged, &mut output)?;

    let mut worktree_options = DiffOptions::new();
    worktree_options
        .pathspec(relative)
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true);
    let unstaged = repo
        .diff_index_to_workdir(None, Some(&mut worktree_options))
        .map_err(|e| e.to_string())?;
    append_patch(&unstaged, &mut output)?;
    Ok(output)
}

fn append_patch(diff: &git2::Diff<'_>, output: &mut String) -> Result<(), String> {
    diff.print(git2::DiffFormat::Patch, |_delta, _hunk, line| {
        let prefix = match line.origin() {
            '+' | '-' | ' ' => line.origin(),
            _ => ' ',
        };
        output.push(prefix);
        output.push_str(&String::from_utf8_lossy(line.content()));
        true
    })
    .map_err(|e| e.to_string())
}
