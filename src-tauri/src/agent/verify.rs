//! Runs a project's own build or test command against the turn-local proposal
//! draft, without writing a byte into the registered project.
//!
//! The draft is rehearsed in a throwaway export of `HEAD`: `checkout_tree` with
//! a `target_dir` writes the tracked tree somewhere else and leaves the
//! repository's index, refs, and working tree alone — unlike a worktree, which
//! would need a branch and an entry in the repository's worktree registry.
//!
//! Dependency caches are the one thing the export cannot supply, because they
//! are ignored and therefore not in the tree. A short allowlist of them is
//! symlinked in from the real project so the build can resolve. That link is
//! writable, which is why only BUILD and TEST are reachable here (section 12
//! still holds: the model names a stage, never a command) and why a command
//! that installs dependencies will reach the real cache. The commands are the
//! user's own, saved in `project_commands`, and the same ones the Runner runs.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use git2::build::CheckoutBuilder;
use git2::Repository;
use tokio_util::sync::CancellationToken;

use crate::exec::{self, Exit, Outcome, StopWhen};
use crate::store::projects::{ProjectCommand, Stage};

/// Dependency caches worth linking into the export. Each is linked only when it
/// exists at the project root and Git ignores it — a tracked directory is
/// already in the exported tree, and an untracked-but-unignored one is the
/// user's own content, not a cache.
const LINKED_DEPENDENCY_DIRS: &[&str] = &[
    "node_modules",
    ".yarn",
    ".pnpm-store",
    ".venv",
    "venv",
    "target",
    ".gradle",
    "Pods",
    ".bundle",
    "vendor/bundle",
];

/// Why a verification could not run. Each is a normal result the model can act
/// on, not an error: none of them means the draft is bad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    /// Not a Git project — there is no tree to export.
    NotGit,
    /// The repository has no commits yet, so there is nothing to export.
    UnbornHead,
    /// No command is configured for the stage, or it is disabled.
    NotConfigured,
}

impl Unavailable {
    pub fn code(self) -> &'static str {
        match self {
            Unavailable::NotGit => "not_git",
            Unavailable::UnbornHead => "unborn_head",
            Unavailable::NotConfigured => "not_configured",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Unavailable::NotGit => {
                "this project is not a Git repository, so the draft cannot be rehearsed in isolation"
            }
            Unavailable::UnbornHead => {
                "this repository has no commits yet, so there is no tree to rehearse against"
            }
            Unavailable::NotConfigured => {
                "no command is configured for this stage; propose without verifying, or ask the user to configure one"
            }
        }
    }
}

#[derive(Debug)]
pub enum Verified {
    Ran(Ran),
    Unavailable(Unavailable),
}

#[derive(Debug)]
pub struct Ran {
    pub passed: bool,
    pub exit_code: Option<i64>,
    pub timed_out: bool,
    pub duration_ms: i64,
    pub excerpt: String,
    /// Dependency caches linked in, for the audit trail.
    pub linked: Vec<String>,
}

pub struct VerifyRequest<'a> {
    pub root: &'a Path,
    pub is_git: bool,
    pub stage: Stage,
    pub command: Option<&'a ProjectCommand>,
    /// The draft, resolved: `Some(content)` writes the file, `None` deletes it.
    pub draft: &'a [(String, Option<String>)],
    /// A directory this verification owns and may delete.
    pub workspace: &'a Path,
    pub timeout: Duration,
    pub max_excerpt_chars: usize,
    pub cancel: CancellationToken,
}

/// Exports `HEAD`, lays the draft over it, links dependency caches, and runs
/// the stage command there. The workspace is removed before returning, whatever
/// the outcome.
pub async fn verify(req: VerifyRequest<'_>) -> Result<Verified, String> {
    if !req.is_git {
        return Ok(Verified::Unavailable(Unavailable::NotGit));
    }
    let Some(command) = req.command.filter(|c| c.enabled) else {
        return Ok(Verified::Unavailable(Unavailable::NotConfigured));
    };
    let Some(command_text) = command
        .command
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
    else {
        return Ok(Verified::Unavailable(Unavailable::NotConfigured));
    };

    let result = run_in_export(&req, command, command_text).await;
    // The export is ours alone; a failure to remove it must not mask the
    // result, but it must not leave the disk filling up either.
    if let Err(error) = std::fs::remove_dir_all(req.workspace) {
        if error.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(
                path = %req.workspace.display(),
                %error,
                "could not remove the verification workspace"
            );
        }
    }
    result
}

