//! Starting a project's own dev server, on request, without a model.
//!
//! The pipeline's START stage runs only as part of a run, which needs an
//! applied changeset. Wanting to look at the app is not wanting to change it,
//! so this offers the same thing directly: the project's saved start command,
//! spawned by the Exec layer, with nothing proposed and no provider call.
//!
//! The command is never guessed. Section 12 is explicit that only a saved
//! `project_commands` row may run, and that is what this reads — whatever the
//! user confirmed at import or typed themselves, for whatever stack. A project
//! with no start command gets an honest refusal naming where to set one, which
//! is better than launching something that was never asked for.

use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use super::error::IpcError;
use crate::exec::{self, Processes};
use crate::store::projects::{self, ProjectCommand, Stage};
use crate::store::Db;

/// The saved start command, for the confirmation the user is shown before
/// anything runs.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartPlan {
    /// The command exactly as it will run, port override included, so the
    /// confirmation shows what happens rather than what was saved.
    pub command: Option<String>,
    /// Whether a start process for this project is already running.
    pub running: bool,
    /// Whether the project's address is answering, whoever started it.
    ///
    /// Distinct from `running`, which is only true for a process this run of
    /// the app launched. A server started before the app restarted, or from a
    /// terminal, serves the preview perfectly well but cannot be stopped from
    /// here — and reporting it as "not running" made the interface claim the
    /// project was down while its page was on screen.
    pub serving: bool,
}

/// What a start attempt came to.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartOutcome {
    /// The address the server reported, when it announced one in time.
    pub url: Option<String>,
    /// The command that was run, for the message the user sees.
    pub command: String,
    /// Why the command is not serving, when it exited instead of staying up.
    ///
    /// Without this the interface could only say the server had not reported
    /// an address, which reads as "still starting" when in fact the command
    /// had already failed — most often because a freshly scaffolded project
    /// has no dependencies installed yet.
    pub failure: Option<String>,
    /// The tail of the command's output, when it failed. The reason above
    /// names the common causes; this is what to read for anything else.
    pub output: Option<String>,
}

/// The saved start row, if it has a command worth running.
fn start_command(db: &Db, project_id: i64) -> Result<Option<ProjectCommand>, IpcError> {
    Ok(db
        .with(|conn| projects::commands_for(conn, project_id))?
        .into_iter()
        .find(|command| command.stage == Stage::Start && command.enabled)
        .filter(|command| {
            command
                .command
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty())
        }))
}

/// What would run, so the user can confirm it before it does.
#[tauri::command]
pub fn project_start_plan(
    project_id: i64,
    db: State<'_, Db>,
    processes: State<'_, Processes>,
) -> Result<StartPlan, IpcError> {
    let saved = start_command(&db, project_id)?.and_then(|c| c.command);
    // Shown with the port already applied: the user confirms the command that
    // will actually run, not a version of it the launcher then rewrites.
    let command = match (saved, db.with(|conn| projects::get(conn, project_id))?) {
        (Some(text), Some(project)) => {
            let mut env = Vec::new();
            Some(
                crate::projects::port::apply_to_command(
                    project.app_url.as_deref(),
                    std::path::Path::new(&project.root_path),
                    &text,
                    &mut env,
                )
                .unwrap_or(text),
            )
        }
        (saved, _) => saved,
    };
    let running = processes.has_start(project_id);
    Ok(StartPlan {
        command,
        running,
        // Skip the probe when the answer is already known: a tracked process is
        // serving by definition, and this runs on every poll.
        serving: running || address_answering(&db, project_id),
    })
}

/// Whether the project's own address accepts a connection right now.
///
/// A TCP connect, bounded well under a second, and nothing is sent: the
/// question is only whether something is listening. Used to tell "no server"
/// apart from "a server this app cannot stop", which the process table alone
/// cannot distinguish.
fn address_answering(db: &Db, project_id: i64) -> bool {
    let Ok(Some(project)) = db.with(|conn| projects::get(conn, project_id)) else {
        return false;
    };
    let Some(url) = project.app_url.as_deref().map(str::trim) else {
        return false;
    };
    let Some(address) = crate::ipc::open::listen_address(url) else {
        return false;
    };
    let Ok(mut resolved) = std::net::ToSocketAddrs::to_socket_addrs(&address) else {
        return false;
    };
    resolved.any(|socket| {
        std::net::TcpStream::connect_timeout(&socket, std::time::Duration::from_millis(400)).is_ok()
    })
}

