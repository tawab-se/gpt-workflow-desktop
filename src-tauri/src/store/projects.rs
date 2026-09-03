//! The project registry and its per-stage commands.
//!
//! AGENTS.md section 6, `projects` and `project_commands`. This module is the
//! only one that reads or writes those tables — section 4.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::StoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Build,
    Start,
    Test,
}

impl Stage {
    pub const ALL: [Stage; 3] = [Stage::Build, Stage::Start, Stage::Test];

    pub fn as_str(self) -> &'static str {
        match self {
            Stage::Build => "build",
            Stage::Start => "start",
            Stage::Test => "test",
        }
    }

    fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw {
            "build" => Ok(Stage::Build),
            "start" => Ok(Stage::Start),
            "test" => Ok(Stage::Test),
            _ => Err(StoreError::MalformedSetting {
                key: "project_commands.stage".to_owned(),
                value: raw.to_owned(),
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shell {
    Powershell,
    Cmd,
    Sh,
}

impl Shell {
    /// The shell a new project should use on this platform.
    ///
    /// `Cmd` on Windows because it starts in milliseconds where PowerShell
    /// takes hundreds, and a stage command is a single line that needs
    /// nothing PowerShell offers. `Sh` elsewhere.
    pub fn default_for_platform() -> Self {
        if cfg!(windows) {
            Shell::Cmd
        } else {
            Shell::Sh
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Shell::Powershell => "powershell",
            Shell::Cmd => "cmd",
            Shell::Sh => "sh",
        }
    }

    fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw {
            "powershell" => Ok(Shell::Powershell),
            "cmd" => Ok(Shell::Cmd),
            "sh" => Ok(Shell::Sh),
            _ => Err(StoreError::MalformedSetting {
                key: "project_commands.shell".to_owned(),
                value: raw.to_owned(),
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: i64,
    pub name: String,
    pub root_path: String,
    pub app_url: Option<String>,
    pub instructions: String,
    pub is_git: bool,
    pub discovery_enabled: bool,
    pub archived: bool,
    pub created_at: String,
    pub updated_at: String,
    pub last_opened_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCommand {
    pub project_id: i64,
    pub stage: Stage,
    pub command: Option<String>,
    pub working_dir: String,
    pub shell: Shell,
    pub timeout_seconds: i64,
    pub readiness_url: Option<String>,
    pub readiness_timeout_seconds: Option<i64>,
    pub env_json: String,
    pub enabled: bool,
}

/// Fields accepted from the frontend when creating a project. `is_git` is
/// computed by `projects::detect`, not supplied by the caller.
#[derive(Debug, Clone)]
pub struct NewProject<'a> {
    pub name: &'a str,
    pub root_path: &'a str,
    pub is_git: bool,
}

/// Non-archived projects, most recently opened first.
pub fn list(conn: &Connection) -> Result<Vec<Project>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, name, root_path, app_url, instructions, is_git, discovery_enabled,
                archived, created_at, updated_at, last_opened_at
         FROM projects
         WHERE archived = 0
         ORDER BY last_opened_at IS NULL, last_opened_at DESC, id DESC",
    )?;
    let rows = stmt.query_map([], map_project)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

pub fn list_archived(conn: &Connection) -> Result<Vec<Project>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, name, root_path, app_url, instructions, is_git, discovery_enabled,
                archived, created_at, updated_at, last_opened_at
         FROM projects WHERE archived = 1 ORDER BY id DESC",
    )?;
    let rows = stmt.query_map([], map_project)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<Project>, StoreError> {
    conn.query_row(
        "SELECT id, name, root_path, app_url, instructions, is_git, discovery_enabled,
                archived, created_at, updated_at, last_opened_at
         FROM projects WHERE id = ?1",
        params![id],
        map_project,
    )
    .optional()
    .map_err(Into::into)
}

pub fn get_by_root(conn: &Connection, root_path: &str) -> Result<Option<Project>, StoreError> {
    conn.query_row(
        "SELECT id, name, root_path, app_url, instructions, is_git, discovery_enabled,
                archived, created_at, updated_at, last_opened_at
         FROM projects WHERE root_path = ?1",
        params![root_path],
        map_project,
    )
    .optional()
    .map_err(Into::into)
}

pub fn restore(conn: &Connection, id: i64) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE projects SET archived = 0 WHERE id = ?1",
        params![id],
    )?;
    Ok(())
}

/// Insert a project and its three default command rows in one transaction.
///
/// `defaults` supplies the section-14 timeout for each stage (build 600,
/// start 120, test 600) — Phase 1 does not duplicate those constants here.
pub fn insert(
    conn: &mut Connection,
    new: &NewProject<'_>,
    default_timeout: impl Fn(Stage) -> i64,
    default_shell: Shell,
) -> Result<Project, StoreError> {
    let tx = conn.transaction()?;

    tx.execute(
        "INSERT INTO projects (name, root_path, is_git) VALUES (?1, ?2, ?3)",
        params![new.name, new.root_path, new.is_git as i64],
    )?;
    let id = tx.last_insert_rowid();

    for stage in Stage::ALL {
        tx.execute(
            "INSERT INTO project_commands
                (project_id, stage, command, working_dir, shell, timeout_seconds)
             VALUES (?1, ?2, NULL, '.', ?3, ?4)",
            params![
                id,
                stage.as_str(),
                default_shell.as_str(),
                default_timeout(stage),
            ],
        )?;
    }

    let project = tx.query_row(
        "SELECT id, name, root_path, app_url, instructions, is_git, discovery_enabled,
                    archived, created_at, updated_at, last_opened_at
             FROM projects WHERE id = ?1",
        params![id],
        map_project,
    )?;

    tx.commit()?;
    Ok(project)
}

/// Updates the editable fields of `projects`. `root_path` and `is_git` are set
/// only at registration and are not accepted here.
pub fn update(
    conn: &Connection,
    id: i64,
    name: &str,
    app_url: Option<&str>,
    instructions: &str,
    discovery_enabled: bool,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE projects
         SET name = ?2, app_url = ?3, instructions = ?4, discovery_enabled = ?5,
             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
         WHERE id = ?1",
        params![id, name, app_url, instructions, discovery_enabled as i64],
    )?;
    Ok(())
}

/// Section 7's Git consent given after registration (UX change U3).
pub fn set_is_git(conn: &Connection, id: i64, is_git: bool) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE projects
         SET is_git = ?2, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
         WHERE id = ?1",
        params![id, is_git as i64],
    )?;
    Ok(())
}

