//! The run state machine. AGENTS.md section 4's Runner layer; section 8 is
//! the spec.
//!
//! Phase 3 shipped CHECKPOINT → APPLY; Phase 4 added revert; Phase 5 adds
//! BUILD → START → TEST, repair, cancel, and pause/resume on top of the same
//! rows. The Apply gate (section 10): `start_apply_run` and `resume_run`
//! are the only paths that write to the tree, and both are reached only
//! from the `apply_changeset` command, which is reached only from the Apply
//! button.

pub mod guards;
pub mod pipeline;
pub mod repair;
pub mod stages;
pub mod timeline;
pub mod turn;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use tauri::{AppHandle, Emitter, Manager};
use tokio_util::sync::CancellationToken;

use crate::changeset::{self, apply::Applied, ChangesetError};
use crate::exec::Processes;
use crate::git::{self, checkpoint, CheckpointError, CheckpointRequest, RevertError};
use crate::logging;
use crate::platform::{self, PlatformError};
use crate::store::changesets::{self as cs_store, Changeset, ChangesetStatus, Origin};
use crate::store::logs::Level;
use crate::store::projects::{self, Project, ProjectCommand};
use crate::store::runs::{self, Run, RunStatus, Stage, StepStatus};
use crate::store::settings::{self, GuardSettings};
use crate::store::{messages, Db, StoreError};

/// Projects with a run task in flight. Runs are sequential per project. A
/// run paused on a repair proposal (E10) holds no slot — the database's
/// `running` status covers it, see `has_running_for_project`.
#[derive(Default)]
pub struct ActiveRuns {
    projects: Mutex<HashSet<i64>>,
}

impl ActiveRuns {
    fn try_claim(&self, project_id: i64) -> bool {
        match self.projects.lock() {
            Ok(mut set) => set.insert(project_id),
            Err(_) => false,
        }
    }

    fn release(&self, project_id: i64) {
        if let Ok(mut set) = self.projects.lock() {
            set.remove(&project_id);
        }
    }
}

/// Per-run cancellation (section 8 "the user clicks Cancel").
#[derive(Default)]
pub struct RunControl {
    cancels: Mutex<HashMap<i64, CancellationToken>>,
}

impl RunControl {
    fn register(&self, run_id: i64) -> CancellationToken {
        let token = CancellationToken::new();
        if let Ok(mut map) = self.cancels.lock() {
            map.insert(run_id, token.clone());
        }
        token
    }

    fn cancel(&self, run_id: i64) -> bool {
        match self.cancels.lock() {
            Ok(map) => match map.get(&run_id) {
                Some(token) => {
                    token.cancel();
                    true
                }
                None => false,
            },
            Err(_) => false,
        }
    }