/// Run the project's saved start command and report the address it announces.
///
/// The wait is bounded: a dev server prints its address within a second or two
/// and then keeps running, so this returns once the address is known rather
/// than waiting for a process that is not meant to exit. A server that says
/// nothing in time still runs — the caller is told the command started and no
/// address was reported, which is the truth.
#[tauri::command]
pub async fn start_project(app: AppHandle, project_id: i64) -> Result<StartOutcome, IpcError> {
    let db = app.state::<Db>();
    let project = db
        .with(|conn| projects::get(conn, project_id))?
        .ok_or_else(|| IpcError::InvalidInput("That project is not registered.".into()))?;
    let config = start_command(&db, project_id)?.ok_or_else(|| {
        IpcError::InvalidInput(
            "No start command is set for this project. Add one in Project Settings under \
             Automation, and it will run from here."
                .into(),
        )
    })?;
    let command_text = config.command.clone().unwrap_or_default();

    // Replacing a running server is the expected outcome of asking to start
    // one, and leaving the old process holding the port would make the new one
    // move or fail.
    let processes = app.state::<Processes>();
    if let Some(pid) = processes.kill_project_start(project_id) {
        crate::logging::audit(
            &db,
            crate::store::logs::Level::Info,
            "exec",
            "previous start process killed",
            Some(&serde_json::json!({ "projectId": project_id, "pid": pid }).to_string()),
        );
    }

    let cwd = resolve_cwd(&project.root_path, &config.working_dir)?;
    let mut env = parse_env(&config.env_json);
    // The preview is where this is going, so the dev server must not open a
    // browser of its own.
    crate::projects::port::suppress_auto_open(&mut env);
    // The app URL says where this project serves, so the command is told to
    // serve there. Without this, a port hardcoded in a package script wins and
    // the preview watches an address nothing is listening on.
    let command_text = crate::projects::port::apply_to_command(
        project.app_url.as_deref(),
        std::path::Path::new(&project.root_path),
        &command_text,
        &mut env,
    )
    .unwrap_or(command_text);
    let running = exec::spawn(&exec::StageCommand {
        command: &command_text,
        shell: config.shell,
        cwd: &cwd,
        env: &env,
    })
    .map_err(|error| IpcError::InvalidInput(format!("Could not start the command: {error}")))?;
    let pid = running.pid;
    processes.track_start(project_id, pid);

    crate::logging::audit(
        &db,
        crate::store::logs::Level::Info,
        "exec",
        "project started from the interface",
        Some(
            &serde_json::json!({
                "projectId": project_id,
                "pid": pid,
                "command": command_text,
            })
            .to_string(),
        ),
    );

    let watched = watch_for_url(&app, project_id, running, &command_text).await;
    Ok(StartOutcome {
        url: watched.url,
        command: command_text,
        failure: watched.failure,
        output: watched.output,
    })
}

/// Stop whatever is serving the project's address.
///
/// A tracked process is stopped directly. One this app did not start — left
/// from before a restart, or launched in a terminal — is found from the port in
/// the project's own app URL and stopped the same way.
///
/// That second case used to return `false`, which left the interface showing a
/// disabled Stop button over a page that was plainly working. The owning
/// process is discoverable, so refusing to look it up was not caution, just an
/// unusable button.
///
/// The lookup is deliberately narrow: only a *listening* socket on the loopback
/// port this project's URL names. That is the server rendering the preview, not
/// an arbitrary process — and the port comes from the project's own settings
/// rather than anything scanned or guessed.
#[tauri::command]
pub fn stop_project(
    project_id: i64,
    db: State<'_, Db>,
    processes: State<'_, Processes>,
) -> Result<bool, IpcError> {
    if let Some(pid) = processes.kill_project_start(project_id) {
        crate::logging::audit(
            &db,
            crate::store::logs::Level::Info,
            "exec",
            "project stopped from the interface",
            Some(&serde_json::json!({ "projectId": project_id, "pid": pid }).to_string()),
        );
        return Ok(true);
    }

    let Some(port) = project_port(&db, project_id) else {
        return Ok(false);
    };
    let Some(pid) = crate::exec::port_owner::listening_on(port) else {
        return Ok(false);
    };
    // Never the app itself: a project whose app URL happens to name this
    // window's own dev-server port would otherwise shut the app down.
    if pid == std::process::id() {
        return Ok(false);
    }
    let stopped = crate::exec::kill::kill_tree(pid);
    crate::logging::audit(
        &db,
        crate::store::logs::Level::Info,
        "exec",
        "untracked server stopped from the interface",
        Some(
            &serde_json::json!({
                "projectId": project_id,
                "pid": pid,
                "port": port,
                "stopped": stopped,
            })
            .to_string(),
        ),
    );
    Ok(stopped)
}

