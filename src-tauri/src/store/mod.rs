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
    migrate(conn)
}

/// Apply every migration newer than the recorded `user_version`.
///
/// Each migration is written to be idempotent, so a partially applied version
/// re-runs safely.
fn migrate(conn: &Connection) -> Result<(), StoreError> {
    let current: u32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;

    for (version, sql) in MIGRATIONS {
        if *version > current {
            conn.execute_batch(sql)?;
            conn.pragma_update(None, "user_version", *version)?;
        }
    }
    Ok(())
}

pub fn schema_version(conn: &Connection) -> Result<u32, StoreError> {
    Ok(conn.query_row("PRAGMA user_version", [], |row| row.get(0))?)
}
