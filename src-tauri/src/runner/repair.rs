//! The repair message and call (AGENTS.md section 8 "Repair"; decision E7).
//!
//! The message carries exactly section 8's five parts: which stage failed
//! and the exact command, the exit code, the truncated excerpt (section
//! 13), the current on-disk content of the files the run's changesets
//! touched, and the original user request. It is stored as a `tool_result`
//! row so the transcript reads truthfully (section 6), then the model is
//! asked for a corrected changeset with the tool call forced.

use std::collections::BTreeSet;

use tauri::Emitter;

use super::stages::StageFail;
use super::turn::{self, TurnResult, TurnSpec};
use super::RunContext;
use crate::context::assemble::Mode;
use crate::context::discover::{self, DiscoveryInputs};
use crate::model::prompt::{ContextFile, PromptMode};
use crate::model::ToolChoice;
use crate::store::changesets::{self as cs_store, Changeset, ChangesetStatus, Origin};
use crate::store::messages::{self, Message, Role};
use crate::store::projects;
use crate::store::settings;
use crate::store::Db;

pub enum RepairOutcome {
    Proposed(Changeset),
    Invalid,
    NoChangeset,
    Cancelled,
    Failed(String),
    /// Section 14: the call would pass a budget ceiling; it was not made.
    Budget(crate::cost::budget::Guard),
    BudgetMessage {
        code: String,
        message: String,
    },
}

/// The user message that started the run: the nearest `user` row before
/// the assistant row carrying the initial changeset.
pub fn original_request(rows: &[Message], initial_changeset_id: i64) -> String {
    let index = rows
        .iter()
        .position(|m| m.role == Role::Assistant && m.changeset_id == Some(initial_changeset_id));
    let upto = index.unwrap_or(rows.len());
    rows[..upto]
        .iter()
        .rev()
        .find(|m| m.role == Role::User)
        .map(|m| m.content.clone())
        .unwrap_or_default()
}

/// Asks the model for repair attempt `attempt`. `touched_ids` are the
/// changesets applied so far in this run (initial + repairs, E6).
pub async fn propose(ctx: &RunContext, fail: &StageFail, attempt: i64) -> RepairOutcome {
    let db = ctx.db();
    let db: &Db = &db;
    let app = &ctx.app;

    let settings = match db.with(settings::get) {
        Ok(s) => s,
        Err(e) => return RepairOutcome::Failed(e.to_string()),
    };
    let project = match db.with(|conn| projects::get(conn, ctx.project.id)) {
        Ok(Some(p)) => p,
        Ok(None) => return RepairOutcome::Failed("the project no longer exists".to_owned()),
        Err(e) => return RepairOutcome::Failed(e.to_string()),
    };

    let touched = match touched_paths(db, ctx) {
        Ok(t) => t,
        Err(e) => return RepairOutcome::Failed(e.to_string()),
    };
    let feedback = repair_message(ctx, fail, &touched);

    // Stored as a `tool_result` row (section 6) — what the model was told.
    let feedback_row = match db
        .with(|conn| messages::create(conn, ctx.conversation_id, Role::ToolResult, &feedback))
    {
        Ok(row) => row,
        Err(e) => return RepairOutcome::Failed(e.to_string()),
    };
    app.emit(
        "message:created",
        &serde_json::json!({ "message": feedback_row }),
    )
    .ok();

    // Section 15 during repair (Phase 6 F12): pinned → error-trace hits from
    // the failed stage's excerpt → the changeset's touched files → search on
    // the repair query. Resolved and recorded against the feedback row
    // before the request is assembled (section 16).
    let inputs = match DiscoveryInputs::load(db, &project, &ctx.guards) {
        Ok(inputs) => inputs,
        Err(e) => return RepairOutcome::Failed(e.to_string()),
    };
    let resolved = inputs
        .resolve(
            &project,
            &ctx.original_request,
            if settings.agent_enabled() {
                Mode::AgentRepair {
                    excerpt: &fail.excerpt,
                    touched: &touched,
                }
            } else {
                Mode::Repair {
                    excerpt: &fail.excerpt,
                    touched: &touched,
                }
            },
            false,
            &[],
        )
        .await;
    if let Err(e) = discover::record_resolution(
        app,
        db,
        &project,
        ctx.conversation_id,
        feedback_row.id,
        Some(ctx.run_id),
        attempt,
        &resolved,
    ) {
        return RepairOutcome::Failed(e.to_string());
    }
    let context_files: Vec<ContextFile<'_>> = resolved
        .blocks
        .iter()
        .map(|b| ContextFile {
            path: &b.path,
            content: &b.text,
            source: b.source.as_str(),
            revision: crate::model::prompt::content_revision(&b.text),
            line_range: b.lines,
            truncated: false,
        })
        .collect();

    let req = match turn::build_request(
        db,
        &project,
        &settings,
        ctx.conversation_id,
        Some(feedback_row.id),
        &feedback,
        Vec::new(),
        None,
        &context_files,
        PromptMode::Repair,
        Some(crate::model::prompt::RunPromptState {
            run_id: ctx.run_id,
            repair_attempt: attempt,
            failed_stage: Some(fail.stage.as_str().to_owned()),
        }),
        ToolChoice::Required(crate::changeset::schema::TOOL_NAME.to_owned()),
    ) {
        Ok(req) => req,
        Err(e) => return RepairOutcome::Failed(e.to_string()),
    };
    // A repair is a numbered diagnosis procedure over a build log, not
    // reasoning about the project, so it runs on the utility model when one is
    // configured. `build_request` has already resolved the blank case, so this
    // equals the main model otherwise. The budget check, the audit line, and
    // the spec below all read this one name: they must agree, or the run is
    // priced against a model that was never called.
    let mut req = req;
    req.model = req.utility_model.clone();
    let turn_model = req.model.clone();

    // Section 14 / Phase 7 G4: the budget check happens here, with the
    // request in hand, before the call is made.
    let prices = tauri::Manager::state::<crate::cost::PriceTable>(app);
    let prompt_tokens = crate::cost::estimate_prompt_tokens(&req);
    match db.with(|conn| {
        crate::cost::budget::check_run(
            conn,
            &prices,
            &turn_model,
            prompt_tokens,
            ctx.run_id,
            &ctx.guards,
        )
    }) {
        Ok(crate::cost::budget::Verdict::Blocked(guard)) => {
            crate::logging::audit(
                db,
                crate::store::logs::Level::Warn,
                "cost",
                "guard triggered: budget",
                Some(
                    &serde_json::json!({
                        "runId": ctx.run_id,
                        "projectId": ctx.project.id,
                        "detail": guard.message(),
                    })
                    .to_string(),
                ),
            );
            return RepairOutcome::Budget(guard);
        }
        Ok(crate::cost::budget::Verdict::Unpriced) => {
            crate::logging::audit(
                db,
                crate::store::logs::Level::Warn,
                "cost",
                "guard triggered: budget not enforceable for unpriced model",
                Some(&serde_json::json!({ "runId": ctx.run_id, "model": turn_model }).to_string()),
            );
        }
        Ok(crate::cost::budget::Verdict::Ok { .. }) => {}
        Err(e) => return RepairOutcome::Failed(e.to_string()),
    }

    let assistant =
        match db.with(|conn| messages::create(conn, ctx.conversation_id, Role::Assistant, "")) {
            Ok(row) => row,
            Err(e) => return RepairOutcome::Failed(e.to_string()),
        };
    app.emit(
        "message:created",
        &serde_json::json!({ "message": assistant }),
    )
    .ok();

    let spec = TurnSpec {
        conversation_id: ctx.conversation_id,
        project_id: ctx.project.id,
        root: ctx.project.root_path.clone(),
        model_name: turn_model.clone(),
        origin: Origin::Repair,
        repair_attempt: attempt,
        run_id: Some(ctx.run_id),
    };

    match turn::run_turn(app.clone(), spec, assistant.id, req, ctx.cancel.clone()).await {
        TurnResult::Proposed { changeset_id } => {
            match db.with(|conn| cs_store::get(conn, changeset_id)) {
                Ok(Some(c)) if c.status == ChangesetStatus::Proposed => RepairOutcome::Proposed(c),
                Ok(_) => RepairOutcome::Invalid,
                Err(e) => RepairOutcome::Failed(e.to_string()),
            }
        }
        TurnResult::Invalid => RepairOutcome::Invalid,
        TurnResult::NoChangeset => RepairOutcome::NoChangeset,
        TurnResult::Cancelled => RepairOutcome::Cancelled,
        TurnResult::Failed(failure) if failure.budget => RepairOutcome::BudgetMessage {
            code: failure.code,
            message: failure.message,
        },
        TurnResult::Failed(failure) => RepairOutcome::Failed(failure.message),
    }
}

