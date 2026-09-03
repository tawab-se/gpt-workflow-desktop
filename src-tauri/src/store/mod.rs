//! SQLite access. AGENTS.md section 4: the only module that talks to the database.
//!
//! The frontend issues no SQL. It calls typed IPC commands, which call this
//! module. Section 22's minimum-capability rule is what makes that mandatory
//! rather than stylistic.

pub mod agent_tools;
pub mod attachments;
pub mod changesets;
pub mod context;
pub mod conversations;
pub mod logs;
pub mod messages;
pub mod projects;
pub mod runs;
pub mod settings;
pub mod usage;

use std::path::Path;
use std::sync::Mutex;

use rusqlite::Connection;

/// Ordered schema versions. Phase 0 ships one; later phases append.
const MIGRATIONS: &[(u32, &str)] = &[
    (1, include_str!("../../migrations/0001_initial.sql")),
    (2, include_str!("../../migrations/0002_projects.sql")),
    (3, include_str!("../../migrations/0003_conversations.sql")),
    (
        4,
        include_str!("../../migrations/0004_context_selections.sql"),
    ),
    (5, include_str!("../../migrations/0005_changesets.sql")),
    (6, include_str!("../../migrations/0006_runs.sql")),
    (7, include_str!("../../migrations/0007_runs_reverted.sql")),
    (8, include_str!("../../migrations/0008_run_links.sql")),
    (9, include_str!("../../migrations/0009_symbol_map.sql")),
    (
        10,
        include_str!("../../migrations/0010_agentic_retrieval.sql"),
    ),
    (
        11,
        include_str!("../../migrations/0011_message_delivery_status.sql"),
    ),
    (
        12,
        include_str!("../../migrations/0012_message_attachments.sql"),
    ),
    (13, include_str!("../../migrations/0013_v2_agent_tools.sql")),
    (14, include_str!("../../migrations/0014_v4_agent_tools.sql")),
    (
        15,
        include_str!("../../migrations/0015_audit_terminal_proposal.sql"),
    ),
    (
        16,
        include_str!("../../migrations/0016_audit_verify_proposal.sql"),
    ),
    (
        17,
        include_str!("../../migrations/0017_audit_edit_tools.sql"),
    ),
    (
        18,
        include_str!("../../migrations/0018_audit_overview_tools.sql"),
    ),
    (
        19,
        include_str!("../../migrations/0019_usage_cache_writes.sql"),
    ),
    (
        20,
        include_str!("../../migrations/0020_changeset_reverted.sql"),
    ),
    (
        21,
        include_str!("../../migrations/0021_restore_changeset_run_id.sql"),
    ),
    (
        22,
        include_str!("../../migrations/0022_checkpoint_timeline.sql"),
    ),
];

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("the database lock was poisoned by a panic in another thread")]
    Poisoned,

    #[error("setting `{key}` holds `{value}`, which is not valid for its type")]
    MalformedSetting { key: String, value: String },
}