async fn run_in_export(
    req: &VerifyRequest<'_>,
    command: &ProjectCommand,
    command_text: &str,
) -> Result<Verified, String> {
    let tree_dir = req.workspace.join("tree");
    let linked = match export_head(req.root, &tree_dir) {
        Ok(()) => link_dependencies(req.root, &tree_dir),
        Err(ExportError::UnbornHead) => return Ok(Verified::Unavailable(Unavailable::UnbornHead)),
        Err(ExportError::Git(error)) => return Err(format!("git: {error}")),
    };
    lay_draft_over(&tree_dir, req.draft)?;

    let cwd = tree_dir.join(command.working_dir.trim_start_matches("./"));
    if !cwd.is_dir() {
        return Err(format!(
            "the configured working directory `{}` is not in the exported tree",
            command.working_dir
        ));
    }
    let env = parse_env(&command.env_json);

    let started = Instant::now();
    let running = exec::spawn(&exec::StageCommand {
        command: command_text,
        shell: command.shell,
        cwd: &cwd,
        env: &env,
    })
    .map_err(|error| format!("could not start the command: {error}"))?;

    // Output goes to a log inside the workspace, which is deleted with it: a
    // verification is a rehearsal, not a run, and leaves no run artifacts.
    let log_path = req.workspace.join("verify.log");
    let emitter: exec::Emitter = Arc::new(|_: &[exec::OutputLine]| {});
    let outcome = exec::drive(
        running,
        &log_path,
        StopWhen::Exit,
        req.timeout,
        req.cancel.clone(),
        emitter,
    )
    .await
    .map_err(|error| format!("the command could not be captured: {error}"))?;

    let duration_ms = started.elapsed().as_millis().min(i64::MAX as u128) as i64;
    let capture = match outcome {
        Outcome::Exited(capture) | Outcome::ReadyTimeout(capture) => capture,
        // Only BUILD and TEST reach this module, and neither uses `Ready`.
        Outcome::Ready { .. } => {
            return Err("the command did not exit".to_owned());
        }
    };
    if capture.exit == Exit::Cancelled {
        return Err("cancelled".to_owned());
    }

    Ok(Verified::Ran(Ran {
        passed: capture.exit == Exit::Code(0),
        exit_code: capture.exit.code(),
        timed_out: capture.exit == Exit::Timeout,
        duration_ms,
        excerpt: exec::excerpt::excerpt(&capture.full_text, req.max_excerpt_chars),
        linked,
    }))
}

enum ExportError {
    UnbornHead,
    Git(git2::Error),
}

/// Writes the tree at `HEAD` into `target`, leaving the repository untouched:
/// no index update, no ref moved, no worktree registered.
fn export_head(root: &Path, target: &Path) -> Result<(), ExportError> {
    let repo = Repository::open(root).map_err(ExportError::Git)?;
    let head = repo
        .head()
        .ok()
        .and_then(|reference| reference.target())
        .ok_or(ExportError::UnbornHead)?;
    let commit = repo.find_commit(head).map_err(ExportError::Git)?;
    let object = commit.as_object().clone();

    std::fs::create_dir_all(target)
        .map_err(|error| ExportError::Git(git2::Error::from_str(&error.to_string())))?;

    let mut checkout = CheckoutBuilder::new();
    checkout
        .target_dir(target)
        .update_index(false)
        .recreate_missing(true)
        .force();
    repo.checkout_tree(&object, Some(&mut checkout))
        .map_err(ExportError::Git)
}

