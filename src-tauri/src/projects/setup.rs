//! Fill in a project's commands and app URL once its stack becomes visible.
//!
//! Detection used to run only when a folder was imported, which meant a
//! project the agent scaffolded from an empty directory never got any: the
//! `package.json` that reveals the stack did not exist when the project row
//! was created, and nothing looked again afterwards. The user was left with
//! "no start command saved" for a project the agent had just built.
//!
//! So the same detection the import path runs is run again after an apply
//! writes files. It is deliberately one-directional: a blank field is filled
//! in, and a field with anything in it is left exactly as it is. Once the user
//! (or an earlier detection) has set a start command, this never touches it
//! again — their choice outlives any later guess.

use std::path::Path;

use crate::projects::detect::{self, SuggestedCommand};
use crate::store::projects::{self, Project, ProjectCommand, Stage};
use crate::store::{Db, StoreError};

/// What a setup pass changed, for the audit log and for tests.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Detected {
    /// Stages whose command was blank and has now been filled in.
    pub stages: Vec<Stage>,
    /// The app URL, when it was blank and a stack default was available.
    pub app_url: Option<String>,
}

impl Detected {
    pub fn is_empty(&self) -> bool {
        self.stages.is_empty() && self.app_url.is_none()
    }
}

/// Detect and store anything still missing for `project`.
///
/// Safe to call after every apply: with nothing new to find it reads the
/// manifest, decides there is nothing blank to fill, and writes nothing.
pub fn detect_missing(db: &Db, project: &Project) -> Result<Detected, StoreError> {
    let root = Path::new(&project.root_path);
    let suggestions = detect::suggest_commands(root);
    if suggestions.is_empty() {
        return Ok(Detected::default());
    }

    let existing = db.with(|conn| projects::commands_for(conn, project.id))?;
    let (updated, stages) = merge(&existing, &suggestions);
    if !stages.is_empty() {
        db.with_mut(|conn| projects::upsert_commands(conn, project.id, &updated))?;
    }

    // The URL is only ever filled when blank. A user who pointed the preview
    // at a particular port meant it, and the port module treats that setting
    // as an instruction to the dev server rather than a description of it.
    let app_url = match project.app_url.as_deref() {
        Some(url) if !url.trim().is_empty() => None,
        _ => detect::suggested_app_url(root, &suggestions),
    };
    if let Some(url) = app_url.as_deref() {
        db.with(|conn| {
            projects::update(
                conn,
                project.id,
                &project.name,
                Some(url),
                &project.instructions,
                project.discovery_enabled,
            )
        })?;
    }

    Ok(Detected { stages, app_url })
}

