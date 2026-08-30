//! BUILD → START → TEST (AGENTS.md section 8 stages 3–5, section 12).
//!
//! Each stage reads its saved `project_commands` row and nothing else. No
//! configured command → `skipped`, not passed and not failed. START kills
//! the project's previous START first, then waits for readiness (section 8
//! stage 4; decision E5) and leaves the process running.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tauri::Emitter;

use super::{elapsed, emit_state, emit_step, RunContext};
use crate::exec::{self, Exit, Outcome, StopWhen};
use crate::logging;
use crate::store::logs::Level;
use crate::store::projects::{ProjectCommand, Stage as CommandStage};
use crate::store::runs::{self, Stage, StepStatus};
use crate::store::Db;

/// How long a START without a readiness URL is watched for an immediate
/// exit before it is called started (E5).
const START_GRACE: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone)]
pub struct StageFail {
    pub stage: Stage,
    pub command: String,
    pub exit_code: Option<i64>,
    pub excerpt: String,
    pub reason: String,
}

pub enum StageOutcome {
    Cancelled,
    Failed(StageFail),
}

const PIPELINE: [Stage; 3] = [Stage::Build, Stage::Start, Stage::Test];

/// Runs the pipeline from `from` (section 8: re-entry at the earliest failed
/// stage) through TEST. Returns how many stages actually ran.
pub async fn run_from(ctx: &RunContext, from: Stage, attempt: i64) -> Result<usize, StageOutcome> {
    let start_index = PIPELINE.iter().position(|s| *s == from).unwrap_or(0);
    let mut ran = 0;
    for stage in &PIPELINE[start_index..] {
        if ctx.cancel.is_cancelled() {
            return Err(StageOutcome::Cancelled);
        }
        if run_one(ctx, *stage, attempt).await? {
            ran += 1;
        }
    }
    Ok(ran)
}

