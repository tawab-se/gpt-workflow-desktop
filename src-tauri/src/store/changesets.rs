//! Changesets and edits. AGENTS.md section 6, `changesets` and `edits`, plus
//! `run_id` (Phase 5 decision E6).
//!
//! A row here is the model's *proposal*; nothing in this module touches the
//! working tree. The status column is the Apply gate's ledger (section 10):
//! `proposed` → `applied` happens only through the Runner, and every other
//! transition is recorded here so the transcript can say what became of
//! each proposal after a restart.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::StoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangesetStatus {
    Proposed,
    Applied,
    Rejected,
    Superseded,
    Invalid,
    /// Applied, then undone by a revert to the run's checkpoint. Distinct from
    /// `rejected`: the user did approve this, and the edits were on disk.
    Reverted,
}

impl ChangesetStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ChangesetStatus::Proposed => "proposed",
            ChangesetStatus::Applied => "applied",
            ChangesetStatus::Rejected => "rejected",
            ChangesetStatus::Superseded => "superseded",
            ChangesetStatus::Invalid => "invalid",
            ChangesetStatus::Reverted => "reverted",
        }
    }

    fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw {
            "proposed" => Ok(ChangesetStatus::Proposed),
            "applied" => Ok(ChangesetStatus::Applied),
            "rejected" => Ok(ChangesetStatus::Rejected),
            "superseded" => Ok(ChangesetStatus::Superseded),
            "invalid" => Ok(ChangesetStatus::Invalid),
            "reverted" => Ok(ChangesetStatus::Reverted),
            _ => Err(malformed("changesets.status", raw)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    UserRequest,
    Repair,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Origin::UserRequest => "user_request",
            Origin::Repair => "repair",
        }
    }

    fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw {
            "user_request" => Ok(Origin::UserRequest),
            "repair" => Ok(Origin::Repair),
            _ => Err(malformed("changesets.origin", raw)),
        }
    }
}

/// The four section 9 operations. Shared with `changeset::schema`, whose
/// serde `Edit` enum is tagged by this same vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditOp {
    Create,
    Replace,
    Patch,
    Delete,
}

impl EditOp {
    pub fn as_str(self) -> &'static str {
        match self {
            EditOp::Create => "create",
            EditOp::Replace => "replace",
            EditOp::Patch => "patch",
            EditOp::Delete => "delete",
        }
    }

    fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw {
            "create" => Ok(EditOp::Create),
            "replace" => Ok(EditOp::Replace),
            "patch" => Ok(EditOp::Patch),
            "delete" => Ok(EditOp::Delete),
            _ => Err(malformed("edits.op", raw)),
        }
    }
}

/// Section 6's list plus `file_exists` (phase-3 decision C8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValidationStatus {
    Valid,
    AmbiguousMatch,
    NoMatch,
    PathEscape,
    FileMissing,
    FileExists,
}

impl ValidationStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ValidationStatus::Valid => "valid",
            ValidationStatus::AmbiguousMatch => "ambiguous_match",
            ValidationStatus::NoMatch => "no_match",
            ValidationStatus::PathEscape => "path_escape",
            ValidationStatus::FileMissing => "file_missing",
            ValidationStatus::FileExists => "file_exists",
        }
    }

    fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw {
            "valid" => Ok(ValidationStatus::Valid),
            "ambiguous_match" => Ok(ValidationStatus::AmbiguousMatch),
            "no_match" => Ok(ValidationStatus::NoMatch),
            "path_escape" => Ok(ValidationStatus::PathEscape),
            "file_missing" => Ok(ValidationStatus::FileMissing),
            "file_exists" => Ok(ValidationStatus::FileExists),
            _ => Err(malformed("edits.validation_status", raw)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Changeset {
    pub id: i64,
    pub conversation_id: i64,
    pub project_id: i64,
    pub status: ChangesetStatus,
    pub summary: String,
    pub origin: Origin,
    pub repair_attempt: i64,
    pub created_at: String,
    pub applied_at: Option<String>,
    /// The run a repair proposal belongs to (Phase 5 E6). `None` for the
    /// initial proposal, which the run points at instead.
    pub run_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditRow {
    pub id: i64,
    pub changeset_id: i64,
    pub path: String,
    pub op: EditOp,
    pub content: Option<String>,
    pub blocks_json: Option<String>,
    pub validation_status: ValidationStatus,
    pub order_index: i64,
}

/// What `create` needs per edit. `order_index` is the slice position.
#[derive(Debug, Clone)]
pub struct NewEdit {
    pub path: String,
    pub op: EditOp,
    pub content: Option<String>,
    pub blocks_json: Option<String>,
    pub validation_status: ValidationStatus,
}

pub struct NewChangeset<'a> {
    pub conversation_id: i64,
    pub project_id: i64,
    pub status: ChangesetStatus,
    pub summary: &'a str,
    pub origin: Origin,
    pub repair_attempt: i64,
    pub run_id: Option<i64>,
    pub edits: &'a [NewEdit],
}

const COLUMNS: &str = "id, conversation_id, project_id, status, summary, origin, repair_attempt,
                created_at, applied_at, run_id";

/// Inserts the changeset and all of its edits in one transaction, so a
/// half-recorded proposal can never exist.
pub fn create(conn: &mut Connection, new: NewChangeset<'_>) -> Result<Changeset, StoreError> {
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO changesets
            (conversation_id, project_id, status, summary, origin, repair_attempt, run_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            new.conversation_id,
            new.project_id,
            new.status.as_str(),
            new.summary,
            new.origin.as_str(),
            new.repair_attempt,
            new.run_id,
        ],
    )?;
    let id = tx.last_insert_rowid();

    for (index, edit) in new.edits.iter().enumerate() {
        tx.execute(
            "INSERT INTO edits
                (changeset_id, path, op, content, blocks_json, validation_status, order_index)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                id,
                edit.path,
                edit.op.as_str(),
                edit.content,
                edit.blocks_json,
                edit.validation_status.as_str(),
                index as i64,
            ],
        )?;
    }

    let changeset =
        get_in(&tx, id)?.ok_or(StoreError::Sqlite(rusqlite::Error::QueryReturnedNoRows))?;
    tx.commit()?;
    Ok(changeset)
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<Changeset>, StoreError> {
    get_in(conn, id)
}

fn get_in(conn: &Connection, id: i64) -> Result<Option<Changeset>, StoreError> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM changesets WHERE id = ?1"),
        params![id],
        map_changeset,
    )
    .optional()
    .map_err(Into::into)
}