/// Every path the run's applied changesets touched, in path order.
fn touched_paths(db: &Db, ctx: &RunContext) -> Result<Vec<String>, crate::store::StoreError> {
    let run = db.with(|conn| crate::store::runs::get(conn, ctx.run_id))?;
    let mut ids: Vec<i64> = run.map(|r| vec![r.changeset_id]).unwrap_or_default();
    ids.extend(
        db.with(|conn| cs_store::list_for_run(conn, ctx.run_id))?
            .into_iter()
            .filter(|c| c.status == ChangesetStatus::Applied)
            .map(|c| c.id),
    );
    let mut paths = BTreeSet::new();
    for id in ids {
        for edit in db.with(|conn| cs_store::list_edits(conn, id))? {
            paths.insert(edit.path);
        }
    }
    Ok(paths.into_iter().collect())
}

fn repair_message(ctx: &RunContext, fail: &StageFail, touched: &[String]) -> String {
    let data = serde_json::json!({
        "type": "repair_failure_data",
        "stage": fail.stage.as_str(),
        "command": fail.command,
        "exitCode": fail.exit_code,
        "reason": fail.reason,
        "outputExcerpt": fail.excerpt.trim_end(),
        "touchedPaths": touched,
        "originalRequest": ctx.original_request.trim(),
        "contextNote": "Touched file bodies are supplied once in resolved project context."
    });
    format!("A configured pipeline stage failed after Apply.\n\n{data}")
}

/// The status a repair turn's changeset ends with, for the pipeline's log.
pub fn status_word(outcome: &RepairOutcome) -> &'static str {
    match outcome {
        RepairOutcome::Proposed(_) => "proposed",
        RepairOutcome::Invalid => "invalid",
        RepairOutcome::NoChangeset => "no changeset",
        RepairOutcome::Cancelled => "cancelled",
        RepairOutcome::Failed(_) => "failed",
        RepairOutcome::Budget(_) => "budget exceeded",
        RepairOutcome::BudgetMessage { .. } => "budget exceeded",
    }
}