/// `Ok(true)` ran and passed, `Ok(false)` skipped.
async fn run_one(ctx: &RunContext, stage: Stage, attempt: i64) -> Result<bool, StageOutcome> {
    let db = ctx.db();
    let db: &Db = &db;
    let app = &ctx.app;

    let command = ctx
        .commands
        .iter()
        .find(|c| stage_matches(c.stage, stage))
        .filter(|c| c.enabled)
        .and_then(|c| {
            c.command
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| (c, s.to_owned()))
        });

    let Some((config, command_text)) = command else {
        let step = db
            .with(|conn| runs::add_step(conn, ctx.run_id, attempt, stage, StepStatus::Skipped))
            .map_err(|e| store_fail(stage, e))?;
        db.with(|conn| {
            runs::finish_step(
                conn,
                step,
                StepStatus::Skipped,
                0,
                Some("no command configured"),
            )
        })
        .map_err(|e| store_fail(stage, e))?;
        emit_step(app, db, ctx.run_id, step);
        return Ok(false);
    };

    emit_state(app, ctx.run_id, ctx.changeset_id, stage.as_str());
    let step = db
        .with(|conn| runs::add_step(conn, ctx.run_id, attempt, stage, StepStatus::Running))
        .map_err(|e| store_fail(stage, e))?;
    let log_path = ctx
        .runs_dir
        .join(ctx.run_id.to_string())
        .join(format!("{attempt}-{}.log", stage.as_str()));
    db.with(|conn| {
        runs::set_step_command(conn, step, &command_text, &log_path.display().to_string())
    })
    .map_err(|e| store_fail(stage, e))?;
    emit_step(app, db, ctx.run_id, step);
    let started = Instant::now();

    // Working directory must stay inside the root (section 22).
    let cwd = match resolve_cwd(ctx, &config.working_dir) {
        Ok(cwd) => cwd,
        Err(reason) => {
            return Err(fail(
                ctx,
                db,
                step,
                stage,
                &command_text,
                None,
                String::new(),
                reason,
                started,
            ));
        }
    };
    let env = parse_env(&config.env_json);

    if stage == Stage::Start {
        if let Some(pid) = ctx.processes().kill_project_start(ctx.project.id) {
            logging::audit(
                db,
                Level::Info,
                "exec",
                "previous start process killed",
                Some(
                    &serde_json::json!({ "runId": ctx.run_id, "projectId": ctx.project.id, "pid": pid })
                        .to_string(),
                ),
            );
        }
    }

    let running = match exec::spawn(&exec::StageCommand {
        command: &command_text,
        shell: config.shell,
        cwd: &cwd,
        env: &env,
    }) {
        Ok(r) => r,
        Err(e) => {
            let reason = format!("could not start the command: {e}");
            return Err(fail(
                ctx,
                db,
                step,
                stage,
                &command_text,
                None,
                String::new(),
                reason,
                started,
            ));
        }
    };
    let pid = running.pid;
    ctx.processes().set_current(ctx.run_id, pid);
    logging::audit(
        db,
        Level::Info,
        "exec",
        "stage started",
        Some(
            &serde_json::json!({
                "runId": ctx.run_id,
                "projectId": ctx.project.id,
                "stage": stage,
                "attempt": attempt,
                "pid": pid,
                "command": command_text,
            })
            .to_string(),
        ),
    );

    let timeout = Duration::from_secs(stage_timeout(ctx, config, stage));
    let stop = if stage == Stage::Start {
        let readiness_timeout = config
            .readiness_timeout_seconds
            .filter(|s| *s > 0)
            .unwrap_or(ctx.guards.readiness_timeout_seconds)
            .max(1) as u64;
        StopWhen::Ready {
            url: config
                .readiness_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            bound: timeout.min(Duration::from_secs(readiness_timeout)),
            grace: START_GRACE,
        }
    } else {
        StopWhen::Exit
    };

    let emitter: exec::Emitter = {
        let app = app.clone();
        let run_id = ctx.run_id;
        Arc::new(move |lines: &[exec::OutputLine]| {
            app.emit(
                "run:output",
                &serde_json::json!({
                    "runId": run_id,
                    "stepId": step,
                    "stage": stage,
                    "lines": lines,
                }),
            )
            .ok();
        })
    };

    let outcome = exec::drive(
        running,
        &log_path,
        stop,
        timeout,
        ctx.cancel.clone(),
        emitter,
    )
    .await;
    ctx.processes().clear_current(ctx.run_id);

    let outcome = match outcome {
        Ok(o) => o,
        Err(e) => {
            let reason = format!("could not capture the command's output: {e}");
            return Err(fail(
                ctx,
                db,
                step,
                stage,
                &command_text,
                None,
                String::new(),
                reason,
                started,
            ));
        }
    };

    let ceiling = usize::try_from(ctx.guards.max_excerpt_chars).unwrap_or(12_000);
    match outcome {
        Outcome::Ready { pid, text_so_far } => {
            ctx.processes().track_start(ctx.project.id, pid);
            // The server has just announced the address it actually bound to,
            // which is the only reliable source for it: a busy port makes both
            // Next.js and Vite move silently. Record it so the preview follows
            // the running server instead of a stale hand-typed value.
            record_detected_url(ctx, app, db, &text_so_far);
            let excerpt = exec::excerpt::excerpt(&text_so_far, ceiling);
            pass(ctx, db, step, stage, started, Some(&excerpt));
            Ok(true)
        }
        Outcome::ReadyTimeout(res) => {
            let excerpt = exec::excerpt::excerpt(&res.full_text, ceiling);
            let reason = format!(
                "the app did not become ready within {} seconds",
                ctx.guards.readiness_timeout_seconds
            );
            Err(fail(
                ctx,
                db,
                step,
                stage,
                &command_text,
                None,
                excerpt,
                reason,
                started,
            ))
        }
        Outcome::Exited(res) => {
            let excerpt = exec::excerpt::excerpt(&res.full_text, ceiling);
            match res.exit {
                Exit::Cancelled => {
                    let _ = db.with(|conn| {
                        runs::finish_step(
                            conn,
                            step,
                            StepStatus::Failed,
                            elapsed(started),
                            Some("cancelled"),
                        )
                    });
                    emit_step(app, db, ctx.run_id, step);
                    Err(StageOutcome::Cancelled)
                }
                Exit::Timeout => {
                    let reason = format!("timed out after {} seconds", timeout.as_secs());
                    Err(fail(
                        ctx,
                        db,
                        step,
                        stage,
                        &command_text,
                        None,
                        excerpt,
                        reason,
                        started,
                    ))
                }
                Exit::Signal => {
                    let reason = "the process was terminated by a signal".to_owned();
                    Err(fail(
                        ctx,
                        db,
                        step,
                        stage,
                        &command_text,
                        None,
                        excerpt,
                        reason,
                        started,
                    ))
                }
                Exit::Code(code) => {
                    let has_url = matches!(config.readiness_url.as_deref().map(str::trim), Some(s) if !s.is_empty());
                    if code == 0 && !(stage == Stage::Start && has_url) {
                        let _ = db.with(|conn| runs::set_step_exit(conn, step, Some(0)));
                        pass(ctx, db, step, stage, started, Some(&excerpt));
                        Ok(true)
                    } else {
                        let reason = if stage == Stage::Start && code == 0 {
                            "the start command exited before the app became ready".to_owned()
                        } else {
                            format!("exit code {code}")
                        };
                        Err(fail(
                            ctx,
                            db,
                            step,
                            stage,
                            &command_text,
                            Some(i64::from(code)),
                            excerpt,
                            reason,
                            started,
                        ))
                    }
                }
            }
        }
    }
}

