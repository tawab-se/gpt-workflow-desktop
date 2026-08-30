//! The section 8 machine, as one async task per run:
//!
//! CHECKPOINT → APPLY → BUILD → START → TEST → succeeded
//! ↳ any stage fails → guards → REPAIR (attempt n) → re-apply → re-enter at
//!   the failed stage, until the attempt ceiling, a repeated failure (E9),
//!   a cancel, or a pause for confirmation (E10).

use super::guards::{self, FailureSignature, Guard};
use super::repair::{self, RepairOutcome};
use super::stages::{self, StageOutcome};
use super::{emit_state, finish_run, pause_run, RunContext};
use crate::logging;
use crate::store::changesets::{self as cs_store, Changeset, ChangesetStatus};
use crate::store::logs::Level;
use crate::store::runs::{self, RunStatus, Stage};

/// A fresh run: checkpoint and apply the initial proposal, then the pipeline.
pub async fn run_new(ctx: RunContext, changeset: Changeset) {
    let app = ctx.app.clone();
    let project = ctx.project.clone();
    let run_id = ctx.run_id;
    let cs = changeset.clone();
    let applied = tauri::async_runtime::spawn_blocking(move || {
        let db = tauri::Manager::state::<crate::store::Db>(&app);
        super::initial_apply(&app, &db, run_id, &cs, &project)
    })
    .await;

    match applied {
        Ok(Ok(_)) => {}
        Ok(Err(failure)) => {
            finish_run(&ctx, RunStatus::Failed, failure.to_string(), failure.code());
            return;
        }
        Err(e) => {
            finish_run(&ctx, RunStatus::Failed, e.to_string(), "runner_panic");
            return;
        }
    }

    run_loop(ctx, Stage::Build, None).await;
}

/// A paused run whose repair proposal was just approved (E10): apply it
/// (no new checkpoint), then re-enter at the stage that failed.
pub async fn run_resume(ctx: RunContext, repair: Changeset) {
    let db = ctx.db();
    let attempt = repair.repair_attempt;
    let from = db
        .with(|conn| runs::last_failed_stage(conn, ctx.run_id))
        .ok()
        .flatten()
        .unwrap_or(Stage::Build);
    let last_signature = db
        .with(|conn| runs::last_failed_step(conn, ctx.run_id))
        .ok()
        .flatten()
        .map(|step| {
            FailureSignature::new(
                step.stage,
                step.exit_code,
                step.output_excerpt.as_deref().unwrap_or_default(),
            )
        });

    let ctx_ref = &ctx;
    let applied = apply_repair(ctx_ref, &repair, attempt).await;
    if !applied {
        // The tree moved under the proposal; ask for another one from the
        // same failure the run is parked on.
        let fail = last_fail(ctx_ref);
        match fail {
            Some(fail) => {
                if !repair_until_applied(ctx_ref, &fail, last_signature.clone()).await {
                    return;
                }
            }
            None => {
                finish_run(
                    ctx_ref,
                    RunStatus::Failed,
                    "the repair proposal no longer matches the working tree".to_owned(),
                    "changeset_invalid",
                );
                return;
            }
        }
    }

    run_loop(ctx, from, last_signature).await;
}