/// Symlinks the dependency caches Git ignores. Returns those actually linked.
fn link_dependencies(root: &Path, target: &Path) -> Vec<String> {
    let Ok(repo) = Repository::open(root) else {
        return Vec::new();
    };
    let mut linked = Vec::new();
    for name in LINKED_DEPENDENCY_DIRS {
        let source = root.join(name);
        if !source.is_dir() {
            continue;
        }
        // A tracked directory is already exported; only a cache Git ignores is
        // missing from the tree and safe to borrow.
        if !repo.is_path_ignored(Path::new(name)).unwrap_or(false) {
            continue;
        }
        let destination = target.join(name);
        if destination.exists() {
            continue;
        }
        if let Some(parent) = destination.parent() {
            if std::fs::create_dir_all(parent).is_err() {
                continue;
            }
        }
        if symlink_dir(&source, &destination).is_ok() {
            linked.push((*name).to_owned());
        }
    }
    linked
}

#[cfg(unix)]
fn symlink_dir(source: &Path, destination: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(source, destination)
}

#[cfg(windows)]
fn symlink_dir(source: &Path, destination: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_dir(source, destination)
}

/// Writes the draft over the exported tree. Paths are already project-relative
/// and were resolved against the root when the draft was built.
fn lay_draft_over(tree: &Path, draft: &[(String, Option<String>)]) -> Result<(), String> {
    for (relative, content) in draft {
        let resolved = crate::changeset::paths::resolve(tree, relative)
            .map_err(|_| format!("refused to write `{relative}`: it escapes the export"))?;
        match content {
            Some(body) => {
                if let Some(parent) = resolved.absolute.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|error| format!("could not create a directory: {error}"))?;
                }
                std::fs::write(&resolved.absolute, body)
                    .map_err(|error| format!("could not write `{relative}`: {error}"))?;
            }
            None => {
                if resolved.absolute.is_file() {
                    std::fs::remove_file(&resolved.absolute)
                        .map_err(|error| format!("could not delete `{relative}`: {error}"))?;
                }
            }
        }
    }
    Ok(())
}

fn parse_env(raw: &str) -> Vec<(String, String)> {
    serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(raw)
        .map(|map| {
            map.into_iter()
                .filter_map(|(key, value)| value.as_str().map(|value| (key, value.to_owned())))
                .collect()
        })
        .unwrap_or_default()
}

/// Verifications spent in one turn. Turn-local, like the proposal draft, and
/// held across rounds so a model that keeps rebuilding runs out rather than
/// spending the turn in the project's build system.
#[derive(Debug, Default)]
pub struct VerifyBudget {
    used: i64,
}

impl VerifyBudget {
    /// Claims one verification, or `false` when `max` is already spent. Claimed
    /// on dispatch rather than on success: a build that fails to start still
    /// cost the time it took to find that out.
    pub fn claim(&mut self, max: i64) -> bool {
        if self.used >= max {
            return false;
        }
        self.used += 1;
        true
    }

    pub fn remaining(&self, max: i64) -> i64 {
        (max - self.used).max(0)
    }
}

/// Where a turn's verification workspace lives. One per message, so a second
/// call in the same turn reuses and overwrites rather than accumulating.
pub fn workspace_dir(runs_dir: &Path, message_id: i64) -> PathBuf {
    runs_dir.join("verify").join(message_id.to_string())
}