fn pass(
    ctx: &RunContext,
    db: &Db,
    step: i64,
    stage: Stage,
    started: Instant,
    excerpt: Option<&str>,
) {
    let _ = db
        .with(|conn| runs::finish_step(conn, step, StepStatus::Passed, elapsed(started), excerpt));
    emit_step(&ctx.app, db, ctx.run_id, step);
    logging::audit(
        db,
        Level::Info,
        "exec",
        "stage passed",
        Some(
            &serde_json::json!({
                "runId": ctx.run_id,
                "projectId": ctx.project.id,
                "stage": stage,
                "durationMs": elapsed(started),
            })
            .to_string(),
        ),
    );
}

#[allow(clippy::too_many_arguments)]
fn fail(
    ctx: &RunContext,
    db: &Db,
    step: i64,
    stage: Stage,
    command: &str,
    exit_code: Option<i64>,
    excerpt: String,
    reason: String,
    started: Instant,
) -> StageOutcome {
    let stored = if excerpt.is_empty() {
        reason.clone()
    } else {
        format!("{reason}\n\n{excerpt}")
    };
    let _ = db.with(|conn| runs::set_step_exit(conn, step, exit_code));
    let _ = db.with(|conn| {
        runs::finish_step(
            conn,
            step,
            StepStatus::Failed,
            elapsed(started),
            Some(&stored),
        )
    });
    emit_step(&ctx.app, db, ctx.run_id, step);
    logging::audit(
        db,
        Level::Warn,
        "exec",
        "stage failed",
        Some(
            &serde_json::json!({
                "runId": ctx.run_id,
                "projectId": ctx.project.id,
                "stage": stage,
                "exitCode": exit_code,
                "reason": reason,
                "durationMs": elapsed(started),
            })
            .to_string(),
        ),
    );
    StageOutcome::Failed(StageFail {
        stage,
        command: command.to_owned(),
        exit_code,
        excerpt,
        reason,
    })
}

fn store_fail(stage: Stage, err: crate::store::StoreError) -> StageOutcome {
    StageOutcome::Failed(StageFail {
        stage,
        command: String::new(),
        exit_code: None,
        excerpt: String::new(),
        reason: format!("database error: {err}"),
    })
}

fn stage_matches(command_stage: CommandStage, stage: Stage) -> bool {
    matches!(
        (command_stage, stage),
        (CommandStage::Build, Stage::Build)
            | (CommandStage::Start, Stage::Start)
            | (CommandStage::Test, Stage::Test)
    )
}