/// BUILD → START → TEST from `from`, repairing on failure until a terminal
/// state. `last_signature` is the previous attempt's failure (E9).
async fn run_loop(ctx: RunContext, from: Stage, mut last_signature: Option<FailureSignature>) {
    let ctx = &ctx;
    let mut from = from;

    loop {
        let attempt = current_attempt(ctx);
        match stages::run_from(ctx, from, attempt).await {
            Ok(ran) => {
                let mut message = if ran == 0 {
                    "Applied. No build, start, or test command is configured, so nothing was run."
                        .to_owned()
                } else {
                    format!(
                        "Every configured stage passed after {attempt} repair attempt{}.",
                        if attempt == 1 { "" } else { "s" }
                    )
                };
                // The app URL is re-read here rather than taken from `ctx`,
                // which holds the project as it was before the start stage
                // detected the address the server actually bound to.
                if let Some(url) = running_app_url(ctx) {
                    message.push_str(&format!(
                        " The app is running at {url} — open the preview to see it."
                    ));
                }
                finish_run(ctx, RunStatus::Succeeded, message, "ok");
                return;
            }
            Err(StageOutcome::Cancelled) => {
                finish_run(
                    ctx,
                    RunStatus::Cancelled,
                    "Cancelled.".to_owned(),
                    "cancelled",
                );
                return;
            }
            Err(StageOutcome::Failed(fail)) => {
                let signature = FailureSignature::new(fail.stage, fail.exit_code, &fail.excerpt);
                if ctx.guards.stop_on_repeated_error && last_signature.as_ref() == Some(&signature)
                {
                    logging::audit(
                        &ctx.db(),
                        Level::Warn,
                        "runner",
                        "guard triggered: repeated failure",
                        Some(
                            &serde_json::json!({
                                "runId": ctx.run_id,
                                "projectId": ctx.project.id,
                                "stage": fail.stage,
                            })
                            .to_string(),
                        ),
                    );
                    finish_run(
                        ctx,
                        RunStatus::Failed,
                        format!(
                            "The {} stage failed the same way after a repair; stopped to avoid spending on a loop.",
                            fail.stage.as_str()
                        ),
                        "repeated_failure",
                    );
                    return;
                }
                last_signature = Some(signature);
                from = fail.stage;
                if !repair_until_applied(ctx, &fail, last_signature.clone()).await {
                    return;
                }
            }
        }
    }
}

/// Proposes repairs for `fail` until one is applied (true), or the run ends
/// (false — already finished or paused).
async fn repair_until_applied(
    ctx: &RunContext,
    fail: &stages::StageFail,
    _last_signature: Option<FailureSignature>,
) -> bool {
    loop {
        if ctx.cancel.is_cancelled() {
            finish_run(
                ctx,
                RunStatus::Cancelled,
                "Cancelled.".to_owned(),
                "cancelled",
            );
            return false;
        }

        let attempts_used = current_attempt(ctx);
        if let Err(Guard::AttemptsExhausted) =
            guards::before_dispatch(attempts_used, ctx.guards.max_repair_attempts)
        {
            logging::audit(
                &ctx.db(),
                Level::Warn,
                "runner",
                "guard triggered: attempts exhausted",
                Some(
                    &serde_json::json!({
                        "runId": ctx.run_id,
                        "projectId": ctx.project.id,
                        "attemptsUsed": attempts_used,
                        "limit": ctx.guards.max_repair_attempts,
                    })
                    .to_string(),
                ),
            );
            finish_run(
                ctx,
                RunStatus::AttemptsExhausted,
                format!(
                    "The {} stage failed and the repair limit ({}) is used up.",
                    fail.stage.as_str(),
                    ctx.guards.max_repair_attempts
                ),
                "attempts_exhausted",
            );
            return false;
        }

        let attempt = attempts_used + 1;
        emit_state(&ctx.app, ctx.run_id, ctx.changeset_id, "repair");
        logging::audit(
            &ctx.db(),
            Level::Info,
            "runner",
            "repair attempt started",
            Some(
                &serde_json::json!({
                    "runId": ctx.run_id,
                    "projectId": ctx.project.id,
                    "attempt": attempt,
                    "stage": fail.stage,
                })
                .to_string(),
            ),
        );

        let outcome = repair::propose(ctx, fail, attempt).await;
        // One proposal, one attempt — valid or not (E8).
        let _ = ctx
            .db()
            .with(|conn| runs::increment_attempts(conn, ctx.run_id));

        match outcome {
            RepairOutcome::Proposed(changeset) => {
                if ctx.guards.confirm_each_repair {
                    pause_run(ctx, changeset.id);
                    return false;
                }
                if apply_repair(ctx, &changeset, attempt).await {
                    return true;
                }
                // Invalid at apply time: propose again for the same failure.
            }
            RepairOutcome::Invalid | RepairOutcome::NoChangeset => {
                logging::audit(
                    &ctx.db(),
                    Level::Warn,
                    "runner",
                    "repair attempt produced no valid changeset",
                    Some(
                        &serde_json::json!({
                            "runId": ctx.run_id,
                            "attempt": attempt,
                            "outcome": repair::status_word(&outcome),
                        })
                        .to_string(),
                    ),
                );
            }
            RepairOutcome::Budget(guard) => {
                // Section 8: `budget_exceeded`, before the call that would
                // exceed it. Revert is offered like any other terminal state.
                finish_run(
                    ctx,
                    RunStatus::BudgetExceeded,
                    guard.message(),
                    guard.code(),
                );
                return false;
            }
            RepairOutcome::BudgetMessage { code, message } => {
                finish_run(ctx, RunStatus::BudgetExceeded, message, &code);
                return false;
            }
            RepairOutcome::Cancelled => {
                finish_run(
                    ctx,
                    RunStatus::Cancelled,
                    "Cancelled.".to_owned(),
                    "cancelled",
                );
                return false;
            }
            RepairOutcome::Failed(message) => {
                finish_run(
                    ctx,
                    RunStatus::Failed,
                    format!("The repair call failed: {message}"),
                    "model_error",
                );
                return false;
            }
        }
    }
}