pub fn archive(conn: &Connection, id: i64) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE projects
         SET archived = 1, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
         WHERE id = ?1",
        params![id],
    )?;
    Ok(())
}

pub fn touch_last_opened(conn: &Connection, id: i64) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE projects
         SET last_opened_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
         WHERE id = ?1",
        params![id],
    )?;
    Ok(())
}

/// All three stage rows for a project, in `Stage::ALL` order.
pub fn commands_for(conn: &Connection, project_id: i64) -> Result<Vec<ProjectCommand>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT project_id, stage, command, working_dir, shell, timeout_seconds,
                readiness_url, readiness_timeout_seconds, env_json, enabled
         FROM project_commands WHERE project_id = ?1",
    )?;
    let rows = stmt.query_map(params![project_id], map_command)?;
    let mut commands = rows.collect::<Result<Vec<_>, _>>()?;
    commands.sort_by_key(|c| Stage::ALL.iter().position(|s| *s == c.stage));
    Ok(commands)
}

/// Replace all three stage rows in one transaction. The caller (IPC layer)
/// has already validated every field per AGENTS.md section 9's
/// canonicalisation rule and this phase's own working-directory /
/// readiness-URL / env-JSON / timeout checks.
pub fn upsert_commands(
    conn: &mut Connection,
    project_id: i64,
    commands: &[ProjectCommand],
) -> Result<(), StoreError> {
    let tx = conn.transaction()?;
    for cmd in commands {
        tx.execute(
            "INSERT INTO project_commands
                (project_id, stage, command, working_dir, shell, timeout_seconds,
                 readiness_url, readiness_timeout_seconds, env_json, enabled)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(project_id, stage) DO UPDATE SET
                command = excluded.command,
                working_dir = excluded.working_dir,
                shell = excluded.shell,
                timeout_seconds = excluded.timeout_seconds,
                readiness_url = excluded.readiness_url,
                readiness_timeout_seconds = excluded.readiness_timeout_seconds,
                env_json = excluded.env_json,
                enabled = excluded.enabled",
            params![
                project_id,
                cmd.stage.as_str(),
                cmd.command,
                cmd.working_dir,
                cmd.shell.as_str(),
                cmd.timeout_seconds,
                cmd.readiness_url,
                cmd.readiness_timeout_seconds,
                cmd.env_json,
                cmd.enabled as i64,
            ],
        )?;
    }
    tx.execute(
        "UPDATE projects SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id = ?1",
        params![project_id],
    )?;
    tx.commit()?;
    Ok(())
}

