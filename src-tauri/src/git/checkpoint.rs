//! Checkpoint before the first write of a run. AGENTS.md section 11,
//! steps 1–5.
//!
//! Git project: a clean tree records `HEAD`; a dirty tree (including
//! untracked, excluding ignored) is staged in full and committed as
//! `devloop: checkpoint before run <id>`; an unborn `HEAD` gets that same
//! commit with no parent. Non-Git project: the touched files are copied to
//! `<runs_dir>/<run_id>/snapshot/`, preserving relative paths.
//!
//! A nested repository — a subdirectory with its own `.git` that is not a
//! registered submodule — cannot go into our index: libgit2 rejects it with
//! `invalid path: '<dir>/'`. It is skipped, and any touched path inside one is
//! snapshotted instead, because `reset --hard` to the checkpoint commit cannot
//! restore a file the commit does not contain.
//!
//! Any failure is returned before a byte of the changeset is written — the
//! Runner treats it as a failed run (step 5).

use std::fs;
use std::path::{Path, PathBuf};

use git2::{IndexAddOption, Repository, Signature, StatusOptions};
use serde::{Deserialize, Serialize};

/// Fallback identity when the repository has no `user.name`/`user.email`.
const FALLBACK_NAME: &str = "DevAssist";
const FALLBACK_EMAIL: &str = "devloop@local";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checkpoint {
    /// A commit (or the existing `HEAD`) the run can be reset to.
    Git {
        sha: String,
        /// Snapshot of the touched paths the commit could not cover because
        /// they live inside a nested repository. `None` when the tree covers
        /// everything, which is the ordinary case.
        uncovered: Option<PathBuf>,
    },
    /// A file snapshot; `missing` lists touched paths that did not exist,
    /// so a restore knows to delete them.
    Snapshot { dir: PathBuf, missing: Vec<String> },
}

impl Checkpoint {
    pub fn sha(&self) -> Option<&str> {
        match self {
            Checkpoint::Git { sha, .. } => Some(sha),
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
    if !req.is_git {
        return snapshot_checkpoint(req.root, req.run_id, req.touched, req.runs_dir);
    }

    let (sha, nested) = git_checkpoint(req.root, req.run_id)?;

    // Every touched path the commit cannot restore gets a snapshot instead.
    // Without this the run would look checkpointed while the files it is about
    // to overwrite have no pre-image anywhere — a silent data-loss path.
    let stranded: Vec<String> = req
        .touched
        .iter()
        .filter(|path| is_under_any(path, &nested))
        .cloned()
        .collect();
    let uncovered = if stranded.is_empty() {
        None
    } else {
        Some(write_snapshot(req.root, req.run_id, &stranded, req.runs_dir)?.0)
    };
    Ok(Checkpoint::Git { sha, uncovered })
}

/// Whether a project-relative path sits inside one of `prefixes`, each a
/// project-relative directory without a trailing separator.
fn is_under_any(path: &str, prefixes: &[String]) -> bool {
    prefixes
        .iter()
        .any(|prefix| path == prefix || path.starts_with(&format!("{prefix}/")))
}

/// Untracked directories that are themselves repositories. libgit2 will not
/// descend into one, so even with recursion on it stays a single status entry
/// with a trailing separator — and it refuses to add that entry to the index.
///
/// Recursion has to be on: without it the shallowest untracked directory is
/// reported instead, and a repository nested any deeper than the project root
/// (`vendor/lib`, not just `lib`) would go unseen.
fn nested_repositories(repo: &Repository, root: &Path) -> Vec<String> {
    let mut opts = StatusOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false);
    let Ok(statuses) = repo.statuses(Some(&mut opts)) else {
        return Vec::new();
    };
    statuses
        .iter()
        .filter_map(|entry| entry.path().map(str::to_owned))
        .filter_map(|path| {
            let trimmed = path.trim_end_matches('/');
            (!trimmed.is_empty() && root.join(trimmed).join(".git").exists())
                .then(|| trimmed.to_owned())
        })
        .collect()
}

/// Returns the checkpoint commit and the nested repositories it excludes, so
/// the caller can snapshot any touched path the commit does not cover.
fn git_checkpoint(root: &Path, run_id: i64) -> Result<(String, Vec<String>), CheckpointError> {
    let repo = Repository::open(root)?;
    let nested = nested_repositories(&repo, root);

    let mut opts = StatusOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false);
    let statuses = repo.statuses(Some(&mut opts))?;
    let head = repo.head().ok().and_then(|h| h.target());

    // Section 11 step 3: clean tree, born HEAD — record HEAD, commit nothing.
    // A nested repository is never ours to stage, so a tree whose only dirt is
    // one counts as clean; committing here would add an empty commit per run.
    let dirty = statuses
        .iter()
        .filter_map(|entry| entry.path().map(str::to_owned))
        .any(|path| !is_under_any(path.trim_end_matches('/'), &nested));
    if !dirty {
        if let Some(oid) = head {
            return Ok((oid.to_string(), nested));
        }
    }