/// The rows to save, and which stages were actually filled in.
///
/// Every project has a row per stage from registration, with a NULL command
/// until something sets one, so "not set" means a blank command rather than a
/// missing row. Only that field is touched: timeout, shell, working directory,
/// readiness and env are left as they are, because a user may have set them
/// on a stage whose command is still empty.
fn merge(
    existing: &[ProjectCommand],
    suggestions: &[SuggestedCommand],
) -> (Vec<ProjectCommand>, Vec<Stage>) {
    let mut rows = existing.to_vec();
    let mut filled = Vec::new();

    for suggestion in suggestions {
        let Some(row) = rows.iter_mut().find(|row| row.stage == suggestion.stage) else {
            continue;
        };
        let already_set = row
            .command
            .as_deref()
            .is_some_and(|command| !command.trim().is_empty());
        if already_set {
            continue;
        }
        row.command = Some(suggestion.command.clone());
        filled.push(suggestion.stage);
    }

    (rows, filled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::projects::Shell;

    fn row(stage: Stage, command: Option<&str>) -> ProjectCommand {
        ProjectCommand {
            project_id: 1,
            stage,
            command: command.map(str::to_owned),
            working_dir: ".".into(),
            shell: Shell::Sh,
            timeout_seconds: 600,
            readiness_url: None,
            readiness_timeout_seconds: None,
            env_json: "[]".into(),
            enabled: true,
        }
    }

    fn suggestion(stage: Stage, command: &str) -> SuggestedCommand {
        SuggestedCommand {
            stage,
            command: command.to_owned(),
            source: "package.json".into(),
        }
    }

    #[test]
    fn a_blank_stage_is_filled_from_the_manifest() {
        let existing = vec![row(Stage::Start, None), row(Stage::Build, None)];
        let suggestions = vec![
            suggestion(Stage::Start, "npm run dev"),
            suggestion(Stage::Build, "npm run build"),
        ];
        let (rows, filled) = merge(&existing, &suggestions);
        assert_eq!(filled, vec![Stage::Start, Stage::Build]);
        assert_eq!(
            rows.iter()
                .find(|r| r.stage == Stage::Start)
                .unwrap()
                .command,
            Some("npm run dev".to_owned()),
        );
    }

    /// The whole point of the one-directional rule: whatever the user typed
    /// survives every later detection pass.
    #[test]
    fn a_command_the_user_set_is_never_replaced() {
        let existing = vec![row(Stage::Start, Some("npm run dev -- --port 4100"))];
        let suggestions = vec![suggestion(Stage::Start, "npm run dev")];
        let (rows, filled) = merge(&existing, &suggestions);
        assert!(filled.is_empty(), "nothing was blank, so nothing changed");
        assert_eq!(
            rows[0].command,
            Some("npm run dev -- --port 4100".to_owned()),
        );
    }

    /// A row holding only whitespace is as unset as a NULL one, and would
    /// otherwise leave the project unrunnable with no way to notice.
    #[test]
    fn a_whitespace_command_counts_as_unset() {
        let existing = vec![row(Stage::Start, Some("   "))];
        let suggestions = vec![suggestion(Stage::Start, "npm run dev")];
        let (rows, filled) = merge(&existing, &suggestions);
        assert_eq!(filled, vec![Stage::Start]);
        assert_eq!(rows[0].command, Some("npm run dev".to_owned()));
    }

    #[test]
    fn the_other_command_fields_are_left_alone() {
        let mut existing = vec![row(Stage::Start, None)];
        existing[0].timeout_seconds = 42;
        existing[0].working_dir = "apps/web".into();
        let suggestions = vec![suggestion(Stage::Start, "npm run dev")];
        let (rows, _) = merge(&existing, &suggestions);
        assert_eq!(rows[0].timeout_seconds, 42);
        assert_eq!(rows[0].working_dir, "apps/web");
    }

    /// A stage the manifest says nothing about keeps its blank command rather
    /// than being invented.
    #[test]
    fn a_stage_without_a_suggestion_stays_blank() {
        let existing = vec![row(Stage::Start, None), row(Stage::Test, None)];
        let suggestions = vec![suggestion(Stage::Start, "npm run dev")];
        let (rows, filled) = merge(&existing, &suggestions);
        assert_eq!(filled, vec![Stage::Start]);
        assert_eq!(
            rows.iter()
                .find(|r| r.stage == Stage::Test)
                .unwrap()
                .command,
            None
        );
    }
}

/// The scenario this module exists for, against a real database and a real
/// folder: a project registered while its folder is empty, then scaffolded by
/// the agent, must come out with commands and an app URL saved.
#[cfg(test)]
mod scaffolded_project_tests {
    use super::*;
    use crate::store::projects::{NewProject, Shell};

    struct Fixture {
        db: Db,
        root: std::path::PathBuf,
        project: Project,
    }

    fn fixture(tag: &str) -> Fixture {
        let base = std::env::temp_dir().join(format!("devassist_setup_{tag}"));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("project");
        std::fs::create_dir_all(&root).unwrap();
        let db = Db::open(&base.join("store.sqlite")).expect("open store");
        let project = db
            .with_mut(|conn| {
                projects::insert(
                    conn,
                    &NewProject {
                        name: "scaffolded",
                        root_path: &root.to_string_lossy(),
                        is_git: false,
                    },
                    |_| 600,
                    Shell::Sh,
                )
            })
            .expect("insert project");
        Fixture { db, root, project }
    }

    fn reload(fx: &Fixture) -> Project {
        fx.db
            .with(|conn| projects::get(conn, fx.project.id))
            .unwrap()
            .unwrap()
    }

    fn start_command(fx: &Fixture) -> Option<String> {
        fx.db
            .with(|conn| projects::commands_for(conn, fx.project.id))
            .unwrap()
            .into_iter()
            .find(|c| c.stage == Stage::Start)
            .and_then(|c| c.command)
    }

    #[test]
    fn an_empty_project_is_set_up_once_the_agent_scaffolds_it() {
        let fx = fixture("scaffold");

        // Registered while empty: this is exactly why detection at import
        // time found nothing, and why it has to run again after an apply.
        assert!(detect_missing(&fx.db, &fx.project).unwrap().is_empty());
        assert_eq!(start_command(&fx), None);

        // The agent writes the project.
        std::fs::write(
            fx.root.join("package.json"),
            r#"{"scripts":{"dev":"vite","build":"tsc -b && vite build","test":"vitest"},
                "devDependencies":{"vite":"^5"}}"#,
        )
        .unwrap();

        let detected = detect_missing(&fx.db, &fx.project).unwrap();
        assert!(detected.stages.contains(&Stage::Start), "{detected:?}");
        assert!(detected.stages.contains(&Stage::Build), "{detected:?}");
        assert!(detected.stages.contains(&Stage::Test), "{detected:?}");
        assert_eq!(detected.app_url.as_deref(), Some("http://localhost:5173"));

        assert_eq!(start_command(&fx).as_deref(), Some("npm run dev"));
        assert_eq!(
            reload(&fx).app_url.as_deref(),
            Some("http://localhost:5173")
        );

        // A second apply finds nothing new, so this is free to run every time.
        assert!(detect_missing(&fx.db, &reload(&fx)).unwrap().is_empty());
    }

    /// The rule stated explicitly: once the user changes a command or the URL,
    /// the system works with their values and never guesses over them.
    #[test]
    fn what_the_user_changed_survives_later_applies() {
        let fx = fixture("user_edit");
        std::fs::write(
            fx.root.join("package.json"),
            r#"{"scripts":{"dev":"vite"},"devDependencies":{"vite":"^5"}}"#,
        )
        .unwrap();
        detect_missing(&fx.db, &fx.project).unwrap();

        // The user picks their own port, in the command and the URL.
        let mut commands = fx
            .db
            .with(|conn| projects::commands_for(conn, fx.project.id))
            .unwrap();
        for command in &mut commands {
            if command.stage == Stage::Start {
                command.command = Some("npm run dev -- --port 4100".to_owned());
            }
        }
        fx.db
            .with_mut(|conn| projects::upsert_commands(conn, fx.project.id, &commands))
            .unwrap();
        fx.db
            .with(|conn| {
                projects::update(
                    conn,
                    fx.project.id,
                    &fx.project.name,
                    Some("http://localhost:4100"),
                    &fx.project.instructions,
                    fx.project.discovery_enabled,
                )
            })
            .unwrap();

        assert!(
            detect_missing(&fx.db, &reload(&fx)).unwrap().is_empty(),
            "nothing was blank, so nothing may be rewritten",
        );
        assert_eq!(
            start_command(&fx).as_deref(),
            Some("npm run dev -- --port 4100"),
        );
        assert_eq!(
            reload(&fx).app_url.as_deref(),
            Some("http://localhost:4100")
        );
    }

    /// A stack with no manifest at all leaves everything blank rather than
    /// inventing a command that would fail when run.
    #[test]
    fn an_unrecognised_project_is_left_alone() {
        let fx = fixture("unknown");
        std::fs::write(fx.root.join("main.c"), "int main(void){return 0;}").unwrap();
        assert!(detect_missing(&fx.db, &fx.project).unwrap().is_empty());
        assert_eq!(start_command(&fx), None);
        assert_eq!(reload(&fx).app_url, None);
    }
}