/// Applies a repair proposal through the same validated, all-or-nothing
/// path as the initial one. False means it was marked `invalid`.
async fn apply_repair(ctx: &RunContext, changeset: &Changeset, attempt: i64) -> bool {
    let app = ctx.app.clone();
    let cs = changeset.clone();
    let run_id = ctx.run_id;
    let project = ctx.project.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let db = tauri::Manager::state::<crate::store::Db>(&app);
        super::repair_apply(&app, &db, run_id, &project, &cs, attempt)
    })
    .await;

    match result {
        Ok(Ok(_)) => {
            let _ = ctx
                .db()
                .with(|conn| cs_store::set_status(conn, changeset.id, ChangesetStatus::Applied));
            true
        }
        Ok(Err(failure)) => {
            logging::audit(
                &ctx.db(),
                Level::Warn,
                "runner",
                "repair proposal could not be applied",
                Some(
                    &serde_json::json!({
                        "runId": ctx.run_id,
                        "changesetId": changeset.id,
                        "code": failure.code(),
                        "message": failure.to_string(),
                    })
                    .to_string(),
                ),
            );
            false
        }
        Err(_) => false,
    }
}

fn current_attempt(ctx: &RunContext) -> i64 {
    ctx.db()
        .with(|conn| runs::get(conn, ctx.run_id))
        .ok()
        .flatten()
        .map(|r| r.attempts_used)
        .unwrap_or(0)
}

fn last_fail(ctx: &RunContext) -> Option<stages::StageFail> {
    let step = ctx
        .db()
        .with(|conn| runs::last_failed_step(conn, ctx.run_id))
        .ok()
        .flatten()?;
    let stored = step.output_excerpt.unwrap_or_default();
    let (reason, excerpt) = match stored.split_once("\n\n") {
        Some((r, e)) => (r.to_owned(), e.to_owned()),
        None => (stored.clone(), String::new()),
    };
    Some(stages::StageFail {
        stage: step.stage,
        command: step.command.unwrap_or_default(),
        exit_code: step.exit_code,
        excerpt,
        reason,
    })
}

/// The address of this project's app, but only while its START process is
/// still tracked as running.
///
/// The project row is re-read because `ctx.project` is a snapshot taken before
/// the run began, and the START stage may have just written a newly detected
/// URL to it. Gating on a live START keeps the message honest: a run with no
/// start command, or one whose server exited, says nothing about a preview.
fn running_app_url(ctx: &RunContext) -> Option<String> {
    if !ctx.processes().has_start(ctx.project.id) {
        return None;
    }
    let db = ctx.db();
    db.with(|conn| crate::store::projects::get(conn, ctx.project.id))
        .ok()
        .flatten()
        .and_then(|p| p.app_url)
        .map(|url| url.trim().to_owned())
        .filter(|url| !url.is_empty())
}