    // Steps 2 and 4: stage everything and commit, with or without a parent.
    let mut index = repo.index()?;
    let mut skip_nested = |path: &Path, _: &[u8]| -> i32 {
        let relative = path.to_string_lossy();
        i32::from(is_under_any(relative.trim_end_matches('/'), &nested))
    };
    index.add_all(
        ["*"].iter(),
        IndexAddOption::DEFAULT,
        Some(&mut skip_nested),
    )?;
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
    Ok((oid.to_string(), nested))
}

fn snapshot_checkpoint(
    root: &Path,
    run_id: i64,
    touched: &[String],
    runs_dir: &Path,
) -> Result<Checkpoint, CheckpointError> {
    let (dir, missing) = write_snapshot(root, run_id, touched, runs_dir)?;
    Ok(Checkpoint::Snapshot { dir, missing })
}

/// Copies `touched` into the run's snapshot directory and writes the manifest.
/// Returns the directory and the paths that did not exist. Shared by the
/// non-Git checkpoint and by the nested-repository paths a commit cannot cover.
fn write_snapshot(
    root: &Path,
    run_id: i64,
    touched: &[String],
    runs_dir: &Path,
) -> Result<(PathBuf, Vec<String>), CheckpointError> {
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

    Ok((dir, missing))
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

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "devloop-checkpoint-{name}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("scratch");
            Scratch(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
        fn write(&self, relative: &str, body: &str) {
            let target = self.0.join(relative);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(target, body).unwrap();
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn init(path: &Path) -> Repository {
        let repo = Repository::init(path).expect("init");
        let mut config = repo.config().unwrap();
        config.set_str("user.name", "Test").unwrap();
        config.set_str("user.email", "test@local").unwrap();
        repo
    }

    fn commit_all(repo: &Repository, message: &str) {
        let mut index = repo.index().unwrap();
        index
            .add_all(["*"].iter(), IndexAddOption::DEFAULT, None)
            .unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = repo.signature().unwrap();
        let parent = repo.head().ok().and_then(|h| h.target());
        let parents: Vec<git2::Commit> = parent
            .map(|oid| vec![repo.find_commit(oid).unwrap()])
            .unwrap_or_default();
        let refs: Vec<&git2::Commit> = parents.iter().collect();
        repo.commit(Some("HEAD"), &sig, &sig, message, &tree, &refs)
            .unwrap();
    }

    fn request<'a>(root: &'a Path, touched: &'a [String], runs: &'a Path) -> CheckpointRequest<'a> {
        CheckpointRequest {
            root,
            is_git: true,
            run_id: 1,
            touched,
            runs_dir: runs,
        }
    }

    /// The reported failure: a project root holding a subdirectory that is
    /// itself a repository. libgit2 refused the whole `add_all` with
    /// `invalid path: 'nested/'`, so no run ever got past the checkpoint.
    #[test]
    fn nested_repository_does_not_abort_the_checkpoint() {
        let scratch = Scratch::new("nested");
        let repo = init(scratch.path());
        scratch.write("README.md", "outer\n");
        commit_all(&repo, "initial");

        let inner = scratch.path().join("nested");
        fs::create_dir_all(&inner).unwrap();
        init(&inner);
        fs::write(inner.join("app.ts"), "export const a = 1;\n").unwrap();

        let runs = scratch.path().join("_runs");
        let checkpoint = create_checkpoint(request(scratch.path(), &[], &runs))
            .expect("checkpoint must succeed alongside a nested repository");
        assert!(checkpoint.sha().is_some());
    }

    #[test]
    fn nested_repository_is_detected_and_excluded() {
        let scratch = Scratch::new("detect");
        let repo = init(scratch.path());
        scratch.write("README.md", "outer\n");
        commit_all(&repo, "initial");
        let inner = scratch.path().join("vendor").join("lib");
        fs::create_dir_all(&inner).unwrap();
        init(&inner);
        // Git does not track empty directories, so the nested repository only
        // shows up in status once it holds a file.
        fs::write(inner.join("index.ts"), "export {};\n").unwrap();

        let found = nested_repositories(&repo, scratch.path());
        assert_eq!(
            found,
            vec!["vendor/lib".to_owned()],
            "a repository nested below the root must still be found"
        );
    }

    /// A tree whose only dirt is a nested repository is effectively clean:
    /// staging is impossible there, so committing would add an empty commit
    /// on every run.
    #[test]
    fn a_tree_dirty_only_with_a_nested_repository_records_head() {
        let scratch = Scratch::new("clean");
        let repo = init(scratch.path());
        scratch.write("README.md", "outer\n");
        commit_all(&repo, "initial");
        let head = repo.head().unwrap().target().unwrap().to_string();

        let inner = scratch.path().join("nested");
        fs::create_dir_all(&inner).unwrap();
        init(&inner);

        let runs = scratch.path().join("_runs");
        let checkpoint = create_checkpoint(request(scratch.path(), &[], &runs)).unwrap();
        assert_eq!(checkpoint.sha(), Some(head.as_str()));
    }

    /// Real dirt still gets committed, and the nested repository is simply
    /// left out of that commit rather than failing it.
    #[test]
    fn real_changes_still_commit_beside_a_nested_repository() {
        let scratch = Scratch::new("dirty");
        let repo = init(scratch.path());
        scratch.write("README.md", "outer\n");
        commit_all(&repo, "initial");
        let head = repo.head().unwrap().target().unwrap().to_string();

        scratch.write("README.md", "edited\n");
        let inner = scratch.path().join("nested");
        fs::create_dir_all(&inner).unwrap();
        init(&inner);

        let runs = scratch.path().join("_runs");
        let checkpoint = create_checkpoint(request(scratch.path(), &[], &runs)).unwrap();
        let sha = checkpoint.sha().unwrap();
        assert_ne!(sha, head);
        assert_eq!(
            read_at_commit(scratch.path(), sha, "README.md").as_deref(),
            Some("edited\n")
        );
        assert!(read_at_commit(scratch.path(), sha, "nested/app.ts").is_none());
    }

    /// The safety property. A file inside a nested repository cannot be in the
    /// checkpoint commit, so `reset --hard` would never restore it. It must be
    /// snapshotted instead, or the run overwrites it with no pre-image.
    #[test]
    fn a_touched_path_inside_a_nested_repository_is_snapshotted() {
        let scratch = Scratch::new("stranded");
        let repo = init(scratch.path());
        scratch.write("README.md", "outer\n");
        commit_all(&repo, "initial");

        let inner = scratch.path().join("nested");
        fs::create_dir_all(&inner).unwrap();
        init(&inner);
        fs::write(inner.join("app.ts"), "before\n").unwrap();

        let runs = scratch.path().join("_runs");
        let touched = vec!["nested/app.ts".to_owned(), "README.md".to_owned()];
        let checkpoint = create_checkpoint(request(scratch.path(), &touched, &runs)).unwrap();

        let Checkpoint::Git { sha, uncovered } = &checkpoint else {
            panic!("expected a git checkpoint");
        };
        let dir = uncovered.as_ref().expect("nested path must be snapshotted");
        assert_eq!(
            read_snapshot(dir, "nested/app.ts").as_deref(),
            Some("before\n"),
            "the pre-image the commit cannot hold must be on disk"
        );
        // The covered path stays with the commit; it is not duplicated.
        assert!(read_snapshot(dir, "README.md").is_none());
        assert!(read_at_commit(scratch.path(), sha, "README.md").is_some());
    }

    /// No nested repository, no snapshot — the ordinary case pays nothing.
    #[test]
    fn an_ordinary_repository_produces_no_snapshot() {
        let scratch = Scratch::new("ordinary");
        let repo = init(scratch.path());
        scratch.write("src/main.rs", "fn main() {}\n");
        commit_all(&repo, "initial");

        let runs = scratch.path().join("_runs");
        let touched = vec!["src/main.rs".to_owned()];
        let checkpoint = create_checkpoint(request(scratch.path(), &touched, &runs)).unwrap();
        let Checkpoint::Git { uncovered, .. } = &checkpoint else {
            panic!("expected a git checkpoint");
        };
        assert!(uncovered.is_none());
        assert!(!runs.exists(), "no snapshot directory should be created");
    }

    /// An unborn HEAD with everything inside a nested repository — the exact
    /// shape of the registered project that first hit this.
    #[test]
    fn unborn_head_with_only_a_nested_repository() {
        let scratch = Scratch::new("unborn");
        init(scratch.path());
        let inner = scratch.path().join("crash-course");
        fs::create_dir_all(&inner).unwrap();
        init(&inner);
        fs::write(inner.join("package.json"), "{}\n").unwrap();

        let runs = scratch.path().join("_runs");
        let touched = vec!["crash-course/src/app.ts".to_owned()];
        let checkpoint = create_checkpoint(request(scratch.path(), &touched, &runs))
            .expect("an unborn HEAD must still checkpoint");
        let Checkpoint::Git { sha, uncovered } = &checkpoint else {
            panic!("expected a git checkpoint");
        };
        assert!(!sha.is_empty());
        // The file does not exist yet, so it is recorded as one to delete on
        // revert rather than one to restore.
        let manifest = read_manifest(uncovered.as_ref().unwrap()).unwrap();
        assert_eq!(manifest.missing, vec!["crash-course/src/app.ts".to_owned()]);
        assert!(manifest.files.is_empty());
    }

    #[test]
    fn prefix_matching_does_not_catch_a_sibling() {
        let prefixes = vec!["vendor/lib".to_owned()];
        assert!(is_under_any("vendor/lib", &prefixes));
        assert!(is_under_any("vendor/lib/src/a.ts", &prefixes));
        assert!(!is_under_any("vendor/library/a.ts", &prefixes));
        assert!(!is_under_any("vendor", &prefixes));
    }
}