    fn finish(&self, run_id: i64) {
        if let Ok(mut map) = self.cancels.lock() {
            map.remove(&run_id);
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RunnerError {
    #[error("{0}")]
    Store(#[from] StoreError),

    #[error("changeset {0} was not found")]
    NotFound(i64),

    #[error("project {0} was not found")]
    ProjectNotFound(i64),

    #[error("changeset {id} is {status}; only a proposed changeset can be applied")]
    InvalidState { id: i64, status: &'static str },

    #[error("a run is already in progress for this project")]
    RunInProgress,

    #[error("run {0} was not found")]
    RunNotFound(i64),

    #[error("run {0} is still running; wait for it to finish before reverting")]
    RunActive(i64),

    #[error("run {0} is not running")]
    RunNotActive(i64),

    #[error("run {0} has no checkpoint to revert to — nothing was written by it")]
    NoCheckpoint(i64),

    #[error("run {0} has already been reverted")]
    AlreadyReverted(i64),

    /// A timeline move refused or failed. The message is the timeline's own,
    /// which already says what the user has to do about it.
    #[error("{0}")]
    Timeline(String),

    #[error("run {0} is not paused on this proposal")]
    NotPaused(i64),

    #[error("{0}")]
    Platform(#[from] PlatformError),

    #[error("revert failed: {0}")]
    Revert(#[from] RevertError),
}

impl RunnerError {
    pub fn code(&self) -> &'static str {
        match self {
            RunnerError::Store(_) => "store_error",
            RunnerError::NotFound(_)
            | RunnerError::ProjectNotFound(_)
            | RunnerError::RunNotFound(_) => "not_found",
            RunnerError::InvalidState { .. }
            | RunnerError::RunActive(_)
            | RunnerError::RunNotActive(_)
            | RunnerError::NoCheckpoint(_)
            | RunnerError::AlreadyReverted(_)
            | RunnerError::NotPaused(_) => "invalid_state",
            RunnerError::RunInProgress => "run_in_progress",
            RunnerError::Platform(_) => "platform_error",
            RunnerError::Revert(_) => "revert_failed",
            RunnerError::Timeline(_) => "timeline_refused",
        }
    }
}

/// Why CHECKPOINT or APPLY failed. Each maps to a stable code.
#[derive(Debug, thiserror::Error)]
pub enum StageFailure {
    #[error("checkpoint could not be created — nothing was written: {0}")]
    Checkpoint(#[from] CheckpointError),

    #[error("the changeset no longer matches the working tree — nothing was written: {}", .0.join("; "))]
    Invalid(Vec<String>),

    #[error("{0}")]
    Apply(ChangesetError),

    #[error("{0}")]
    Malformed(ChangesetError),

    #[error("{0}")]
    Store(#[from] StoreError),

    #[error("{0}")]
    Platform(#[from] PlatformError),
}

impl StageFailure {
    pub fn code(&self) -> &'static str {
        match self {
            StageFailure::Checkpoint(_) => "checkpoint_failed",
            StageFailure::Invalid(_) => "changeset_invalid",
            StageFailure::Apply(_) => "apply_failed",
            StageFailure::Malformed(_) => "changeset_invalid",
            StageFailure::Store(_) => "store_error",
            StageFailure::Platform(_) => "platform_error",
        }
    }
}

/// Everything one run's task needs. Built once by `start_apply_run` or
/// `resume_run`; guards are read from settings at that moment (section 14).
pub struct RunContext {
    pub app: AppHandle,
    pub run_id: i64,
    /// The initial proposal — what `run:state` events are keyed on in the UI.
    pub changeset_id: i64,
    pub project: Project,
    pub conversation_id: i64,
    pub guards: GuardSettings,
    pub commands: Vec<ProjectCommand>,
    pub cancel: CancellationToken,
    pub runs_dir: PathBuf,
    /// The user's request that led to the initial proposal (section 8's
    /// repair message names it).
    pub original_request: String,
    pub model: String,
    pub base_url: String,
}

impl RunContext {
    pub fn db(&self) -> tauri::State<'_, Db> {
        self.app.state::<Db>()
    }

    pub fn processes(&self) -> tauri::State<'_, Processes> {
        self.app.state::<Processes>()
    }

    pub fn root(&self) -> &Path {
        Path::new(&self.project.root_path)
    }
}

/// Section 10: the Apply button on an initial proposal. Creates the run,
/// claims the project, and hands the pipeline to a tokio task. Returns as
/// soon as the `runs` row exists; progress arrives as events.
pub fn start_apply_run(app: &AppHandle, changeset_id: i64) -> Result<Run, RunnerError> {
    let db = app.state::<Db>();
    let active = app.state::<ActiveRuns>();

    let changeset = db
        .with(|conn| cs_store::get(conn, changeset_id))?
        .ok_or(RunnerError::NotFound(changeset_id))?;
    if changeset.status != ChangesetStatus::Proposed {
        return Err(RunnerError::InvalidState {
            id: changeset.id,
            status: changeset.status.as_str(),
        });
    }
    let project = db
        .with(|conn| projects::get(conn, changeset.project_id))?
        .ok_or(RunnerError::ProjectNotFound(changeset.project_id))?;

    if db.with(|conn| runs::has_running_for_project(conn, project.id))?
        || !active.try_claim(project.id)
    {
        return Err(RunnerError::RunInProgress);
    }

    let guards = db.with(settings::get).map(|s| s.guards);
    let run = db.with(|conn| {
        let guards = settings::get(conn)?.guards;
        runs::create(conn, project.id, changeset.id, guards.max_repair_attempts)
    });
    let run = match (run, guards) {
        (Ok(run), Ok(_)) => run,
        (Err(err), _) | (_, Err(err)) => {
            active.release(project.id);
            return Err(err.into());
        }
    };

    let ctx = match build_context(app, &run, &project, &changeset) {
        Ok(ctx) => ctx,
        Err(err) => {
            active.release(project.id);
            let _ = db.with(|conn| runs::set_status(conn, run.id, RunStatus::Failed));
            return Err(err);
        }
    };

    logging::audit(
        &db,
        Level::Info,
        "runner",
        "run started",
        Some(
            &serde_json::json!({
                "runId": run.id,
                "projectId": project.id,
                "changesetId": changeset.id,
                "attemptsLimit": run.attempts_limit,
            })
            .to_string(),
        ),
    );
    emit_state(app, run.id, changeset.id, "running");

    tauri::async_runtime::spawn(async move {
        pipeline::run_new(ctx, changeset).await;
    });

    Ok(run)
}

/// Section 10 with `confirm_each_repair` on (E10): Apply on a repair
/// proposal continues the run that paused on it.
pub fn resume_run(app: &AppHandle, repair: Changeset) -> Result<Run, RunnerError> {
    let db = app.state::<Db>();
    let active = app.state::<ActiveRuns>();

    let run_id = repair.run_id.ok_or(RunnerError::NotFound(repair.id))?;
    let run = db
        .with(|conn| runs::get(conn, run_id))?
        .ok_or(RunnerError::RunNotFound(run_id))?;
    if run.status != RunStatus::Running {
        return Err(RunnerError::NotPaused(run_id));
    }
    if repair.status != ChangesetStatus::Proposed {
        return Err(RunnerError::InvalidState {
            id: repair.id,
            status: repair.status.as_str(),
        });
    }
    let project = db
        .with(|conn| projects::get(conn, run.project_id))?
        .ok_or(RunnerError::ProjectNotFound(run.project_id))?;
    if !active.try_claim(project.id) {
        return Err(RunnerError::RunInProgress);
    }

    let initial = db
        .with(|conn| cs_store::get(conn, run.changeset_id))?
        .ok_or(RunnerError::NotFound(run.changeset_id))?;
    let ctx = match build_context(app, &run, &project, &initial) {
        Ok(ctx) => ctx,
        Err(err) => {
            active.release(project.id);
            return Err(err);
        }
    };

    logging::audit(
        &db,
        Level::Info,
        "runner",
        "run resumed",
        Some(
            &serde_json::json!({
                "runId": run.id,
                "projectId": project.id,
                "changesetId": repair.id,
                "repairAttempt": repair.repair_attempt,
            })
            .to_string(),
        ),
    );
    emit_state(app, run.id, run.changeset_id, "running");

    tauri::async_runtime::spawn(async move {
        pipeline::run_resume(ctx, repair).await;
    });

    Ok(run)
}

/// Reject on a repair proposal the run is paused on: the run ends
/// `cancelled` (E10) and the proposal is `rejected`.
pub fn reject_paused(app: &AppHandle, repair: &Changeset) -> Result<(), RunnerError> {
    let db = app.state::<Db>();
    let run_id = repair.run_id.ok_or(RunnerError::NotFound(repair.id))?;
    let run = db
        .with(|conn| runs::get(conn, run_id))?
        .ok_or(RunnerError::RunNotFound(run_id))?;
    if run.status != RunStatus::Running {
        return Err(RunnerError::NotPaused(run_id));
    }
    db.with(|conn| cs_store::set_status(conn, repair.id, ChangesetStatus::Rejected))?;
    db.with(|conn| runs::set_status(conn, run_id, RunStatus::Cancelled))?;
    app.state::<Processes>()
        .kill_run_processes(run_id, run.project_id);
    logging::audit(
        &db,
        Level::Info,
        "runner",
        "run cancelled — repair proposal rejected",
        Some(&serde_json::json!({ "runId": run_id, "changesetId": repair.id }).to_string()),
    );
    app.emit(
        "run:complete",
        &serde_json::json!({
            "runId": run_id,
            "changesetId": run.changeset_id,
            "status": RunStatus::Cancelled,
            "message": "Cancelled — the repair proposal was rejected.",
        }),
    )
    .ok();
    Ok(())
}

/// Section 8: "the user clicks Cancel → `cancelled`, with any running child
/// process killed." The task observes the token and finishes the run.
pub fn cancel_run(app: &AppHandle, run_id: i64) -> Result<(), RunnerError> {
    let db = app.state::<Db>();
    let run = db
        .with(|conn| runs::get(conn, run_id))?
        .ok_or(RunnerError::RunNotFound(run_id))?;
    if run.status != RunStatus::Running {
        return Err(RunnerError::RunNotActive(run_id));
    }
    let signalled = app.state::<RunControl>().cancel(run_id);
    app.state::<Processes>()
        .kill_run_processes(run_id, run.project_id);
    if !signalled {
        // Paused (no task) — finish it here.
        db.with(|conn| runs::set_status(conn, run_id, RunStatus::Cancelled))?;
        if let Some(pending) = db.with(|conn| cs_store::pending_repair_for_run(conn, run_id))? {
            db.with(|conn| cs_store::set_status(conn, pending.id, ChangesetStatus::Rejected))?;
        }
        app.emit(
            "run:complete",
            &serde_json::json!({
                "runId": run_id,
                "changesetId": run.changeset_id,
                "status": RunStatus::Cancelled,
                "message": "Cancelled.",
            }),
        )
        .ok();
    }
    logging::audit(
        &db,
        Level::Info,
        "runner",
        "run cancel requested",
        Some(&serde_json::json!({ "runId": run_id, "projectId": run.project_id }).to_string()),
    );
    Ok(())
}

/// Startup (E10): a `running` run with a pending repair proposal is paused
/// and stays that way; one without is marked `failed` as interrupted.
pub fn recover_interrupted(db: &Db) {
    let running = match db.with(runs::list_running) {
        Ok(r) => r,
        Err(_) => return,
    };
    for run in running {
        let pending = db
            .with(|conn| cs_store::pending_repair_for_run(conn, run.id))
            .ok()
            .flatten();
        if pending.is_some() {
            continue;
        }
        let _ = db.with(|conn| runs::set_status(conn, run.id, RunStatus::Failed));
        logging::audit(
            db,
            Level::Warn,
            "runner",
            "run interrupted by a previous shutdown",
            Some(&serde_json::json!({ "runId": run.id, "projectId": run.project_id }).to_string()),
        );
    }
}

/// Every path this revert will restore, across the run's changesets.
///
/// The same set the revert itself walks, so the decision to keep a server
/// running is made against exactly the files that are about to change.
fn reverted_paths(db: &Db, run: &Run) -> Vec<String> {
    let mut ids = vec![run.changeset_id];
    if let Ok(repairs) = db.with(|conn| cs_store::list_for_run(conn, run.id)) {
        ids.extend(
            repairs
                .into_iter()
                .filter(|c| c.status == ChangesetStatus::Applied)
                .map(|c| c.id),
        );
    }
    let mut paths = Vec::new();
    for id in ids {
        match db.with(|conn| cs_store::list_edits(conn, id)) {
            Ok(edits) => paths.extend(edits.into_iter().map(|edit| edit.path)),
            // Unreadable paths must not be read as "nothing needs a restart",
            // so a sentinel that always forces one is pushed instead.
            Err(_) => paths.push("package.json".to_owned()),
        }
    }
    paths
}

/// How long to wait for the app's own address to answer before deciding no
/// server is there. Loopback answers immediately or not at all.
const SERVING_PROBE: std::time::Duration = std::time::Duration::from_millis(400);

/// Whether something is already serving this project's address.
///
/// The tracked pid is the fast answer, but it is in-memory and does not
/// survive a restart of this app: a dev server the user left running would be
/// forgotten, and the START stage would spawn a second one onto a port the
/// first still holds. So a project that reports no tracked process is also
/// asked over TCP, which is the fact that actually matters.
pub(crate) fn serving(ctx: &RunContext) -> bool {
    if ctx.processes().has_start(ctx.project.id) {
        return true;
    }
    let Some(url) = ctx.project.app_url.as_deref().map(str::trim) else {
        return false;
    };
    let Some(address) = crate::ipc::open::listen_address(url) else {
        return false;
    };
    // Resolve and connect synchronously: this runs on a blocking stage path,
    // and the whole probe is bounded well under a second.
    let Ok(mut resolved) = std::net::ToSocketAddrs::to_socket_addrs(&address) else {
        return false;
    };
    resolved.any(|socket| std::net::TcpStream::connect_timeout(&socket, SERVING_PROBE).is_ok())
}

/// Whether this run's START stage can leave the running server alone.
///
/// True only when a server is actually up for this project and nothing the run
/// changed needs a restart. Every other case falls through to the normal
/// kill-and-respawn, so a first run, a stopped server, or a config edit all
/// behave exactly as before.
pub(crate) fn reuse_running_server(ctx: &RunContext) -> bool {
    if !serving(ctx) {
        return false;
    }
    let db = ctx.db();

    // Every changeset this run applied: the initial proposal and any repairs.
    let mut ids = vec![ctx.changeset_id];
    if let Ok(repairs) = db.with(|conn| cs_store::list_for_run(conn, ctx.run_id)) {
        ids.extend(repairs.into_iter().map(|c| c.id));
    }

    for id in ids {
        let Ok(edits) = db.with(|conn| cs_store::list_edits(conn, id)) else {
            // The paths could not be read, so the safe answer is the old one.
            return false;
        };
        if edits.iter().any(|edit| needs_restart(&edit.path)) {
            return false;
        }
    }
    true
}

/// Whether a changed file forces the dev server to restart.
///
/// A dev server watches the project and applies most edits itself, which is
/// the whole point of running one: a component change should appear in the
/// preview immediately, keeping scroll position and form state, rather than
/// costing a rebuild and a restart. Killing a healthy server for an edit it
/// would have hot-reloaded throws that away for nothing.
///
/// These are the files it cannot pick up, because they are read once when the
/// process boots: its own configuration, the dependency manifest and lockfile,
/// and the environment. Matched on the file name so a config in a workspace
/// package is caught as well as one at the root.
fn needs_restart(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let lower = name.to_lowercase();

    // `.env`, `.env.local`, `.env.production` — all read at boot.
    if lower == ".env" || lower.starts_with(".env.") {
        return true;
    }
    if matches!(
        lower.as_str(),
        "package.json"
            | "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "bun.lockb"
            | "tsconfig.json"
            | "jsconfig.json"
            | "cargo.toml"
            | "go.mod"
            | "requirements.txt"
            | "pyproject.toml"
            | "gemfile"
            | "composer.json"
            | "dockerfile"
    ) {
        return true;
    }

    // Framework and tooling configuration: `next.config.js`, `vite.config.ts`,
    // `tailwind.config.cjs`, `angular.json`, and the rest of that family.
    let stem = lower.split('.').next().unwrap_or("");
    let is_config = lower.contains(".config.") || lower.ends_with(".config");
    if is_config
        && matches!(
            stem,
            "next"
                | "vite"
                | "nuxt"
                | "svelte"
                | "astro"
                | "remix"
                | "webpack"
                | "rollup"
                | "rspack"
                | "tailwind"
                | "postcss"
                | "babel"
                | "vue"
                | "metro"
                | "craco"
                | "jest"
                | "vitest"
        )
    {
        return true;
    }
    matches!(
        lower.as_str(),
        "angular.json" | "nx.json" | "svelte.config.js"
    )
}

/// Revert to the run's checkpoint. AGENTS.md section 11; Phase 4 D1/D2/D8,
/// Phase 5 E12 (kill first).
pub fn revert_run(app: &AppHandle, run_id: i64) -> Result<Run, RunnerError> {
    let db = app.state::<Db>();
    let active = app.state::<ActiveRuns>();

    let run = db
        .with(|conn| runs::get(conn, run_id))?
        .ok_or(RunnerError::RunNotFound(run_id))?;
    if !run.status.is_terminal() {
        return Err(RunnerError::RunActive(run_id));
    }
    if run.reverted_at.is_some() {
        return Err(RunnerError::AlreadyReverted(run_id));
    }
    if !db.with(|conn| runs::checkpoint_passed(conn, run_id))? {
        return Err(RunnerError::NoCheckpoint(run_id));
    }
    let project = db
        .with(|conn| projects::get(conn, run.project_id))?
        .ok_or(RunnerError::ProjectNotFound(run.project_id))?;

    if !active.try_claim(project.id) {
        return Err(RunnerError::RunInProgress);
    }
    let result = do_revert(app, &db, &run, &project);
    active.release(project.id);

    let (label, level, message) = match &result {
        Ok(()) => (
            run.checkpoint_sha
                .clone()
                .unwrap_or_else(|| "snapshot".to_owned()),
            Level::Info,
            "run reverted",
        ),
        Err(err) => (err.to_string(), Level::Error, "revert failed"),
    };
    logging::audit(
        &db,
        level,
        "runner",
        message,
        Some(
            &serde_json::json!({
                "runId": run_id,
                "projectId": project.id,
                "changesetId": run.changeset_id,
                "sha": run.checkpoint_sha,
                "detail": label,
            })
            .to_string(),
        ),
    );
    result?;

    db.with(|conn| runs::mark_reverted(conn, run_id))?;
    // The edits are no longer on disk, so the changeset must stop claiming
    // they are. Without this the interface keeps an Applied badge over a file
    // that no longer contains the change.
    db.with(|conn| cs_store::set_status(conn, run.changeset_id, ChangesetStatus::Reverted))?;
    emit_state(app, run_id, run.changeset_id, "reverted");
    db.with(|conn| runs::get(conn, run_id))?
        .ok_or(RunnerError::RunNotFound(run_id))
}

/// Move a project along its timeline, in either direction.
///
/// The counterpart to `revert_run` for the timeline: it owns the per-project
/// claim, performs the move, and puts the dev server back the way the old
/// revert does. The claim is held for the whole move rather than per changeset,
/// because reverting twelve positions is one operation as far as the project is
/// concerned — a run starting halfway through would apply to a tree that is
/// still being walked.
fn move_timeline<F>(
    app: &AppHandle,
    project_id: i64,
    describe: &str,
    move_files: F,
) -> Result<Vec<timeline::TimelineEntry>, RunnerError>
where
    F: FnOnce(&Db, &Path) -> Result<Vec<String>, timeline::TimelineError>,
{
    let db = app.state::<Db>();
    let project = db
        .with(|conn| projects::get(conn, project_id))?
        .ok_or(RunnerError::ProjectNotFound(project_id))?;

    let active = app.state::<ActiveRuns>();
    if !active.try_claim(project.id) {
        return Err(RunnerError::RunInProgress);
    }

    let root = std::path::PathBuf::from(&project.root_path);

    // A server that can hot-reload what changed is left running, exactly as on
    // revert; one facing a config change is stopped and started again. Decided
    // before the move, because afterwards the paths are already written.
    let serving = app.state::<Processes>().has_start(project.id);

    let outcome = move_files(&db, &root);

    let (touched, error) = match outcome {
        Ok(touched) => (touched, None),
        Err(error) => (Vec::new(), Some(error)),
    };

    let restart_needed = serving && touched.iter().any(|path| needs_restart(path));
    if restart_needed {
        app.state::<Processes>().kill_project_start(project.id);
    }

    active.release(project.id);

    if let Some(error) = error {
        logging::audit(
            &db,
            Level::Warn,
            "runner",
            "timeline move failed",
            Some(
                &serde_json::json!({
                    "projectId": project.id,
                    "operation": describe,
                    "error": error.to_string(),
                })
                .to_string(),
            ),
        );
        return Err(RunnerError::Timeline(error.to_string()));
    }

    logging::audit(
        &db,
        Level::Info,
        "runner",
        "timeline moved",
        Some(
            &serde_json::json!({
                "projectId": project.id,
                "operation": describe,
                "files": touched.len(),
                "restarted": restart_needed,
            })
            .to_string(),
        ),
    );

    if restart_needed {
        restart_start_command(app, &db, &project);
    }

    // The interface reads the whole timeline back rather than patching one
    // entry: a move changes the state of every position after it, and which
    // one is re-appliable next.
    let entries = timeline::timeline(&db, project.id)
        .map_err(|error| RunnerError::Timeline(error.to_string()))?;
    let _ = app.emit(
        "project:timeline",
        &serde_json::json!({ "projectId": project.id }),
    );
    Ok(entries)
}

/// Undo every change after `position`.
pub fn revert_to_position(
    app: &AppHandle,
    project_id: i64,
    position: i64,
) -> Result<Vec<timeline::TimelineEntry>, RunnerError> {
    move_timeline(app, project_id, "revert_to", |db, root| {
        timeline::revert_to(db, root, project_id, position)
    })
}

/// Write back the next reverted change, and only that one.
pub fn reapply_changeset(
    app: &AppHandle,
    project_id: i64,
    changeset_id: i64,
) -> Result<Vec<timeline::TimelineEntry>, RunnerError> {
    move_timeline(app, project_id, "reapply", |db, root| {
        timeline::reapply_next(db, root, project_id, changeset_id)
    })
}

fn do_revert(app: &AppHandle, db: &Db, run: &Run, project: &Project) -> Result<(), RunnerError> {
    let root = Path::new(&project.root_path);

    // Section 11: kill every process this run started before touching the
    // tree (Phase 5 E12 — Phase 4's insertion point, now real).
    //
    // Restoring a checkpoint is more file writes, and a dev server watches for
    // exactly that: undoing an edit reaches the preview the same way making it
    // did. So a server that can hot-reload what is about to change is left
    // running, and only one facing a config change is stopped and started
    // again.
    let serving = app.state::<Processes>().has_start(project.id);
    let reload_in_place = serving
        && reverted_paths(db, run)
            .iter()
            .all(|path| !needs_restart(path));
    let killed = if reload_in_place {
        app.state::<Processes>().kill_run_only(run.id)
    } else {
        app.state::<Processes>()
            .kill_run_processes(run.id, project.id)
    };
    let was_serving = serving && !reload_in_place;
    if !killed.is_empty() {
        logging::audit(
            db,
            Level::Info,
            "exec",
            "processes killed before revert",
            Some(
                &serde_json::json!({
                    "runId": run.id,
                    "pids": killed,
                    "keptServer": reload_in_place,
                })
                .to_string(),
            ),
        );
    }

    match &run.checkpoint_sha {
        Some(sha) => {
            // Every changeset the run applied: the initial one and its
            // repairs (E6) — their created files are what a reset leaves
            // behind (Phase 4 D1).
            let mut ids = vec![run.changeset_id];
            ids.extend(
                db.with(|conn| cs_store::list_for_run(conn, run.id))?
                    .into_iter()
                    .filter(|c| c.status == ChangesetStatus::Applied)
                    .map(|c| c.id),
            );
            let mut created: Vec<String> = Vec::new();
            for id in ids {
                created.extend(
                    db.with(|conn| cs_store::list_edits(conn, id))?
                        .into_iter()
                        .filter(|e| e.op == crate::store::changesets::EditOp::Create)
                        .map(|e| e.path),
                );
            }
            git::revert_to_commit(root, sha, &created)?;

            // A checkpoint commit cannot contain paths inside a nested
            // repository, so `reset --hard` leaves them untouched. Those were
            // snapshotted alongside the commit; restore them if this run has
            // one. Presence on disk is the signal, so a revert still works
            // after a restart with nothing in hand.
            let dir = checkpoint::snapshot_dir(&platform::runs_dir(app)?, run.id);
            if dir.join(checkpoint::MANIFEST_FILE).is_file() {
                git::restore_snapshot(root, &dir)?;
            }
        }
        None => {
            let dir = checkpoint::snapshot_dir(&platform::runs_dir(app)?, run.id);
            git::restore_snapshot(root, &dir)?;
        }
    }

    // The tree is back; put the user's server back with it.
    if was_serving {
        restart_start_command(app, db, project);
    }
    Ok(())
}

/// Start the project's saved start command again after a revert.
///
/// Only ever called when a server was running before the revert killed it, so
/// this restores what the user had rather than starting something they never
/// asked for. Failure is logged and otherwise ignored: the revert itself
/// succeeded, and refusing to report that because a dev server did not come
/// back would be the wrong trade.
fn restart_start_command(app: &AppHandle, db: &Db, project: &Project) {
    let command = db
        .with(|conn| projects::commands_for(conn, project.id))
        .ok()
        .and_then(|commands| {
            commands
                .into_iter()
                .find(|c| c.stage == projects::Stage::Start && c.enabled)
                .filter(|c| {
                    c.command
                        .as_deref()
                        .is_some_and(|text| !text.trim().is_empty())
                })
        });
    let Some(config) = command else { return };
    let text = config.command.clone().unwrap_or_default();

    let root = Path::new(&project.root_path);
    let cwd = match config.working_dir.trim().trim_start_matches(['/', '\\']) {
        "" | "." => root.to_path_buf(),
        relative => root.join(relative),
    };
    let mut env: Vec<(String, String)> =
        serde_json::from_str::<std::collections::HashMap<String, String>>(&config.env_json)
            .map(|map| map.into_iter().collect())
            .unwrap_or_default();
    // The same port the stage would have used, or the restarted server would
    // come back on a different one than the preview is watching.
    let text =
        crate::projects::port::apply_to_command(project.app_url.as_deref(), root, &text, &mut env)
            .unwrap_or(text);

    match crate::exec::spawn(&crate::exec::StageCommand {
        command: &text,
        shell: config.shell,
        cwd: &cwd,
        env: &env,
    }) {
        Ok(running) => {
            let pid = running.pid;
            app.state::<Processes>().track_start(project.id, pid);
            // The child's output must be consumed or the process blocks once
            // the pipe fills. Nothing reads it here, so it is drained and
            // discarded on a detached task.
            tauri::async_runtime::spawn(async move {
                let mut lines = running.lines;
                while lines.recv().await.is_some() {}
            });
            logging::audit(
                db,
                Level::Info,
                "exec",
                "start command restarted after revert",
                Some(
                    &serde_json::json!({ "projectId": project.id, "pid": pid, "command": text })
                        .to_string(),
                ),
            );
        }
        Err(error) => logging::audit(
            db,
            Level::Warn,
            "exec",
            "the start command could not be restarted after revert",
            Some(
                &serde_json::json!({ "projectId": project.id, "error": error.to_string() })
                    .to_string(),
            ),
        ),
    }
}

fn build_context(
    app: &AppHandle,
    run: &Run,
    project: &Project,
    initial: &Changeset,
) -> Result<RunContext, RunnerError> {
    let db = app.state::<Db>();
    let settings = db.with(settings::get)?;
    let commands = db.with(|conn| projects::commands_for(conn, project.id))?;
    let runs_dir = platform::runs_dir(app)?;
    let original_request = db.with(|conn| {
        let rows = messages::list(conn, initial.conversation_id)?;
        Ok(repair::original_request(&rows, initial.id))
    })?;
    let cancel = app.state::<RunControl>().register(run.id);

    Ok(RunContext {
        app: app.clone(),
        run_id: run.id,
        changeset_id: run.changeset_id,
        project: project.clone(),
        conversation_id: initial.conversation_id,
        guards: settings.guards,
        commands,
        cancel,
        runs_dir,
        original_request,
        model: settings.model,
        base_url: settings.provider_base_url,
    })
}

/// Every run ends here exactly once: status, audit, `run:complete`, and the
/// slot and token released.
pub(crate) fn finish_run(ctx: &RunContext, status: RunStatus, message: String, code: &str) {
    let db = ctx.db();
    let run = db.with(|conn| runs::get(conn, ctx.run_id)).ok().flatten();
    let changeset_id = run.map(|r| r.changeset_id).unwrap_or(0);
    let _ = db.with(|conn| runs::set_status(conn, ctx.run_id, status));

    let (level, title) = match status {
        RunStatus::Succeeded => (Level::Info, "run succeeded"),
        RunStatus::Cancelled => (Level::Info, "run cancelled"),
        RunStatus::AttemptsExhausted => (Level::Warn, "run ended: attempts exhausted"),
        RunStatus::BudgetExceeded => (Level::Warn, "run ended: budget exceeded"),
        RunStatus::Failed => (Level::Error, "run failed"),
        RunStatus::Running => (Level::Error, "run left running"),
    };
    logging::audit(
        &db,
        level,
        "runner",
        title,
        Some(
            &serde_json::json!({
                "runId": ctx.run_id,
                "projectId": ctx.project.id,
                "changesetId": changeset_id,
                "code": code,
                "message": message,
            })
            .to_string(),
        ),
    );
    // Every changeset this run touched, not only the one it started from.
    //
    // A repair is its own changeset with its own id, and its card is the one
    // showing the live stage — `repair_apply` emits `run:state` under the
    // repair's id. Announcing completion under the original id alone left the
    // repair card's spinner running forever: the run had finished and failed,
    // while the interface still said "Applying…" with no way to tell the
    // difference from work in progress.
    let repairs = db
        .with(|conn| cs_store::list_for_run(conn, ctx.run_id))
        .map(|found| found.into_iter().map(|c| c.id).collect::<Vec<_>>())
        .unwrap_or_default();
    for id in completed_changeset_ids(changeset_id, &repairs) {
        ctx.app
            .emit(
                "run:complete",
                &serde_json::json!({
                    "runId": ctx.run_id,
                    "changesetId": id,
                    "status": status,
                    "message": message,
                }),
            )
            .ok();
    }

    release(ctx);
}

/// Which changesets a finishing run must announce, the original first.
///
/// Separated from the emit so the rule can be tested: a repair carries its own
/// changeset id and its own card, and missing one leaves that card spinning
/// after the run has already stopped.
fn completed_changeset_ids(original: i64, repairs: &[i64]) -> Vec<i64> {
    let mut ids = vec![original];
    for id in repairs {
        if !ids.contains(id) {
            ids.push(*id);
        }
    }
    ids
}

/// Pause (E10): the task ends, the run stays `running`, the slot is freed.
pub(crate) fn pause_run(ctx: &RunContext, repair_changeset_id: i64) {
    let db = ctx.db();
    let run = db.with(|conn| runs::get(conn, ctx.run_id)).ok().flatten();
    let changeset_id = run.map(|r| r.changeset_id).unwrap_or(0);
    logging::audit(
        &db,
        Level::Info,
        "runner",
        "run paused for repair confirmation",
        Some(
            &serde_json::json!({
                "runId": ctx.run_id,
                "projectId": ctx.project.id,
                "repairChangesetId": repair_changeset_id,
            })
            .to_string(),
        ),
    );
    emit_state(&ctx.app, ctx.run_id, changeset_id, "paused");
    release(ctx);
}

fn release(ctx: &RunContext) {
    ctx.app.state::<RunControl>().finish(ctx.run_id);
    ctx.app.state::<ActiveRuns>().release(ctx.project.id);
}

pub(crate) fn emit_state(app: &AppHandle, run_id: i64, changeset_id: i64, state: &str) {
    app.emit(
        "run:state",
        &serde_json::json!({ "runId": run_id, "changesetId": changeset_id, "state": state }),
    )
    .ok();
}

pub(crate) fn emit_step(app: &AppHandle, db: &Db, run_id: i64, step_id: i64) {
    if let Ok(Some(step)) = db.with(|conn| runs::get_step(conn, step_id)) {
        app.emit(
            "run:step",
            &serde_json::json!({ "runId": run_id, "step": step }),
        )
        .ok();
    }
}

pub(crate) fn elapsed(started: Instant) -> i64 {
    i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX)
}

/// CHECKPOINT → APPLY for the initial proposal (Phase 3, unchanged in
/// substance). Synchronous; the pipeline calls it under `spawn_blocking`.
pub(crate) fn initial_apply(
    app: &AppHandle,
    db: &Db,
    run_id: i64,
    changeset: &Changeset,
    project: &Project,
) -> Result<Applied, StageFailure> {
    let root = Path::new(&project.root_path);
    let edits = db.with(|conn| cs_store::list_edits(conn, changeset.id))?;
    let parsed =
        changeset::from_rows(&changeset.summary, &edits).map_err(StageFailure::Malformed)?;

    // --- CHECKPOINT (section 8 stage 1, section 11) ----------------------
    emit_state(app, run_id, changeset.id, "checkpoint");
    let step =
        db.with(|conn| runs::add_step(conn, run_id, 0, Stage::Checkpoint, StepStatus::Running))?;
    emit_step(app, db, run_id, step);
    let started = Instant::now();

    let touched: Vec<String> = edits.iter().map(|e| e.path.clone()).collect();
    let runs_dir = platform::runs_dir(app)?;
    let checkpoint = git::create_checkpoint(CheckpointRequest {
        root,
        is_git: project.is_git,
        run_id,
        touched: &touched,
        runs_dir: &runs_dir,
    });

    let checkpoint = match checkpoint {
        Ok(cp) => cp,
        Err(err) => {
            let excerpt = err.to_string();
            db.with(|conn| {
                runs::finish_step(
                    conn,
                    step,
                    StepStatus::Failed,
                    elapsed(started),
                    Some(&excerpt),
                )
            })?;
            emit_step(app, db, run_id, step);
            return Err(StageFailure::Checkpoint(err));
        }
    };
    db.with(|conn| runs::set_checkpoint(conn, run_id, checkpoint.sha()))?;
    db.with(|conn| runs::finish_step(conn, step, StepStatus::Passed, elapsed(started), None))?;
    emit_step(app, db, run_id, step);
    logging::audit(
        db,
        Level::Info,
        "runner",
        "checkpoint created",
        Some(
            &serde_json::json!({
                "runId": run_id,
                "projectId": project.id,
                "sha": checkpoint.sha(),
                "kind": if project.is_git { "git" } else { "snapshot" },
            })
            .to_string(),
        ),
    );

    // --- APPLY (section 8 stage 2, section 9 "again immediately before writing")
    emit_state(app, run_id, changeset.id, "apply");
    let step =
        db.with(|conn| runs::add_step(conn, run_id, 0, Stage::Apply, StepStatus::Running))?;
    emit_step(app, db, run_id, step);
    let started = Instant::now();

    let result = apply_validated(db, changeset, &edits, &parsed, root);
    match &result {
        Ok(applied) => {
            db.with(|conn| {
                runs::finish_step(conn, step, StepStatus::Passed, elapsed(started), None)
            })?;
            log_edits(db, run_id, project.id, applied);
            // The write may have introduced the manifest that reveals the
            // stack — a project scaffolded into an empty folder has no
            // package.json when its row is created, so import-time detection
            // found nothing. Look again now that files exist.
            detect_project_setup(app, db, project);
        }
        Err(err) => {
            let excerpt = err.to_string();
            db.with(|conn| {
                runs::finish_step(
                    conn,
                    step,
                    StepStatus::Failed,
                    elapsed(started),
                    Some(&excerpt),
                )
            })?;
        }
    }
    emit_step(app, db, run_id, step);
    result
}

/// Fill in any commands or app URL the project is still missing.
///
/// Runs after a successful apply, because that is when a scaffolded project
/// first has a manifest to read. Blank fields only: anything already set is
/// left alone, so a command the user edited is never overwritten.
///
/// Failure is logged and swallowed. Detection is a convenience on top of a
/// write that has already succeeded, and failing the apply over it would
/// undo real work for the sake of a suggestion.
fn detect_project_setup(app: &AppHandle, db: &Db, project: &Project) {
    let detected = match crate::projects::setup::detect_missing(db, project) {
        Ok(detected) => detected,
        Err(error) => {
            logging::audit(
                db,
                Level::Warn,
                "runner",
                "project setup detection failed",
                Some(
                    &serde_json::json!({
                        "projectId": project.id,
                        "error": error.to_string(),
                    })
                    .to_string(),
                ),
            );
            return;
        }
    };
    if detected.is_empty() {
        return;
    }

    logging::audit(
        db,
        Level::Info,
        "runner",
        "project setup detected",
        Some(
            &serde_json::json!({
                "projectId": project.id,
                "stages": detected
                    .stages
                    .iter()
                    .map(|stage| stage.as_str())
                    .collect::<Vec<_>>(),
                "appUrl": detected.app_url,
            })
            .to_string(),
        ),
    );

    // The rail and the settings sheet read these from the backend, so they
    // need telling that what they hold is now stale.
    if !detected.stages.is_empty() {
        let _ = app.emit(
            "project:commands",
            &serde_json::json!({ "projectId": project.id }),
        );
    }
    if let Some(url) = detected.app_url.as_deref() {
        let _ = app.emit(
            "project:app-url",
            &serde_json::json!({ "projectId": project.id, "appUrl": url }),
        );
    }
}

/// APPLY for a repair proposal (E8): no new checkpoint, same validation,
/// same all-or-nothing write. Records its own `apply` step under `attempt`.
pub(crate) fn repair_apply(
    app: &AppHandle,
    db: &Db,
    run_id: i64,
    project: &Project,
    changeset: &Changeset,
    attempt: i64,
) -> Result<Applied, StageFailure> {
    let root = Path::new(&project.root_path);
    let edits = db.with(|conn| cs_store::list_edits(conn, changeset.id))?;
    let parsed =
        changeset::from_rows(&changeset.summary, &edits).map_err(StageFailure::Malformed)?;

    emit_state(app, run_id, changeset.id, "apply");
    let step =
        db.with(|conn| runs::add_step(conn, run_id, attempt, Stage::Apply, StepStatus::Running))?;
    emit_step(app, db, run_id, step);
    let started = Instant::now();

    let result = apply_validated(db, changeset, &edits, &parsed, root);
    match &result {
        Ok(applied) => {
            db.with(|conn| {
                runs::finish_step(conn, step, StepStatus::Passed, elapsed(started), None)
            })?;
            log_edits(db, run_id, project.id, applied);
            // Same reason as the initial apply: a repair can be the write
            // that finally creates the manifest.
            detect_project_setup(app, db, project);
        }
        Err(err) => {
            let excerpt = err.to_string();
            db.with(|conn| {
                runs::finish_step(
                    conn,
                    step,
                    StepStatus::Failed,
                    elapsed(started),
                    Some(&excerpt),
                )
            })?;
        }
    }
    emit_step(app, db, run_id, step);
    result
}

/// Files that changed between the proposal and this apply.
///
/// Re-validating catches a patch whose context has moved, because a patch has
/// to find its search text. A whole-file `replace` has nothing to find: it
/// validates against any content at all and would overwrite whatever the user
/// wrote in their editor while the proposal sat in the review pane, with the
/// run's checkpoint as the only way back.
///
/// The body each edit was written against was recorded when it was proposed,
/// so the comparison is exact rather than heuristic. Rows from before bodies
/// were captured are skipped: an unknown base cannot be checked, and refusing
/// every old changeset would be worse than the risk.
fn files_changed_since_proposal(
    edits: &[cs_store::EditRow],
    validation: &changeset::validate::Validation,
) -> Vec<String> {
    edits
        .iter()
        .zip(validation.edits.iter())
        .filter(|(row, outcome)| {
            row.bodies_captured && row.pre_content.as_deref() != Some(outcome.old_text.as_str())
        })
        .map(|(row, _)| {
            format!(
                "`{}` changed after this was proposed — nothing was written. \
                 Ask again so the change is built on what the file says now.",
                row.path
            )
        })
        .collect()
}

fn apply_validated(
    db: &Db,
    changeset: &Changeset,
    edits: &[cs_store::EditRow],
    parsed: &changeset::Changeset,
    root: &Path,
) -> Result<Applied, StageFailure> {
    let validation = changeset::validate::validate(root, parsed);
    if !validation.all_valid {
        for (row, outcome) in edits.iter().zip(validation.edits.iter()) {
            db.with(|conn| cs_store::set_edit_validation(conn, row.id, outcome.status))?;
        }
        db.with(|conn| cs_store::set_status(conn, changeset.id, ChangesetStatus::Invalid))?;
        return Err(StageFailure::Invalid(validation.reasons));
    }
    let moved = files_changed_since_proposal(edits, &validation);
    if !moved.is_empty() {
        db.with(|conn| cs_store::set_status(conn, changeset.id, ChangesetStatus::Invalid))?;
        return Err(StageFailure::Invalid(moved));
    }
    match changeset::apply::apply(&validation) {
        Ok(applied) => {
            // The bodies this write actually produced, recorded against the
            // tree it was written onto. A proposal's stored bodies described
            // the tree when it was proposed; the timeline needs what happened.
            for (row, outcome) in edits.iter().zip(validation.edits.iter()) {
                db.with(|conn| {
                    cs_store::set_edit_bodies(
                        conn,
                        row.id,
                        Some(outcome.old_text.as_str()),
                        outcome.new_text.as_deref(),
                    )
                })?;
            }
            db.with(|conn| cs_store::mark_applied(conn, changeset.id))?;
            Ok(applied)
        }
        Err(err) => {
            db.with(|conn| cs_store::set_status(conn, changeset.id, ChangesetStatus::Invalid))?;
            Err(StageFailure::Apply(err))
        }
    }
}

/// Section 18: "each edit written" — paths only, never contents.
fn log_edits(db: &Db, run_id: i64, project_id: i64, applied: &Applied) {
    logging::audit(
        db,
        Level::Info,
        "runner",
        "edits written",
        Some(
            &serde_json::json!({
                "runId": run_id,
                "projectId": project_id,
                "written": applied.written,
                "deleted": applied.deleted,
            })
            .to_string(),
        ),
    );
}

/// Is this proposal the one a paused run is waiting on?
pub fn is_paused_repair(changeset: &Changeset) -> bool {
    changeset.origin == Origin::Repair && changeset.run_id.is_some()
}

#[cfg(test)]
mod tests {
    use super::{
        completed_changeset_ids, files_changed_since_proposal, needs_restart, SERVING_PROBE,
    };
    use crate::changeset::schema::Edit;
    use crate::changeset::validate::{EditOutcome, Validation};
    use crate::store::changesets::{EditOp, EditRow, ValidationStatus};

    fn row(path: &str, pre: Option<&str>, captured: bool) -> EditRow {
        EditRow {
            id: 1,
            changeset_id: 1,
            path: path.to_owned(),
            op: EditOp::Replace,
            content: Some("new".to_owned()),
            blocks_json: None,
            validation_status: ValidationStatus::Valid,
            order_index: 0,
            pre_content: pre.map(str::to_owned),
            resolved_content: Some("new".to_owned()),
            bodies_captured: captured,
        }
    }

    fn outcome(path: &str, on_disk: &str) -> EditOutcome {
        EditOutcome {
            edit: Edit::Replace {
                path: path.to_owned(),
                content: "new".to_owned(),
            },
            relative: path.to_owned(),
            absolute: None,
            status: ValidationStatus::Valid,
            reason: None,
            old_text: on_disk.to_owned(),
            new_text: Some("new".to_owned()),
        }
    }

    fn validation(outcomes: Vec<EditOutcome>) -> Validation {
        Validation {
            edits: outcomes,
            all_valid: true,
            reasons: Vec::new(),
        }
    }

    /// A whole-file replace validates against any content at all, so nothing
    /// but this comparison stands between a proposal reviewed an hour ago and
    /// the paragraph the user typed in the meantime.
    #[test]
    fn a_file_edited_after_the_proposal_is_refused() {
        let refused = files_changed_since_proposal(
            &[row("page.html", Some("before"), true)],
            &validation(vec![outcome("page.html", "edited by hand")]),
        );
        assert_eq!(refused.len(), 1);
        assert!(refused[0].contains("page.html"));
        assert!(refused[0].contains("changed after this was proposed"));
    }

    /// The ordinary case: nothing touched the file, so the apply proceeds.
    #[test]
    fn an_untouched_file_applies() {
        assert!(files_changed_since_proposal(
            &[row("page.html", Some("before"), true)],
            &validation(vec![outcome("page.html", "before")]),
        )
        .is_empty());
    }

    /// A changeset from before bodies were recorded has no base to compare
    /// against. Refusing every one of those would be worse than the risk.
    #[test]
    fn a_changeset_without_a_recorded_base_is_left_alone() {
        assert!(files_changed_since_proposal(
            &[row("page.html", None, false)],
            &validation(vec![outcome("page.html", "anything at all")]),
        )
        .is_empty());
    }
    /// A run that repaired and then failed left the repair's card showing
    /// "Applying…" indefinitely: `run:state` for a repair's apply carries the
    /// repair's changeset id, but completion was announced only under the
    /// original, so nothing ever cleared that card's stage.
    #[test]
    fn a_finishing_run_announces_its_repairs_as_well_as_its_original() {
        assert_eq!(completed_changeset_ids(7, &[12, 19]), vec![7, 12, 19]);
    }

    /// `list_for_run` includes the original when it belongs to the run, and
    /// announcing it twice would be a duplicate event for one card.
    #[test]
    fn the_original_is_announced_once_even_if_the_run_lists_it() {
        assert_eq!(completed_changeset_ids(7, &[7, 12]), vec![7, 12]);
    }

    #[test]
    fn a_run_without_repairs_announces_only_its_own_changeset() {
        assert_eq!(completed_changeset_ids(7, &[]), vec![7]);
    }

    #[test]
    fn ordinary_source_edits_are_left_to_hot_reload() {
        for path in [
            "src/components/layout/Header.tsx",
            "app/page.tsx",
            "src/App.vue",
            "styles/globals.css",
            "src/main.rs",
            "lib/util.ts",
            "public/logo.svg",
            "README.md",
        ] {
            assert!(!needs_restart(path), "{path} would hot-reload");
        }
    }

    #[test]
    fn configuration_the_server_reads_at_boot_forces_a_restart() {
        for path in [
            "next.config.js",
            "next.config.mjs",
            "vite.config.ts",
            "tailwind.config.cjs",
            "postcss.config.js",
            "svelte.config.js",
            "angular.json",
            "package.json",
            "pnpm-lock.yaml",
            "tsconfig.json",
            ".env",
            ".env.local",
            ".env.production",
        ] {
            assert!(needs_restart(path), "{path} cannot be hot-reloaded");
        }
    }

    #[test]
    fn a_nested_config_is_caught_as_well_as_a_root_one() {
        // A workspace package has its own config the server also reads.
        assert!(needs_restart("apps/web/next.config.js"));
        assert!(needs_restart("packages/ui/package.json"));
        assert!(
            needs_restart("apps\\web\\vite.config.ts"),
            "windows separator"
        );
    }

    /// The decision the revert path makes: keep the server when every restored
    /// path hot-reloads, restart when any one of them does not.
    /// The recorded failure: a dev server the user left running was not in
    /// this app's process table after a restart, so START tried to spawn a
    /// second one and hit EADDRINUSE. The address is the fact that matters.
    #[test]
    fn a_listening_address_is_found_even_when_untracked() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let url = format!("http://127.0.0.1:{port}");
        let address = crate::ipc::open::listen_address(&url).expect("an address");
        let socket: std::net::SocketAddr = address.parse().expect("parsed");
        assert!(
            std::net::TcpStream::connect_timeout(&socket, SERVING_PROBE).is_ok(),
            "a bound port answers"
        );
    }

    #[test]
    fn a_closed_port_is_not_mistaken_for_a_server() {
        // Bind, read the port, then drop the listener so nothing is there.
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let address = crate::ipc::open::listen_address(&format!("http://127.0.0.1:{port}"))
            .expect("an address");
        let socket: std::net::SocketAddr = address.parse().expect("parsed");
        assert!(
            std::net::TcpStream::connect_timeout(&socket, SERVING_PROBE).is_err(),
            "a closed port does not answer"
        );
    }

    #[test]
    fn one_config_among_many_source_edits_still_forces_a_restart() {
        let source_only = ["src/a.tsx", "src/b.css", "app/page.tsx"];
        assert!(
            source_only.iter().all(|p| !needs_restart(p)),
            "a run of source edits keeps the server"
        );

        let with_config = ["src/a.tsx", "next.config.js", "src/b.css"];
        assert!(
            with_config.iter().any(|p| needs_restart(p)),
            "one config edit is enough to require a restart"
        );
    }

    #[test]
    fn a_source_file_merely_named_like_a_config_is_not_one() {
        // `config.ts` exporting constants is ordinary source, hot-reloadable.
        assert!(!needs_restart("src/config.ts"));
        assert!(!needs_restart("src/lib/config/theme.ts"));
        assert!(!needs_restart("src/components/EnvBanner.tsx"));
    }
}
