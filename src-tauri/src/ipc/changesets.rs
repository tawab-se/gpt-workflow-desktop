//! Changeset and run commands. AGENTS.md section 19: `get_changeset`,
//! `get_changeset_diff`, `reject_changeset`, `apply_changeset`, `get_run`.
//!
//! Section 10: the diff shown is generated from the validated changeset
//! against the current working tree (decision C9). For an *applied*
//! changeset the "current tree" already contains the change, so the
//! pre-image comes from the run's checkpoint instead — the commit for a Git
//! project, the snapshot directory otherwise.

use std::path::Path;

use serde::Serialize;
use tauri::{AppHandle, State};

use super::error::IpcError;
use crate::changeset;
use crate::changeset::diff::{self, FileDiff, FileSummary};
use crate::changeset::validate::{self, Validation};
use crate::git::checkpoint;
use crate::logging;
use crate::platform;
use crate::runner;
use crate::store::changesets::{self as cs_store, Changeset, ChangesetStatus, EditRow};
use crate::store::logs::Level;
use crate::store::projects::{self, Project};
use crate::store::runs::{self, Run, RunListItem, RunStep};
use crate::store::Db;

/// A run plus the one fact the card needs that only `run_steps` knows:
/// whether its checkpoint passed (Phase 4 D4 — the precondition for Revert).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSummary {
    #[serde(flatten)]
    pub run: Run,
    pub checkpoint_passed: bool,
}

/// What the transcript card renders.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangesetView {
    pub changeset: Changeset,
    pub files: Vec<FileSummary>,
    /// The latest run for this changeset, if Apply was ever clicked.
    pub run: Option<RunSummary>,
    /// Validation failures, one line each — empty when everything is valid.
    pub reasons: Vec<String>,
    /// True when the model's output never parsed into a changeset at all.
    pub parse_failed: bool,
}

/// The Phase 2 W7 contract, mirrored in `src/lib/ipc.ts`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangesetDiff {
    pub changeset_id: i64,
    pub summary: String,
    pub files: Vec<FileDiff>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunView {
    pub run: Run,
    pub steps: Vec<RunStep>,
}

struct Loaded {
    changeset: Changeset,
    edits: Vec<EditRow>,
    project: Project,
    run: Option<Run>,
}

#[tauri::command]
pub fn get_changeset(
    app: AppHandle,
    db: State<'_, Db>,
    id: i64,
) -> Result<ChangesetView, IpcError> {
    let loaded = load(&db, id)?;
    let parse_failed =
        loaded.edits.is_empty() && loaded.changeset.status == ChangesetStatus::Invalid;
    let validation = validation_for(&app, &loaded)?;
    let run = match loaded.run {
        Some(run) => {
            let checkpoint_passed = db.with(|conn| runs::checkpoint_passed(conn, run.id))?;
            Some(RunSummary {
                run,
                checkpoint_passed,
            })
        }
        None => None,
    };
    Ok(ChangesetView {
        files: diff::file_summaries(&validation),
        reasons: if parse_failed {
            Vec::new()
        } else {
            validation.reasons
        },
        run,
        changeset: loaded.changeset,
        parse_failed,
    })
}

/// Dependencies this changeset adds that the npm registry does not have.
///
/// Separate from `get_changeset` and asynchronous on purpose: this reaches the
/// network, and a proposal must render immediately rather than waiting on a
/// registry lookup. The card asks for it once the proposal is on screen, so
/// the warning arrives a moment later instead of delaying everything.
///
/// An empty result means "nothing to warn about", which also covers being
/// offline — a name that cannot be resolved is never reported as missing.
#[tauri::command]
pub async fn changeset_missing_dependencies(
    db: State<'_, Db>,
    id: i64,
) -> Result<Vec<crate::changeset::dependencies::MissingDependency>, IpcError> {
    let loaded = load(&db, id)?;
    let parsed = match crate::changeset::from_rows(&loaded.changeset.summary, &loaded.edits) {
        Ok(parsed) => parsed,
        // An unparseable changeset has its own error already; there is no
        // manifest to read here.
        Err(_) => return Ok(Vec::new()),
    };
    Ok(crate::changeset::dependencies::missing(&parsed).await)
}

#[tauri::command]
pub fn get_changeset_diff(
    app: AppHandle,
    db: State<'_, Db>,
    id: i64,
) -> Result<ChangesetDiff, IpcError> {
    let loaded = load(&db, id)?;
    let validation = validation_for(&app, &loaded)?;
    Ok(ChangesetDiff {
        changeset_id: loaded.changeset.id,
        summary: loaded.changeset.summary,
        files: diff::file_diffs(&validation),
    })
}

/// Section 10: "rejecting a proposal sets status `rejected` and leaves the
/// working tree untouched." Nothing here reads or writes a file.
#[tauri::command]
pub fn reject_changeset(app: AppHandle, db: State<'_, Db>, id: i64) -> Result<(), IpcError> {
    let changeset = db
        .with(|conn| cs_store::get(conn, id))?
        .ok_or_else(|| IpcError::NotFound(format!("changeset {id}")))?;
    if changeset.status != ChangesetStatus::Proposed {
        return Err(IpcError::InvalidState(format!(
            "changeset {id} is {}; only a proposed changeset can be rejected",
            changeset.status.as_str()
        )));
    }
    if runner::is_paused_repair(&changeset) {
        // Phase 5 E10: rejecting the proposal a run is paused on ends the run.
        runner::reject_paused(&app, &changeset)?;
        return Ok(());
    }
    db.with(|conn| cs_store::set_status(conn, id, ChangesetStatus::Rejected))?;
    logging::audit(
        &db,
        Level::Info,
        "changeset",
        "changeset rejected",
        Some(
            &serde_json::json!({ "changesetId": id, "projectId": changeset.project_id })
                .to_string(),
        ),
    );
    Ok(())
}