fn map_project(row: &rusqlite::Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        id: row.get(0)?,
        name: row.get(1)?,
        root_path: row.get(2)?,
        app_url: row.get(3)?,
        instructions: row.get(4)?,
        is_git: row.get::<_, i64>(5)? != 0,
        discovery_enabled: row.get::<_, i64>(6)? != 0,
        archived: row.get::<_, i64>(7)? != 0,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
        last_opened_at: row.get(10)?,
    })
}

fn map_command(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProjectCommand> {
    let stage_raw: String = row.get(1)?;
    let shell_raw: String = row.get(4)?;
    Ok(ProjectCommand {
        project_id: row.get(0)?,
        stage: Stage::parse(&stage_raw).map_err(|_| {
            rusqlite::Error::InvalidColumnType(1, "stage".into(), rusqlite::types::Type::Text)
        })?,
        command: row.get(2)?,
        working_dir: row.get(3)?,
        shell: Shell::parse(&shell_raw).map_err(|_| {
            rusqlite::Error::InvalidColumnType(4, "shell".into(), rusqlite::types::Type::Text)
        })?,
        timeout_seconds: row.get(5)?,
        readiness_url: row.get(6)?,
        readiness_timeout_seconds: row.get(7)?,
        env_json: row.get(8)?,
        enabled: row.get::<_, i64>(9)? != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seeded() -> rusqlite::Connection {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::store::migrate(&conn).unwrap();
        conn
    }

    /// Re-adding an archived folder has to bring the same project back, not
    /// create a second row for the same directory. Its conversations, runs and
    /// commands all hang off the original id.
    #[test]
    fn restoring_keeps_the_original_project_and_its_id() {
        let mut conn = seeded();
        let created = insert(
            &mut conn,
            &NewProject {
                name: "app",
                root_path: "/tmp/app",
                is_git: false,
            },
            |_| 600,
            Shell::default_for_platform(),
        )
        .unwrap();

        archive(&conn, created.id).unwrap();
        let archived = get_by_root(&conn, "/tmp/app").unwrap().unwrap();
        assert!(archived.archived, "archived first");
        assert_eq!(archived.id, created.id);

        restore(&conn, archived.id).unwrap();
        let back = get_by_root(&conn, "/tmp/app").unwrap().unwrap();
        assert!(!back.archived, "and restored");
        assert_eq!(back.id, created.id, "the same project, not a new one");
        assert_eq!(list(&conn).unwrap().len(), 1, "no duplicate row");
    }

    /// The commands a project was archived with survive, which is why
    /// restoring is the right answer rather than adding it afresh.
    #[test]
    fn a_restored_project_still_has_its_commands() {
        let mut conn = seeded();
        let created = insert(
            &mut conn,
            &NewProject {
                name: "app",
                root_path: "/tmp/app2",
                is_git: false,
            },
            |_| 600,
            Shell::default_for_platform(),
        )
        .unwrap();
        let mut commands = commands_for(&conn, created.id).unwrap();
        for command in &mut commands {
            if command.stage == Stage::Start {
                command.command = Some("npm run dev -- --port 4100".to_owned());
            }
        }
        upsert_commands(&mut conn, created.id, &commands).unwrap();

        archive(&conn, created.id).unwrap();
        restore(&conn, created.id).unwrap();

        let start = commands_for(&conn, created.id)
            .unwrap()
            .into_iter()
            .find(|c| c.stage == Stage::Start)
            .unwrap();
        assert_eq!(start.command.as_deref(), Some("npm run dev -- --port 4100"));
    }

    /// A stage command runs in front of every start, so the shell's own
    /// startup cost is on the critical path. `Powershell` was used on every
    /// platform, which added hundreds of milliseconds on Windows and named a
    /// shell that is often absent on Linux.
    #[test]
    fn a_new_project_gets_the_platform_quick_shell() {
        let shell = Shell::default_for_platform();
        if cfg!(windows) {
            assert_eq!(shell, Shell::Cmd);
        } else {
            assert_eq!(shell, Shell::Sh);
        }
        assert_ne!(shell, Shell::Powershell, "never the slow one by default");
    }
}