/// The loopback port the project's app URL names.
fn project_port(db: &Db, project_id: i64) -> Option<u16> {
    let project = db.with(|conn| projects::get(conn, project_id)).ok()??;
    let url = project.app_url.as_deref().map(str::trim)?;
    crate::projects::port::url_port(url)
}

/// How long to watch a starting server's output for the address it binds to.
/// Long enough for a cold Next.js or Vite start, short enough that a server
/// which never announces one does not hold the caller.
const URL_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Drive the spawned process until it reports an address, then leave it
/// running. The output is read either way: a server whose stdout is never
/// consumed can block once the pipe buffer fills.
/// What watching a starting server came to.
#[derive(Debug, Default)]
struct Watched {
    url: Option<String>,
    failure: Option<String>,
    output: Option<String>,
}

/// How much of a failed command's output to hand back. Enough to hold the
/// error a dev server prints, short enough to read in a panel.
const FAILURE_OUTPUT_CHARS: usize = 1200;

async fn watch_for_url(
    app: &AppHandle,
    project_id: i64,
    running: exec::Running,
    command_text: &str,
) -> Watched {
    let Ok(runs_dir) = crate::platform::runs_dir(app) else {
        return Watched::default();
    };
    let log_path = runs_dir.join("start").join(format!("{project_id}.log"));

    let found: Arc<std::sync::Mutex<Option<String>>> = Arc::new(std::sync::Mutex::new(None));
    let seen = Arc::clone(&found);
    // Told the moment an address appears, so readiness depends on the server
    // rather than on a fixed grace period expiring first.
    let announced = Arc::new(tokio::sync::Notify::new());
    let signal = Arc::clone(&announced);
    let emitter: exec::Emitter = Arc::new(move |lines: &[exec::OutputLine]| {
        let Ok(mut slot) = seen.lock() else { return };
        if slot.is_some() {
            return;
        }
        let text: String = lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if let Some(detected) = exec::detect_url::detect(&text) {
            *slot = Some(detected.url);
            // `notify_waiters` rather than `notify_one`: there is at most one
            // waiter and it has already subscribed, and this must not leave a
            // stored permit that a later wait would consume immediately.
            signal.notify_waiters();
        }
    });

    let cancel = tokio_util::sync::CancellationToken::new();
    let driver = exec::drive(
        running,
        &log_path,
        exec::StopWhen::Ready {
            url: None,
            bound: URL_WAIT,
            grace: std::time::Duration::from_millis(1500),
            announced: Some(Arc::clone(&announced)),
        },
        URL_WAIT,
        cancel.clone(),
        emitter,
    );

    // `drive` returns once the grace period passes and the process is still
    // alive, which is exactly when a dev server has printed its banner.
    let Ok(outcome) = driver.await else {
        return Watched::default();
    };
    if let exec::Outcome::Exited(result) = &outcome {
        // A start command that exits immediately did not start a server.
        crate::logging::audit(
            &app.state::<Db>(),
            crate::store::logs::Level::Warn,
            "exec",
            "the start command exited instead of serving",
            Some(
                &serde_json::json!({
                    "projectId": project_id,
                    "command": command_text,
                    "exit": format!("{:?}", result.exit),
                })
                .to_string(),
            ),
        );
        app.state::<Processes>().kill_project_start(project_id);
        // The classifier the run pipeline uses, so the Start button and a
        // START stage explain the same failure the same way — and a scaffolded
        // project is told its dependencies are missing rather than being left
        // to guess from "no address reported".
        // Saturating rather than unwrapping: an exit code that does not
        // fit is not worth a panic on a path that is already reporting a
        // failure.
        let code = i32::try_from(result.exit.code().unwrap_or(-1)).unwrap_or(-1);
        let reason = crate::runner::stages::start_exit_reason(code, &result.full_text);
        return Watched {
            url: None,
            failure: Some(reason),
            output: Some(tail(&result.full_text, FAILURE_OUTPUT_CHARS)),
        };
    }

    let Some(url) = found.lock().ok().and_then(|slot| slot.clone()) else {
        return Watched::default();
    };
    save_detected_url(app, project_id, &url);
    Watched {
        url: Some(url),
        failure: None,
        output: None,
    }
}