/// The Apply gate (section 10). Returns the run as soon as its row exists;
/// stages report through `run:state` and `run:complete`. Apply on a repair
/// proposal a run is paused on continues that run (Phase 5 E10).
#[tauri::command]
pub fn apply_changeset(app: AppHandle, db: State<'_, Db>, id: i64) -> Result<Run, IpcError> {
    let changeset = db
        .with(|conn| cs_store::get(conn, id))?
        .ok_or_else(|| IpcError::NotFound(format!("changeset {id}")))?;
    if runner::is_paused_repair(&changeset) {
        return Ok(runner::resume_run(&app, changeset)?);
    }
    Ok(runner::start_apply_run(&app, id)?)
}

/// Section 8: Cancel. The current process is killed; the run ends
/// `cancelled`.
#[tauri::command]
pub fn cancel_run(app: AppHandle, id: i64) -> Result<(), IpcError> {
    Ok(runner::cancel_run(&app, id)?)
}

#[tauri::command]
pub fn get_run(db: State<'_, Db>, id: i64) -> Result<RunView, IpcError> {
    let run = db
        .with(|conn| runs::get(conn, id))?
        .ok_or_else(|| IpcError::NotFound(format!("run {id}")))?;
    let steps = db.with(|conn| runs::list_steps(conn, id))?;
    Ok(RunView { run, steps })
}

/// Section 11's revert (Phase 4). Reached only from the confirmation
/// dialog's Revert button — never automatically (section 8).
#[tauri::command]
pub fn revert_run(app: AppHandle, id: i64) -> Result<Run, IpcError> {
    Ok(runner::revert_run(&app, id)?)
}

/// The project's timeline: every applied change, in order, with what the user
/// may do to each.
#[tauri::command]
pub fn project_timeline(
    db: State<'_, Db>,
    project_id: i64,
) -> Result<Vec<crate::runner::timeline::TimelineEntry>, IpcError> {
    crate::runner::timeline::timeline(&db, project_id)
        .map_err(|error| IpcError::InvalidInput(error.to_string()))
}

/// Undo every change after `position`. Reverting may jump to any position.
#[tauri::command]
pub fn revert_to_position(
    app: AppHandle,
    project_id: i64,
    position: i64,
) -> Result<Vec<crate::runner::timeline::TimelineEntry>, IpcError> {
    Ok(runner::revert_to_position(&app, project_id, position)?)
}

/// Write back the next reverted change. Only the next one is accepted — the
/// backend refuses a skip rather than trusting the interface to prevent it,
/// because replaying a change onto a tree it never saw would write a state the
/// project never had.
#[tauri::command]
pub fn reapply_changeset(
    app: AppHandle,
    project_id: i64,
    changeset_id: i64,
) -> Result<Vec<crate::runner::timeline::TimelineEntry>, IpcError> {
    Ok(runner::reapply_changeset(&app, project_id, changeset_id)?)
}

/// The Runs tab's list (Phase 4 D7) — one command beyond section 19.
#[tauri::command]
pub fn list_runs(db: State<'_, Db>, project_id: i64) -> Result<Vec<RunListItem>, IpcError> {
    Ok(db.with(|conn| runs::list_for_project(conn, project_id))?)
}

fn load(db: &Db, id: i64) -> Result<Loaded, IpcError> {
    let changeset = db
        .with(|conn| cs_store::get(conn, id))?
        .ok_or_else(|| IpcError::NotFound(format!("changeset {id}")))?;
    let edits = db.with(|conn| cs_store::list_edits(conn, id))?;
    let project = db
        .with(|conn| projects::get(conn, changeset.project_id))?
        .ok_or_else(|| IpcError::NotFound(format!("project {}", changeset.project_id)))?;
    let run = db.with(|conn| runs::latest_for_changeset(conn, id))?;
    Ok(Loaded {
        changeset,
        edits,
        project,
        run,
    })
}

/// A pre-image reader for an applied changeset: the checkpoint commit or
/// the snapshot directory, chosen per run.
type PreImageSource = Box<dyn Fn(&str, &Path) -> Option<String>>;

/// Live validation (decision C9). A parse failure has no edits to validate
/// and yields an empty, all-invalid result.
fn validation_for(app: &AppHandle, loaded: &Loaded) -> Result<Validation, IpcError> {
    let parsed = changeset::from_rows(&loaded.changeset.summary, &loaded.edits)?;
    let root = Path::new(&loaded.project.root_path);

    let applied_run = match (&loaded.changeset.status, &loaded.run) {
        (ChangesetStatus::Applied, Some(run)) => Some(run),
        _ => None,
    };

    let Some(run) = applied_run else {
        return Ok(validate::validate(root, &parsed));
    };

    let source: PreImageSource = match &run.checkpoint_sha {
        Some(sha) => {
            let root = root.to_path_buf();
            let sha = sha.clone();
            // A path inside a nested repository is not in the checkpoint tree;
            // it was snapshotted beside the commit. Fall back to that, or the
            // Diff tab reports an edited file as newly created.
            let dir = checkpoint::snapshot_dir(&platform::runs_dir(app)?, run.id);
            Box::new(move |relative, _| {
                checkpoint::read_at_commit(&root, &sha, relative)
                    .or_else(|| checkpoint::read_snapshot(&dir, relative))
            })
        }
        None => {
            let dir = checkpoint::snapshot_dir(&platform::runs_dir(app)?, run.id);
            Box::new(move |relative, _| checkpoint::read_snapshot(&dir, relative))
        }
    };
    Ok(validate::validate_with(root, &parsed, &*source))
}