/// Owns the single connection. Held in Tauri managed state.
pub struct Db {
    conn: Mutex<Connection>,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let conn = Connection::open(path)?;
        prepare(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Run a unit of work against the connection.
    pub fn with<T, F>(&self, f: F) -> Result<T, StoreError>
    where
        F: FnOnce(&Connection) -> Result<T, StoreError>,
    {
        let guard = self.conn.lock().map_err(|_| StoreError::Poisoned)?;
        f(&guard)
    }

    /// Like `with`, but for callers that need `&mut Connection` — a
    /// multi-statement transaction started with `Connection::transaction`.
    pub fn with_mut<T, F>(&self, f: F) -> Result<T, StoreError>
    where
        F: FnOnce(&mut Connection) -> Result<T, StoreError>,
    {
        let mut guard = self.conn.lock().map_err(|_| StoreError::Poisoned)?;
        f(&mut guard)
    }
}

fn prepare(conn: &Connection) -> Result<(), StoreError> {
    // `journal_mode` returns the resulting mode, so it must be queried rather
    // than executed. An in-memory database answers "memory" and that is fine.
    let _mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    // A second copy of the app — a second launch, or one left running in a
    // terminal — writes to the same file. Without a busy timeout the loser of
    // any overlap gets `SQLITE_BUSY` immediately and the user sees a
    // persistence error for what is a five-millisecond wait.
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    migrate(conn)
}

/// Apply every migration newer than the recorded `user_version`.
///
/// Each migration runs inside its own transaction together with the
/// `user_version` bump, so a migration either happened and is recorded, or
/// neither. Migrations are still written to be idempotent — SQLite cannot roll
/// back every schema change on every version — but that is now the second line
/// of defence rather than the only one.
fn migrate(conn: &Connection) -> Result<(), StoreError> {
    let current: u32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;

    for (version, sql) in MIGRATIONS {
        if *version <= current {
            continue;
        }
        // Foreign keys go off *outside* the transaction, because
        // `PRAGMA foreign_keys` is a documented no-op inside one. Two
        // migrations rebuild a table by copying it, which is exactly the
        // recipe SQLite says to turn them off for; leaving them on would have
        // let the drop half of a rebuild cascade into rows the copy had not
        // been written back to yet.
        conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        let applied = conn.execute_batch(&format!(
            "BEGIN;\n{sql}\nPRAGMA user_version = {version};\nCOMMIT;"
        ));
        if applied.is_err() {
            // `execute_batch` stops at the failing statement and leaves the
            // transaction open; without this the connection stays inside it
            // for the rest of the process.
            let _ = conn.execute_batch("ROLLBACK;");
        }
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        applied?;
    }
    Ok(())
}

pub fn schema_version(conn: &Connection) -> Result<u32, StoreError> {
    Ok(conn.query_row("PRAGMA user_version", [], |row| row.get(0))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn migrated() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        conn
    }

    fn columns(conn: &Connection, table: &str) -> Vec<String> {
        let mut stmt = conn
            .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
            .unwrap();
        let rows = stmt.query_map([], |row| row.get::<_, String>(0)).unwrap();
        rows.map(Result::unwrap).collect()
    }

    /// 0020 rebuilt `changesets` from 0005's column list and dropped `run_id`,
    /// which 0008 had added. Every proposal then failed to insert. A rebuild
    /// must carry every column the table has grown, so this asserts the whole
    /// 0022 rebuilt `changesets` a second time, so the same guard applies: a
    /// rebuild that writes the column list from memory is how `run_id` was
    /// lost, and the cost was every proposal failing.
    #[test]
    fn the_timeline_columns_exist_on_edits() {
        let conn = migrated();
        let found = columns(&conn, "edits");
        for expected in ["pre_content", "resolved_content", "bodies_captured"] {
            assert!(
                found.iter().any(|name| name == expected),
                "edits.{expected} is missing; found {found:?}",
            );
        }
    }

    /// Every status a changeset can hold must survive the rebuilt CHECK, or the
    /// write that uses it fails at runtime rather than here.
    #[test]
    fn every_changeset_status_is_writable_after_the_rebuild() {
        let conn = migrated();
        conn.execute_batch(
            "INSERT INTO projects (id, name, root_path, is_git) VALUES (1, 'p', '/tmp/p', 0);
             INSERT INTO conversations (id, project_id, title) VALUES (1, 1, 'c');",
        )
        .unwrap();
        for status in [
            "proposed",
            "applied",
            "rejected",
            "superseded",
            "invalid",
            "reverted",
            "reapplied",
        ] {
            conn.execute(
                "INSERT INTO changesets (conversation_id, project_id, status, summary, origin)
                 VALUES (1, 1, ?1, 's', 'user_request')",
                [status],
            )
            .unwrap_or_else(|error| panic!("status {status} must be writable: {error}"));
        }
    }

    /// A project that already had applied changesets must open with a timeline,
    /// numbered in the order things were applied, rather than a blank one.
    #[test]
    fn existing_applied_changesets_are_numbered_by_the_migration() {
        let conn = Connection::open_in_memory().unwrap();
        // Stop one migration short, seed history, then apply 0022 over it.
        for (version, sql) in MIGRATIONS.iter().take_while(|(v, _)| *v < 22) {
            conn.execute_batch(sql)
                .unwrap_or_else(|e| panic!("migration {version}: {e}"));
        }
        conn.execute_batch(
            "INSERT INTO projects (id, name, root_path, is_git) VALUES (1, 'p', '/tmp/p', 0);
             INSERT INTO conversations (id, project_id, title) VALUES (1, 1, 'c');
             INSERT INTO changesets (id, conversation_id, project_id, status, summary, origin)
               VALUES (1, 1, 1, 'applied', 'first', 'user_request'),
                      (2, 1, 1, 'rejected', 'not this', 'user_request'),
                      (3, 1, 1, 'applied', 'second', 'user_request'),
                      (4, 1, 1, 'reverted', 'third', 'user_request');",
        )
        .unwrap();

        let (_, sql) = MIGRATIONS.iter().find(|(v, _)| *v == 22).unwrap();
        conn.execute_batch(sql).unwrap();

        let seq = |id: i64| -> Option<i64> {
            conn.query_row(
                "SELECT timeline_seq FROM changesets WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(seq(1), Some(1), "first applied is position 1");
        assert_eq!(seq(3), Some(2), "a rejected changeset takes no position");
        assert_eq!(
            seq(4),
            Some(3),
            "a reverted changeset keeps its position, or later rows renumber",
        );
        assert_eq!(seq(2), None, "never applied, so no position");
    }

    /// shape rather than only the column that was lost.
    #[test]
    fn the_changesets_table_keeps_every_column_it_has_grown() {
        let conn = migrated();
        let found = columns(&conn, "changesets");
        for expected in [
            "id",
            "conversation_id",
            "project_id",
            "status",
            "summary",
            "origin",
            "repair_attempt",
            "created_at",
            "applied_at",
            "run_id",
            "timeline_seq",
        ] {
            assert!(
                found.iter().any(|name| name == expected),
                "`{expected}` is missing; found {found:?}"
            );
        }
    }

    #[test]
    fn a_changeset_row_accepts_every_status_the_code_can_write() {
        let conn = migrated();
        conn.execute_batch(
            "INSERT INTO projects (id, name, root_path) VALUES (1, 'p', '/p');
             INSERT INTO conversations (id, project_id, title) VALUES (1, 1, 't');",
        )
        .unwrap();
        for status in [
            "proposed",
            "applied",
            "rejected",
            "superseded",
            "invalid",
            "reverted",
        ] {
            conn.execute(
                "INSERT INTO changesets (conversation_id, project_id, status, summary, origin, run_id)
                 VALUES (1, 1, ?1, 's', 'user_request', NULL)",
                [status],
            )
            .unwrap_or_else(|e| panic!("status `{status}` rejected: {e}"));
        }
    }
}