/// The per-command timeout (Phase 1) when set, else the section 14 guard.
fn stage_timeout(ctx: &RunContext, config: &ProjectCommand, stage: Stage) -> u64 {
    let guard = match stage {
        Stage::Build => ctx.guards.build_timeout_seconds,
        Stage::Start => ctx.guards.start_timeout_seconds,
        _ => ctx.guards.test_timeout_seconds,
    };
    let chosen = if config.timeout_seconds > 0 {
        config.timeout_seconds
    } else {
        guard
    };
    chosen.max(1) as u64
}

fn resolve_cwd(ctx: &RunContext, working_dir: &str) -> Result<PathBuf, String> {
    let root = ctx
        .root()
        .canonicalize()
        .map_err(|e| format!("the project root could not be resolved: {e}"))?;
    let trimmed = working_dir.trim().trim_start_matches(['/', '\\']);
    let cwd = if trimmed.is_empty() || trimmed == "." {
        root.clone()
    } else {
        root.join(trimmed)
    };
    let canonical = cwd
        .canonicalize()
        .map_err(|e| format!("the working directory `{working_dir}` could not be resolved: {e}"))?;
    if !canonical.starts_with(&root) {
        return Err(format!(
            "the working directory `{working_dir}` is outside the project root"
        ));
    }
    Ok(canonical)
}

/// `env_json` is a JSON object of string values (Phase 1). Anything else is
/// treated as empty rather than failing the stage over a config typo.
fn parse_env(env_json: &str) -> Vec<(String, String)> {
    serde_json::from_str::<HashMap<String, String>>(env_json)
        .map(|m| m.into_iter().collect())
        .unwrap_or_default()
}

/// Save the address the dev server reported, and tell the UI.
///
/// The app URL is not user input: a dev server picks its own port at startup
/// and moves when the preferred one is busy, so the only trustworthy source is
/// what the server just printed. Writing it back on every successful START
/// keeps the preview pointed at the process that is actually running.
///
/// Every failure here is deliberately silent to the run. The stage has already
/// succeeded and the app is up; not having parsed a URL is a smaller problem
/// than failing a good start over it.
fn record_detected_url(ctx: &RunContext, app: &tauri::AppHandle, db: &Db, output: &str) {
    let Some(found) = exec::detect_url::detect(output) else {
        return;
    };

    // Nothing to do when it already matches, so an unchanged restart stays
    // silent in the log and causes no UI churn.
    if ctx.project.app_url.as_deref() == Some(found.url.as_str()) {
        return;
    }

    let project_id = ctx.project.id;
    let url = found.url.clone();
    let saved = db.with(|conn| {
        let Some(project) = crate::store::projects::get(conn, project_id)? else {
            return Ok(false);
        };
        crate::store::projects::update(
            conn,
            project.id,
            &project.name,
            Some(url.as_str()),
            &project.instructions,
            project.discovery_enabled,
        )?;
        Ok(true)
    });

    match saved {
        Ok(true) => {
            logging::audit(
                db,
                Level::Info,
                "exec",
                "detected the app URL from the start output",
                Some(
                    &serde_json::json!({
                        "runId": ctx.run_id,
                        "projectId": project_id,
                        "appUrl": found.url,
                    })
                    .to_string(),
                ),
            );
            // The preview and the project settings both read this, so they
            // refresh without the user reopening anything.
            let _ = app.emit(
                "project:app-url",
                &serde_json::json!({ "projectId": project_id, "appUrl": found.url }),
            );
        }
        Ok(false) => {}
        Err(error) => {
            logging::audit(
                db,
                Level::Warn,
                "exec",
                "the detected app URL could not be saved",
                Some(
                    &serde_json::json!({
                        "runId": ctx.run_id,
                        "projectId": project_id,
                        "error": error.to_string(),
                    })
                    .to_string(),
                ),
            );
        }
    }
}