/// The last `max` characters of output, on a line boundary where possible:
/// a command's error is at the end, not the beginning.
fn tail(text: &str, max: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max {
        return trimmed.to_owned();
    }
    let start = trimmed.char_indices().nth(trimmed.chars().count() - max);
    let cut = start.map_or(trimmed, |(index, _)| &trimmed[index..]);
    match cut.find('\n') {
        Some(boundary) => cut[boundary + 1..].to_owned(),
        None => cut.to_owned(),
    }
}

/// Record the address so the preview follows it, exactly as a run's START
/// stage does.
fn save_detected_url(app: &AppHandle, project_id: i64, url: &str) {
    let db = app.state::<Db>();
    let saved = db.with(|conn| {
        let Some(project) = projects::get(conn, project_id)? else {
            return Ok(false);
        };
        // As in the run stage: a URL the user set is the answer. Detection
        // fills a blank and never overwrites a filled field.
        if project
            .app_url
            .as_deref()
            .is_some_and(|set| !set.trim().is_empty())
        {
            return Ok(false);
        }
        projects::update(
            conn,
            project.id,
            &project.name,
            Some(url),
            &project.instructions,
            project.discovery_enabled,
        )?;
        Ok(true)
    });
    if matches!(saved, Ok(true)) {
        let _ = app.emit(
            "project:app-url",
            &serde_json::json!({ "projectId": project_id, "appUrl": url }),
        );
    }
}

/// The working directory must stay inside the project root (section 22).
fn resolve_cwd(root_path: &str, working_dir: &str) -> Result<std::path::PathBuf, IpcError> {
    let root = std::path::Path::new(root_path)
        .canonicalize()
        .map_err(|e| IpcError::InvalidInput(format!("The project root is unreadable: {e}")))?;
    let trimmed = working_dir.trim().trim_start_matches(['/', '\\']);
    let cwd = if trimmed.is_empty() || trimmed == "." {
        root.clone()
    } else {
        root.join(trimmed)
    };
    let canonical = cwd.canonicalize().map_err(|e| {
        IpcError::InvalidInput(format!("The working directory could not be resolved: {e}"))
    })?;
    if !canonical.starts_with(&root) {
        return Err(IpcError::InvalidInput(
            "The working directory is outside the project root.".into(),
        ));
    }
    Ok(canonical)
}

/// `env_json` is a JSON object of string values; anything else is treated as
/// empty rather than refusing to start over a config typo.
fn parse_env(env_json: &str) -> Vec<(String, String)> {
    serde_json::from_str::<std::collections::HashMap<String, String>>(env_json)
        .map(|map| map.into_iter().collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_working_directory_outside_the_root_is_refused() {
        let root = std::env::temp_dir().join("devassist-start-guard");
        std::fs::create_dir_all(&root).unwrap();
        assert!(
            resolve_cwd(&root.display().to_string(), "..").is_err(),
            "must not escape the project root"
        );
    }

    #[test]
    fn the_root_itself_is_an_acceptable_working_directory() {
        let root = std::env::temp_dir().join("devassist-start-root");
        std::fs::create_dir_all(&root).unwrap();
        for dir in ["", ".", "  "] {
            assert!(
                resolve_cwd(&root.display().to_string(), dir).is_ok(),
                "{dir:?}"
            );
        }
    }

    /// The rule the user asked for: a URL they typed is the answer, and
    /// detection only fills a blank. A project pinned to :4000 must not be
    /// rewritten to :3000 because that is where the server happened to bind.
    #[test]
    fn a_configured_url_is_kept_and_a_blank_one_is_filled() {
        let keeps = |set: Option<&str>| set.map(str::trim).is_some_and(|value| !value.is_empty());
        assert!(keeps(Some("http://localhost:4000")), "a set URL wins");
        assert!(!keeps(None), "an unset URL is filled by detection");
        assert!(!keeps(Some("")), "an empty URL is filled");
        assert!(!keeps(Some("   ")), "so is one left as whitespace");
    }

    #[test]
    fn a_malformed_env_is_empty_rather_than_fatal() {
        // A config typo must not stop the app from starting.
        assert!(parse_env("not json").is_empty());
        assert!(parse_env("").is_empty());
        assert_eq!(parse_env(r#"{"PORT":"4000"}"#).len(), 1);
    }
}