/// Every repair proposal made during a run, oldest first (E6).
pub fn list_for_run(conn: &Connection, run_id: i64) -> Result<Vec<Changeset>, StoreError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM changesets WHERE run_id = ?1 ORDER BY id ASC"
    ))?;
    let rows = stmt.query_map(params![run_id], map_changeset)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

/// The repair proposal a paused run is waiting on (Phase 5 E10), if any.
pub fn pending_repair_for_run(
    conn: &Connection,
    run_id: i64,
) -> Result<Option<Changeset>, StoreError> {
    conn.query_row(
        &format!(
            "SELECT {COLUMNS} FROM changesets
             WHERE run_id = ?1 AND status = 'proposed' ORDER BY id DESC LIMIT 1"
        ),
        params![run_id],
        map_changeset,
    )
    .optional()
    .map_err(Into::into)
}

/// Edits in `order_index` order — the order section 9 says they apply in.
pub fn list_edits(conn: &Connection, changeset_id: i64) -> Result<Vec<EditRow>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, changeset_id, path, op, content, blocks_json, validation_status, order_index
         FROM edits WHERE changeset_id = ?1 ORDER BY order_index ASC",
    )?;
    let rows = stmt.query_map(params![changeset_id], map_edit)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

pub fn set_status(conn: &Connection, id: i64, status: ChangesetStatus) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE changesets SET status = ?2 WHERE id = ?1",
        params![id, status.as_str()],
    )?;
    Ok(())
}

/// `proposed` → `applied`, stamping `applied_at`. The Runner calls this
/// after the last byte is written and never before.
pub fn mark_applied(conn: &Connection, id: i64) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE changesets
         SET status = 'applied', applied_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
         WHERE id = ?1",
        params![id],
    )?;
    Ok(())
}

/// Section 10: "a new proposal in the same conversation marks any earlier
/// `proposed` changeset `superseded`." Returns how many were superseded.
pub fn supersede_proposed(conn: &Connection, conversation_id: i64) -> Result<usize, StoreError> {
    let n = conn.execute(
        "UPDATE changesets SET status = 'superseded'
         WHERE conversation_id = ?1 AND status = 'proposed'",
        params![conversation_id],
    )?;
    Ok(n)
}

/// Re-validation at apply time (section 9, "again immediately before
/// writing") rewrites each edit's status so the card can show why a
/// once-valid proposal no longer is.
pub fn set_edit_validation(
    conn: &Connection,
    edit_id: i64,
    status: ValidationStatus,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE edits SET validation_status = ?2 WHERE id = ?1",
        params![edit_id, status.as_str()],
    )?;
    Ok(())
}

fn map_changeset(row: &rusqlite::Row<'_>) -> rusqlite::Result<Changeset> {
    let status_raw: String = row.get(3)?;
    let origin_raw: String = row.get(5)?;
    Ok(Changeset {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        project_id: row.get(2)?,
        status: ChangesetStatus::parse(&status_raw).map_err(|_| column_error(3, "status"))?,
        summary: row.get(4)?,
        origin: Origin::parse(&origin_raw).map_err(|_| column_error(5, "origin"))?,
        repair_attempt: row.get(6)?,
        created_at: row.get(7)?,
        applied_at: row.get(8)?,
        run_id: row.get(9)?,
    })
}

fn map_edit(row: &rusqlite::Row<'_>) -> rusqlite::Result<EditRow> {
    let op_raw: String = row.get(3)?;
    let status_raw: String = row.get(6)?;
    Ok(EditRow {
        id: row.get(0)?,
        changeset_id: row.get(1)?,
        path: row.get(2)?,
        op: EditOp::parse(&op_raw).map_err(|_| column_error(3, "op"))?,
        content: row.get(4)?,
        blocks_json: row.get(5)?,
        validation_status: ValidationStatus::parse(&status_raw)
            .map_err(|_| column_error(6, "validation_status"))?,
        order_index: row.get(7)?,
    })
}

fn malformed(key: &str, value: &str) -> StoreError {
    StoreError::MalformedSetting {
        key: key.to_owned(),
        value: value.to_owned(),
    }
}

fn column_error(index: usize, name: &str) -> rusqlite::Error {
    rusqlite::Error::InvalidColumnType(index, name.into(), rusqlite::types::Type::Text)
}
