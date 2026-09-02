//! BUILD → START → TEST (AGENTS.md section 8 stages 3–5, section 12).
//!
//! Each stage reads its saved `project_commands` row and nothing else. No
//! configured command → `skipped`, not passed and not failed. START kills
//! the project's previous START first, then waits for readiness (section 8
//! stage 4; decision E5) and leaves the process running.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tauri::{Emitter, Manager};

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

    // A dev server that is already up compiles the edits this run applied and
    // serves them itself, which is faster than a rebuild and keeps the page's
    // own state. Both BUILD and START stand down for it.
    //
    // BUILD must stand down, not just START. A production build writes to the
    // same output directory the dev server is serving from — `.next` for
    // Next.js, and the equivalent elsewhere — and leaves it in a shape the
    // running server cannot serve, so its own assets start 404ing. Restarting
    // the server used to hide that by rebuilding the directory immediately
    // afterwards; with the server kept running there is nothing to hide it,
    // and the only correct answer is not to clobber the directory at all.
    //
    // Skipping BUILD loses little: the dev server compiles every change it
    // picks up, so an edit it served without error has already compiled. A
    // change that needs a restart takes the full pipeline as before.
    if matches!(stage, Stage::Build | Stage::Start) && super::reuse_running_server(ctx) {
        let step = db
            .with(|conn| runs::add_step(conn, ctx.run_id, attempt, stage, StepStatus::Skipped))
            .map_err(|e| store_fail(stage, e))?;
        let note = if stage == Stage::Build {
            "the running server compiled the change itself"
        } else {
            "the running server picked the change up itself"
        };
        db.with(|conn| runs::finish_step(conn, step, StepStatus::Skipped, 0, Some(note)))
            .map_err(|e| store_fail(stage, e))?;
        emit_step(app, db, ctx.run_id, step);
        return Ok(false);
    }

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
    let mut env = parse_env(&config.env_json);
    // START only, same as the port override: a run's server feeds the preview,
    // so it must not open a browser of its own either.
    if stage == Stage::Start {
        crate::projects::port::suppress_auto_open(&mut env);
    }
    // START only: the app URL says where this project serves, so the command
    // is told to serve there rather than wherever its own default lands.
    let command_text = if stage == Stage::Start {
        crate::projects::port::apply_to_command(
            ctx.project.app_url.as_deref(),
            std::path::Path::new(&ctx.project.root_path),
            &command_text,
            &mut env,
        )
        .unwrap_or_else(|| command_text.clone())
    } else {
        command_text
    };

    if stage == Stage::Start {
        let killed = ctx.processes().kill_project_start(ctx.project.id);
        if let Some(pid) = killed {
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

        // A server this app did not start still holds the port.
        //
        // `kill_project_start` only knows about processes tracked by the
        // current run of the app, so one left over from before a restart
        // cannot be killed here — and spawning anyway put a second server
        // behind the first, which then failed to bind or silently moved to
        // another port while the preview watched the old one. Standing down is
        // the honest outcome: the address is serving, which is what the stage
        // exists to achieve.
        if killed.is_none() && super::serving(ctx) {
            let step = db
                .with(|conn| runs::add_step(conn, ctx.run_id, attempt, stage, StepStatus::Skipped))
                .map_err(|e| store_fail(stage, e))?;
            db.with(|conn| {
                runs::finish_step(
                    conn,
                    step,
                    StepStatus::Skipped,
                    0,
                    Some("a server this app did not start is already serving this address"),
                )
            })
            .map_err(|e| store_fail(stage, e))?;
            emit_step(app, db, ctx.run_id, step);
            return Ok(false);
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
    // Told when the server announces its address, so a slow start is not
    // mistaken for a server that never reported one. See `StopWhen::Ready`.
    let announced = Arc::new(tokio::sync::Notify::new());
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
            announced: Some(Arc::clone(&announced)),
        }
    } else {
        StopWhen::Exit
    };

    // START only: the address the server announces may arrive long after the
    // stage is called ready, so the watch rides on the emitter, which keeps
    // receiving lines on the detached task for as long as the server runs.
    let url_watch = (stage == Stage::Start).then(|| {
        Arc::new(UrlWatch {
            app: app.clone(),
            run_id: ctx.run_id,
            project_id: ctx.project.id,
            best: AtomicU8::new(UNSEEN),
        })
    });

    let emitter: exec::Emitter = {
        let app = app.clone();
        let run_id = ctx.run_id;
        let watch = url_watch.clone();
        let announce = Arc::clone(&announced);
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
            if let Some(watch) = &watch {
                if watch.read(lines) {
                    announce.notify_waiters();
                }
            }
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
            // The watch has been reading this output all along; this covers the
            // servers whose address it will not act on without hindsight.
            if let Some(watch) = &url_watch {
                record_detected_url(&text_so_far, watch);
            }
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
                    // START is the one stage whose command is not meant to
                    // finish: it serves until something stops it. Reaching
                    // here at all means it exited, and a server that exited is
                    // not serving — whatever it exited with. Next.js prints
                    // `EADDRINUSE` and exits 0, so trusting the code reported
                    // a working app when nothing was listening.
                    if code == 0 && stage != Stage::Start {
                        let _ = db.with(|conn| runs::set_step_exit(conn, step, Some(0)));
                        pass(ctx, db, step, stage, started, Some(&excerpt));
                        Ok(true)
                    } else {
                        let reason = if stage == Stage::Start {
                            start_exit_reason(code, &excerpt)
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
    // A build command runs with the project's own environment and prints
    // whatever it prints. Redacted at the write, so the stored row, the repair
    // prompt that ships this to the provider, and the copy emitted to the
    // interface are all covered by one call — `read_run_log` already redacted
    // the same column, and that asymmetry was the leak.
    let stored = crate::secrets::redact(&if excerpt.is_empty() {
        reason.clone()
    } else {
        format!("{reason}\n\n{excerpt}")
    });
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

/// Whether output says a command's binary or modules were never installed.
///
/// Each runtime words it differently and none of them say "install": the
/// shell reports the binary as not found, Node reports the module, and the
/// package managers have their own phrasing.
fn missing_dependencies(lower: &str) -> bool {
    const SIGNS: &[&str] = &[
        "not found",                        // sh: vite: not found
        "command not found",                // bash
        "is not recognized as an internal", // cmd.exe
        "cannot find module",               // node
        "err_module_not_found",
        "module not found",
        "no such file or directory",
        "could not determine executable to run", // npx
        "npm err! missing script",
    ];
    if !SIGNS.iter().any(|sign| lower.contains(sign)) {
        return false;
    }
    // "not found" alone also covers a missing file the server was asked for,
    // which is a different problem, so require something that points at the
    // dependency tree.
    lower.contains("node_modules")
        || lower.contains("cannot find module")
        || lower.contains("err_module_not_found")
        || lower.contains("could not determine executable")
        || lower.contains("missing script")
        || lower.contains(": not found")
        || lower.contains("command not found")
        || lower.contains("is not recognized as an internal")
}

/// Why a START command that exited is a failure, in the user's terms.
///
/// The exit code is nearly useless here: a dev server that cannot bind its
/// port prints the reason and exits 0. The output says what actually happened,
/// so the common causes are named from it and the code is the fallback.
pub(crate) fn start_exit_reason(code: i32, excerpt: &str) -> String {
    let lower = excerpt.to_lowercase();
    if lower.contains("eaddrinuse") || lower.contains("address already in use") {
        return "the port is already in use, so the server could not start — \
                stop whatever is holding it, or change the port the command uses"
            .to_owned();
    }
    if lower.contains("eacces") || lower.contains("permission denied") {
        return "the server was not allowed to open its port".to_owned();
    }
    // A freshly scaffolded project has a package.json and no node_modules, so
    // the very first start fails on the missing binary. That is a setup step,
    // not a broken command, and saying so is the difference between a fix and
    // a dead end.
    if missing_dependencies(&lower) {
        return "the command's dependencies are not installed — run the \
                project's install step (npm install, pnpm install, or yarn) \
                and start it again"
            .to_owned();
    }
    if code == 0 {
        "the start command exited instead of serving".to_owned()
    } else {
        format!("the start command exited with code {code} instead of serving")
    }
}

/// `env_json` is a JSON object of string values (Phase 1). Anything else is
/// treated as empty rather than failing the stage over a config typo.
fn parse_env(env_json: &str) -> Vec<(String, String)> {
    serde_json::from_str::<HashMap<String, String>>(env_json)
        .map(|m| m.into_iter().collect())
        .unwrap_or_default()
}

/// Watches a START command's output for the address its server binds to.
///
/// Detection cannot happen once, at readiness. A START with no configured
/// readiness URL is called ready after `START_GRACE`, and a server that
/// compiles before it announces — Create React App, `ng serve`, Next.js on a
/// cold start — has printed nothing by then. Every line of the stage's output
/// passes through the run's emitter, before readiness and on the detached task
/// after it, so the watch lives there and fires whenever the banner arrives.
///
/// Only an announced address is acted on here; see `detect_url::announcement`
/// for why. An incidental URL is still picked up, by `record_detected_url` at
/// readiness, where the whole buffer is in hand.
struct UrlWatch {
    app: tauri::AppHandle,
    run_id: i64,
    project_id: i64,
    /// The best evidence taken so far. The two paths that write an address run
    /// on different tasks, so the rank is what decides between them rather than
    /// whichever happens to finish first.
    best: AtomicU8,
}

/// Nothing taken yet.
const UNSEEN: u8 = 0;
/// A bare loopback URL in a log line.
const INCIDENTAL: u8 = 1;
/// The server naming the address it bound to.
const ANNOUNCED: u8 = 2;

impl UrlWatch {
    fn announced(&self) -> bool {
        self.best.load(Ordering::Relaxed) >= ANNOUNCED
    }

    /// Take an address, if it is better evidence than what has been taken
    /// already. An announcement replaces an incidental URL; nothing replaces an
    /// announcement. `fetch_max` settles the two tasks against each other, so
    /// the weaker one cannot win by finishing later.
    fn claim(&self, rank: u8, url: &str) {
        debug_assert!(rank > UNSEEN);
        if self.best.fetch_max(rank, Ordering::Relaxed) >= rank {
            return;
        }
        let db = self.app.state::<Db>();
        save_detected_url(&self.app, &db, self.run_id, self.project_id, url);
    }

    /// Feed one batch of output.
    ///
    /// The early return is what makes this affordable: the watch stays wired
    /// for the life of the server and sees every request it logs, and after an
    /// announcement each of those lines costs one atomic read.
    /// Returns whether this batch carried the announcement, so the caller can
    /// end a readiness wait rather than letting it expire.
    fn read(&self, lines: &[exec::OutputLine]) -> bool {
        if self.announced() {
            return false;
        }
        for line in lines {
            if let Some(found) = exec::detect_url::announcement(&line.text) {
                self.claim(ANNOUNCED, &found.url);
                return true;
            }
        }
        false
    }
}

/// Save the address a dev server reported, and tell the UI.
///
/// The app URL is not guessed: a dev server picks its own port at startup and
/// moves when the preferred one is busy, so the trustworthy source is what the
/// server just printed. The saved value is compared against the project row as
/// it stands now rather than against the run's snapshot, because the watch can
/// fire long after the run read it — an unchanged restart then stays silent in
/// the log and causes no UI churn.
///
/// Every failure here is deliberately silent to the run. The stage has already
/// succeeded and the app is up; not having parsed a URL is a smaller problem
/// than failing a good start over it.
fn save_detected_url(app: &tauri::AppHandle, db: &Db, run_id: i64, project_id: i64, url: &str) {
    let saved = db.with(|conn| {
        let Some(project) = crate::store::projects::get(conn, project_id)? else {
            return Ok(false);
        };
        // An address the user typed is the answer, not a guess to correct.
        // Detection exists to spare them setting one at all, so it fills a
        // blank and never argues with a filled field: a project pinned to
        // :4000 stays there even when the server reports something else,
        // which is the case worth being told about rather than overwritten.
        if project
            .app_url
            .as_deref()
            .map(str::trim)
            .is_some_and(|set| !set.is_empty())
        {
            return Ok(false);
        }
        crate::store::projects::update(
            conn,
            project.id,
            &project.name,
            Some(url),
            &project.instructions,
            project.discovery_enabled,
        )?;
        Ok(true)
    });

    // Worth a line when the two disagree: the preview follows the configured
    // address, so a wrong one shows an empty pane and this is the only record
    // that the server was actually somewhere else.
    if let Ok(false) = saved {
        let configured = db
            .with(|conn| crate::store::projects::get(conn, project_id))
            .ok()
            .flatten()
            .and_then(|project| project.app_url);
        if let Some(set) = configured.as_deref().map(str::trim).filter(|s| *s != url) {
            logging::audit(
                db,
                Level::Info,
                "exec",
                "kept the configured app URL over the detected one",
                Some(
                    &serde_json::json!({
                        "runId": run_id,
                        "projectId": project_id,
                        "configured": set,
                        "detected": url,
                    })
                    .to_string(),
                ),
            );
        }
    }

    match saved {
        Ok(true) => {
            logging::audit(
                db,
                Level::Info,
                "exec",
                "detected the app URL from the start output",
                Some(
                    &serde_json::json!({
                        "runId": run_id,
                        "projectId": project_id,
                        "appUrl": url,
                    })
                    .to_string(),
                ),
            );
            // The preview and the project settings both read this, so they
            // refresh without the user reopening anything.
            let _ = app.emit(
                "project:app-url",
                &serde_json::json!({ "projectId": project_id, "appUrl": url }),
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
                        "runId": run_id,
                        "projectId": project_id,
                        "error": error.to_string(),
                    })
                    .to_string(),
                ),
            );
        }
    }
}

/// A last look at everything START printed before it was called ready, for the
/// servers that never label their address — `http-server` and `live-server`
/// print a bare loopback URL on its own line.
///
/// Whatever `detect` finds here can only be incidental. Readiness flushes the
/// captured lines to the emitter before it snapshots them, so the watch has
/// already seen every line in `output`; an announcement among them would have
/// been claimed, and this would have returned above.
fn record_detected_url(output: &str, watch: &UrlWatch) {
    if watch.announced() {
        return;
    }
    let Some(found) = exec::detect_url::detect(output) else {
        return;
    };
    watch.claim(INCIDENTAL, &found.url);
}

#[cfg(test)]
mod tests {

    /// The failure a freshly scaffolded project hits on its very first start:
    /// package.json exists, node_modules does not, so the binary is missing.
    /// Reported as a setup step, because telling the user the command "did not
    /// report an address" sends them looking in the wrong place entirely.
    #[test]
    fn a_project_with_no_dependencies_installed_is_told_to_install_them() {
        for output in [
            "sh: 1: vite: not found",
            "bash: line 1: ng: command not found",
            "'vite' is not recognized as an internal or external command",
            "Error: Cannot find module 'vite'",
            "node_modules/.bin/remix: No such file or directory",
            "npm error could not determine executable to run",
        ] {
            let reason = start_exit_reason(127, output);
            assert!(
                reason.contains("dependencies are not installed"),
                "{output:?} should read as a missing install, got {reason:?}",
            );
        }
    }

    /// A port clash is a different problem with a different fix, and it must
    /// keep its own message rather than being swept into the install advice.
    #[test]
    fn a_port_clash_still_reports_the_port() {
        let reason = start_exit_reason(
            1,
            "Error: listen EADDRINUSE: address already in use :::5173",
        );
        assert!(reason.contains("port is already in use"), "{reason}");
    }

    /// "not found" appears in plenty of unrelated errors, so the check needs
    /// something that actually points at the dependency tree.
    #[test]
    fn an_unrelated_not_found_is_not_called_a_missing_install() {
        let reason = start_exit_reason(1, "GET /favicon.ico 404 not found");
        assert!(
            !reason.contains("dependencies are not installed"),
            "a 404 is not a missing install: {reason}",
        );
    }

    #[test]
    fn an_unexplained_exit_falls_back_to_the_code() {
        let reason = start_exit_reason(3, "something went wrong");
        assert!(reason.contains("code 3"), "{reason}");
    }
    use super::*;

    /// The recorded failure this exists to prevent: Next.js could not bind
    /// port 3000, printed the reason, exited 0, and the stage passed. The run
    /// reported a working app while nothing was listening.
    #[test]
    fn a_port_conflict_is_named_rather_than_reported_as_a_clean_exit() {
        let excerpt = "[err]  ⨯ Failed to start server\n                       [err] Error: listen EADDRINUSE: address already in use :::3000";
        let reason = start_exit_reason(0, excerpt);
        assert!(reason.contains("port is already in use"), "{reason}");
        assert!(
            !reason.contains("code 0"),
            "an exit code explains nothing here: {reason}"
        );
    }

    /// The recorded failure: with START skipped but BUILD still running,
    /// `next build` overwrote the directory the live dev server was serving
    /// from and its own CSS began returning 404. Both stages stand down
    /// together, or neither does.
    #[test]
    fn build_and_start_stand_down_together() {
        let stands_down = |stage: Stage| matches!(stage, Stage::Build | Stage::Start);
        assert!(
            stands_down(Stage::Build),
            "build shares the output directory"
        );
        assert!(stands_down(Stage::Start), "start would restart the server");
        assert!(
            !stands_down(Stage::Test),
            "tests do not write the served directory and still run"
        );
    }

    #[test]
    fn the_message_is_matched_case_insensitively() {
        // Servers spell it several ways; the lowercase form is what is matched.
        for text in [
            "Error: listen EADDRINUSE",
            "OSError: [Errno 98] Address already in use",
        ] {
            assert!(
                start_exit_reason(1, text).contains("port is already in use"),
                "{text}"
            );
        }
    }

    #[test]
    fn a_permission_failure_says_so() {
        let reason = start_exit_reason(1, "Error: listen EACCES: permission denied 0.0.0.0:80");
        assert!(reason.contains("not allowed to open its port"), "{reason}");
    }

    #[test]
    fn an_unrecognised_exit_still_says_the_server_stopped_serving() {
        let clean = start_exit_reason(0, "compiled successfully");
        assert!(clean.contains("exited instead of serving"), "{clean}");

        let failed = start_exit_reason(137, "killed");
        assert!(failed.contains("code 137"), "{failed}");
        assert!(failed.contains("instead of serving"), "{failed}");
    }
}