/// The stages a verification may run. START is excluded: it does not exit, and
/// a long-lived process has no place inside a turn.
pub fn is_verifiable(stage: Stage) -> bool {
    matches!(stage, Stage::Build | Stage::Test)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::projects::Shell;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "devloop-verify-{name}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
        fn write(&self, relative: &str, body: &str) {
            let target = self.0.join(relative);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(target, body).unwrap();
        }
        fn read(&self, relative: &str) -> Option<String> {
            std::fs::read_to_string(self.0.join(relative)).ok()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A committed project with `src/a.txt` = "original".
    fn project(scratch: &Scratch) {
        let repo = Repository::init(scratch.path()).unwrap();
        let mut config = repo.config().unwrap();
        config.set_str("user.name", "Test").unwrap();
        config.set_str("user.email", "test@local").unwrap();
        scratch.write("src/a.txt", "original\n");
        scratch.write(".gitignore", "node_modules/\n");
        let mut index = repo.index().unwrap();
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = repo.signature().unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
            .unwrap();
    }

    fn command(text: Option<&str>) -> ProjectCommand {
        ProjectCommand {
            project_id: 1,
            stage: Stage::Build,
            command: text.map(str::to_owned),
            working_dir: ".".to_owned(),
            shell: Shell::Sh,
            timeout_seconds: 30,
            readiness_url: None,
            readiness_timeout_seconds: None,
            env_json: "{}".to_owned(),
            enabled: true,
        }
    }

    fn request<'a>(
        scratch: &'a Scratch,
        workspace: &'a Path,
        cmd: &'a ProjectCommand,
        draft: &'a [(String, Option<String>)],
    ) -> VerifyRequest<'a> {
        VerifyRequest {
            root: scratch.path(),
            is_git: true,
            stage: Stage::Build,
            command: Some(cmd),
            draft,
            workspace,
            timeout: Duration::from_secs(30),
            max_excerpt_chars: 2_000,
            cancel: CancellationToken::new(),
        }
    }

    /// The property the whole design exists for: the draft must never reach the
    /// registered project, whatever the command does.
    #[tokio::test]
    async fn the_real_tree_is_never_written_to() {
        let scratch = Scratch::new("isolation");
        project(&scratch);
        let workspace = std::env::temp_dir().join(format!("devloop-ws-iso-{}", std::process::id()));

        let draft = vec![("src/a.txt".to_owned(), Some("drafted\n".to_owned()))];
        let cmd = command(Some("cat src/a.txt"));
        let result = verify(request(&scratch, &workspace, &cmd, &draft))
            .await
            .unwrap();

        let Verified::Ran(ran) = result else {
            panic!("expected a run, got {result:?}");
        };
        assert!(ran.passed, "excerpt: {}", ran.excerpt);
        assert!(
            ran.excerpt.contains("drafted"),
            "the command must see the draft: {}",
            ran.excerpt
        );
        assert_eq!(
            scratch.read("src/a.txt").as_deref(),
            Some("original\n"),
            "the registered project must be untouched"
        );
    }

    /// A failing build is a normal result, reported with its exit code and
    /// output — that is the entire point of the tool.
    #[tokio::test]
    async fn a_failing_command_reports_its_output() {
        let scratch = Scratch::new("failing");
        project(&scratch);
        let workspace =
            std::env::temp_dir().join(format!("devloop-ws-fail-{}", std::process::id()));

        let cmd = command(Some("echo 'TS2304: Cannot find name foo' >&2; exit 2"));
        let result = verify(request(&scratch, &workspace, &cmd, &[]))
            .await
            .unwrap();
        let Verified::Ran(ran) = result else {
            panic!("expected a run");
        };
        assert!(!ran.passed);
        assert_eq!(ran.exit_code, Some(2));
        assert!(ran.excerpt.contains("TS2304"), "excerpt: {}", ran.excerpt);
    }

    /// A draft delete has to be visible as an absence, or the model cannot
    /// rehearse a removal.
    #[tokio::test]
    async fn a_drafted_delete_removes_the_file_from_the_export() {
        let scratch = Scratch::new("delete");
        project(&scratch);
        let workspace = std::env::temp_dir().join(format!("devloop-ws-del-{}", std::process::id()));

        let draft = vec![("src/a.txt".to_owned(), None)];
        let cmd = command(Some("test ! -e src/a.txt"));
        let result = verify(request(&scratch, &workspace, &cmd, &draft))
            .await
            .unwrap();
        let Verified::Ran(ran) = result else {
            panic!("expected a run");
        };
        assert!(ran.passed, "the export should not contain the deleted file");
        assert!(scratch.read("src/a.txt").is_some(), "the real file stays");
    }

    /// A create is the operation the whole delete-only investigation was about.
    #[tokio::test]
    async fn a_drafted_create_appears_in_the_export() {
        let scratch = Scratch::new("create");
        project(&scratch);
        let workspace = std::env::temp_dir().join(format!("devloop-ws-new-{}", std::process::id()));

        let draft = vec![(
            "app/routes/ping.ts".to_owned(),
            Some("export const loader = () => 'pong';\n".to_owned()),
        )];
        let cmd = command(Some("cat app/routes/ping.ts"));
        let result = verify(request(&scratch, &workspace, &cmd, &draft))
            .await
            .unwrap();
        let Verified::Ran(ran) = result else {
            panic!("expected a run");
        };
        assert!(ran.passed, "excerpt: {}", ran.excerpt);
        assert!(ran.excerpt.contains("pong"));
        assert!(
            !scratch.path().join("app/routes/ping.ts").exists(),
            "a created file must not appear in the registered project"
        );
    }

    /// Ignored dependency caches are linked so a build can resolve; tracked
    /// directories are not, because the export already has them.
    #[tokio::test]
    async fn ignored_dependency_caches_are_linked() {
        let scratch = Scratch::new("deps");
        project(&scratch);
        std::fs::create_dir_all(scratch.path().join("node_modules/left-pad")).unwrap();
        std::fs::write(
            scratch.path().join("node_modules/left-pad/index.js"),
            "module.exports = 1;\n",
        )
        .unwrap();
        let workspace = std::env::temp_dir().join(format!("devloop-ws-dep-{}", std::process::id()));

        let cmd = command(Some("cat node_modules/left-pad/index.js"));
        let result = verify(request(&scratch, &workspace, &cmd, &[]))
            .await
            .unwrap();
        let Verified::Ran(ran) = result else {
            panic!("expected a run");
        };
        assert!(ran.passed, "excerpt: {}", ran.excerpt);
        assert_eq!(ran.linked, vec!["node_modules".to_owned()]);
    }

    /// The workspace is a rehearsal space, not a run artifact; nothing of it
    /// should survive the call.
    #[tokio::test]
    async fn the_workspace_is_removed_afterwards() {
        let scratch = Scratch::new("cleanup");
        project(&scratch);
        let workspace = std::env::temp_dir().join(format!("devloop-ws-cln-{}", std::process::id()));

        let cmd = command(Some("true"));
        verify(request(&scratch, &workspace, &cmd, &[]))
            .await
            .unwrap();
        assert!(!workspace.exists(), "the workspace must be cleaned up");
    }

    #[tokio::test]
    async fn an_unconfigured_stage_is_a_result_not_an_error() {
        let scratch = Scratch::new("noconfig");
        project(&scratch);
        let workspace = std::env::temp_dir().join(format!("devloop-ws-nc-{}", std::process::id()));

        let cmd = command(None);
        let result = verify(request(&scratch, &workspace, &cmd, &[]))
            .await
            .unwrap();
        assert!(matches!(
            result,
            Verified::Unavailable(Unavailable::NotConfigured)
        ));

        let blank = command(Some("   "));
        let result = verify(request(&scratch, &workspace, &blank, &[]))
            .await
            .unwrap();
        assert!(matches!(
            result,
            Verified::Unavailable(Unavailable::NotConfigured)
        ));
    }

    #[tokio::test]
    async fn an_unborn_head_is_a_result_not_an_error() {
        let scratch = Scratch::new("unborn");
        let repo = Repository::init(scratch.path()).unwrap();
        let mut config = repo.config().unwrap();
        config.set_str("user.name", "Test").unwrap();
        config.set_str("user.email", "test@local").unwrap();
        let workspace = std::env::temp_dir().join(format!("devloop-ws-unb-{}", std::process::id()));

        let cmd = command(Some("true"));
        let result = verify(request(&scratch, &workspace, &cmd, &[]))
            .await
            .unwrap();
        assert!(matches!(
            result,
            Verified::Unavailable(Unavailable::UnbornHead)
        ));
    }

    #[tokio::test]
    async fn a_non_git_project_cannot_be_verified() {
        let scratch = Scratch::new("nongit");
        let workspace = std::env::temp_dir().join(format!("devloop-ws-ng-{}", std::process::id()));
        let cmd = command(Some("true"));
        let mut req = request(&scratch, &workspace, &cmd, &[]);
        req.is_git = false;
        let result = verify(req).await.unwrap();
        assert!(matches!(result, Verified::Unavailable(Unavailable::NotGit)));
    }

    #[test]
    fn start_is_not_verifiable() {
        assert!(is_verifiable(Stage::Build));
        assert!(is_verifiable(Stage::Test));
        assert!(!is_verifiable(Stage::Start));
    }
}
