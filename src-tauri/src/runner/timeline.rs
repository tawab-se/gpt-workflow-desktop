//! Walking a project's applied changes backward and forward.
//!
//! Reverting used to be one-shot: a run could return to its checkpoint once and
//! never come forward again. This module replaces that with a timeline the user
//! moves along — back to any position, forward one step at a time.
//!
//! Two rules, and the asymmetry between them is deliberate:
//!
//! - **Revert may jump.** Returning to position 3 from 20 undoes 4 through 20
//!   in one move, newest first, because each edit's `pre_content` is the body
//!   the file held before that edit — so undoing them in reverse order walks
//!   the file back through exactly the states it passed through.
//!
//! - **Re-apply may only take the next position.** This is what makes the
//!   feature safe rather than merely possible. An edit's stored body is the
//!   body it produced *on the tree it was applied to*; replaying position 8
//!   onto a tree missing 4 through 7 would write a file that never existed.
//!   Requiring the next position means every replay happens against the same
//!   tree the edit originally saw.
//!
//! Neither direction touches Git. Both bodies are stored per edit, so a folder
//! of loose HTML files walks the timeline exactly as a repository does — and a
//! Git project's history is left alone rather than being reset, which is what
//! used to make coming forward impossible.

use std::path::Path;

use crate::changeset::paths;
use crate::store::changesets::{self as cs_store, ChangesetStatus, EditOp, EditRow};
use crate::store::{Db, StoreError};

#[derive(Debug, thiserror::Error)]
pub enum TimelineError {
    #[error("that change is not on this project's timeline")]
    NotOnTimeline,

    #[error("re-apply the changes in order: {expected} is next, not {requested}")]
    OutOfOrder { expected: i64, requested: i64 },

    #[error("there is nothing further to re-apply")]
    NothingToReapply,

    #[error(
        "this change was applied before the app recorded file contents, so it can be undone \
         but not re-applied"
    )]
    BodiesNotCaptured,

    #[error(
        "`{path}` has changed since this was applied, so moving the timeline would \
         overwrite that edit"
    )]
    Drifted { path: String },

    #[error("{0}")]
    Path(String),

    #[error("could not write `{path}`: {source}")]
    Write {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error(transparent)]
    Store(#[from] StoreError),
}

/// One position on the timeline, for the interface to render.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineEntry {
    pub changeset_id: i64,
    pub position: i64,
    pub summary: String,
    pub applied_at: Option<String>,
    /// True while this change is part of the project's current state.
    pub active: bool,
    /// True when this is the one change the user may re-apply next.
    pub can_reapply: bool,
    /// True when this change can be undone, returning to the position before
    /// it. Requires this change's recorded bodies and every later one's.
    pub can_undo_this: bool,
    /// True when this change can be kept while everything after it is undone.
    /// False on the newest position, which has nothing after it.
    pub can_revert_to: bool,
    /// Why re-apply is unavailable, when it is unavailable for a reason worth
    /// saying — an old change with no recorded bodies, rather than simply not
    /// being next in line.
    pub blocked_reason: Option<String>,
}

/// The project's timeline, newest position last.
pub fn timeline(db: &Db, project_id: i64) -> Result<Vec<TimelineEntry>, TimelineError> {
    let changesets = db.with(|conn| cs_store::timeline_for_project(conn, project_id))?;

    // The next position to come forward to is the lowest reverted one: re-apply
    // is sequential, so nothing above it is reachable yet.
    let next = changesets
        .iter()
        .filter(|c| c.status == ChangesetStatus::Reverted)
        .filter_map(|c| c.timeline_seq)
        .min();

    // Which changesets have the bodies a move needs. Read once: both directions
    // depend on it, and reverting depends on the changesets *after* the target
    // rather than the target itself.
    let mut replayable_at = std::collections::HashMap::new();
    for changeset in &changesets {
        let edits = db.with(|conn| cs_store::list_edits(conn, changeset.id))?;
        replayable_at.insert(changeset.id, edits.iter().all(|edit| edit.bodies_captured));
    }

    let mut entries = Vec::with_capacity(changesets.len());
    for changeset in &changesets {
        let Some(position) = changeset.timeline_seq else {
            continue;
        };
        let active = matches!(
            changeset.status,
            ChangesetStatus::Applied | ChangesetStatus::Reapplied
        );
        let replayable = replayable_at.get(&changeset.id).copied().unwrap_or(false);

        entries.push(TimelineEntry {
            changeset_id: changeset.id,
            position,
            summary: changeset.summary.clone(),
            applied_at: changeset.applied_at.clone(),
            active,
            can_reapply: !active && next == Some(position) && replayable,
            // Two different questions, kept apart because conflating them
            // produced a button that could not work:
            //
            // `can_undo_this` — undoing this change and everything after it,
            //   landing on the position before. Needs this changeset's bodies
            //   and every later one's.
            // `can_revert_to` — keeping this change and undoing only what came
            //   after. Needs the later ones' bodies, not this one's, and means
            //   nothing on the newest position because nothing follows it.
            can_undo_this: active
                && changesets
                    .iter()
                    .filter(|other| other.timeline_seq >= Some(position) && is_active(other))
                    .all(|other| replayable_at.get(&other.id).copied().unwrap_or(false)),
            can_revert_to: active
                && changesets
                    .iter()
                    .any(|other| other.timeline_seq > Some(position) && is_active(other))
                && changesets
                    .iter()
                    .filter(|other| other.timeline_seq > Some(position) && is_active(other))
                    .all(|other| replayable_at.get(&other.id).copied().unwrap_or(false)),
            blocked_reason: (!active && next == Some(position) && !replayable).then(|| {
                "This change was applied before the app recorded file contents, so it \
                 cannot be re-applied automatically. Ask for the change again instead."
                    .to_owned()
            }),
        });
    }
    Ok(entries)
}

fn is_active(changeset: &cs_store::Changeset) -> bool {
    matches!(
        changeset.status,
        ChangesetStatus::Applied | ChangesetStatus::Reapplied
    )
}

/// Undo every active change after `position`, newest first.
///
/// Newest first matters: two changes to one file must be undone in the reverse
/// of the order they were made, or the older edit's `pre_content` would be
/// written first and then overwritten by the newer one's, leaving the file in a
/// state it never held.
pub fn revert_to(
    db: &Db,
    root: &Path,
    project_id: i64,
    position: i64,
) -> Result<Vec<String>, TimelineError> {
    let changesets = db.with(|conn| cs_store::timeline_for_project(conn, project_id))?;

    // Position 0 is "before anything was applied", which is a real place to
    // return to — otherwise the first change could never be undone. It holds no
    // changeset of its own, so it is checked separately from the rest.
    if position != 0
        && !changesets
            .iter()
            .any(|c| c.timeline_seq == Some(position) && is_active(c))
    {
        return Err(TimelineError::NotOnTimeline);
    }

    let mut undo: Vec<_> = changesets
        .iter()
        .filter(|c| c.timeline_seq > Some(position) && is_active(c))
        .collect();
    undo.sort_by_key(|c| std::cmp::Reverse(c.timeline_seq));

    let mut touched = Vec::new();
    for changeset in undo {
        let edits = db.with(|conn| cs_store::list_edits(conn, changeset.id))?;
        // Within one changeset, later edits also have to come off first, for
        // the same reason.
        for edit in edits.iter().rev() {
            if !edit.bodies_captured {
                // Nothing recorded to restore. Refusing the whole move is
                // safer than half-undoing it and leaving the project in a
                // state no position describes.
                return Err(TimelineError::BodiesNotCaptured);
            }
            restore(root, edit, edit.pre_content.as_deref())?;
            touched.push(edit.path.clone());
        }
        db.with(|conn| cs_store::mark_reverted(conn, changeset.id))?;
    }
    Ok(touched)
}

/// Re-apply the next reverted position, and only that one.
pub fn reapply_next(
    db: &Db,
    root: &Path,
    project_id: i64,
    changeset_id: i64,
) -> Result<Vec<String>, TimelineError> {
    let changesets = db.with(|conn| cs_store::timeline_for_project(conn, project_id))?;

    let expected = changesets
        .iter()
        .filter(|c| c.status == ChangesetStatus::Reverted)
        .filter_map(|c| c.timeline_seq)
        .min()
        .ok_or(TimelineError::NothingToReapply)?;

    let target = changesets
        .iter()
        .find(|c| c.id == changeset_id)
        .ok_or(TimelineError::NotOnTimeline)?;
    let requested = target.timeline_seq.ok_or(TimelineError::NotOnTimeline)?;

    if requested != expected {
        return Err(TimelineError::OutOfOrder {
            expected,
            requested,
        });
    }

    let edits = db.with(|conn| cs_store::list_edits(conn, target.id))?;
    if edits.iter().any(|edit| !edit.bodies_captured) {
        return Err(TimelineError::BodiesNotCaptured);
    }

    // Check every file before writing any, so a drift on the last edit does not
    // leave the first few already written.
    for edit in &edits {
        guard_against_drift(root, edit, edit.pre_content.as_deref())?;
    }

    let mut touched = Vec::new();
    for edit in &edits {
        restore(root, edit, edit.resolved_content.as_deref())?;
        touched.push(edit.path.clone());
    }
    db.with(|conn| cs_store::mark_reapplied(conn, target.id))?;
    Ok(touched)
}

/// Whether the file still holds what the timeline expects it to.
///
/// Applying revalidates against disk and refuses on a mismatch; reverting used
/// to overwrite whatever was there, so a file the user had edited by hand was
/// silently discarded with only a dialog's warning. Moving the timeline is the
/// same kind of write and gets the same check.
fn guard_against_drift(
    root: &Path,
    edit: &EditRow,
    expected: Option<&str>,
) -> Result<(), TimelineError> {
    let resolved =
        paths::resolve(root, &edit.path).map_err(|e| TimelineError::Path(e.to_string()))?;
    let on_disk = std::fs::read_to_string(&resolved.absolute).ok();
    if on_disk.as_deref() == expected {
        return Ok(());
    }
    Err(TimelineError::Drifted {
        path: edit.path.clone(),
    })
}

/// Put `body` on disk at the edit's path, or remove the file when it is `None`.
///
/// `None` is a real state, not a missing value: a create's `pre_content` is
/// absent because the file did not exist, and a delete's `resolved_content` is
/// absent for the same reason. Writing an empty file in either case would leave
/// something the project never had.
fn restore(root: &Path, edit: &EditRow, body: Option<&str>) -> Result<(), TimelineError> {
    let resolved =
        paths::resolve(root, &edit.path).map_err(|e| TimelineError::Path(e.to_string()))?;
    let path = &resolved.absolute;

    match body {
        Some(text) => {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|source| TimelineError::Write {
                    path: edit.path.clone(),
                    source,
                })?;
            }
            std::fs::write(path, text).map_err(|source| TimelineError::Write {
                path: edit.path.clone(),
                source,
            })
        }
        None => match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            // Already absent is the state we wanted.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(TimelineError::Write {
                path: edit.path.clone(),
                source,
            }),
        },
    }
}

/// Whether an edit's op means the file should exist afterwards. Kept for the
/// interface, which shows a different word for a deletion.
pub fn ends_present(op: EditOp) -> bool {
    !matches!(op, EditOp::Delete)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::changesets::{NewChangeset, NewEdit, Origin, ValidationStatus};

    struct Fixture {
        db: Db,
        root: std::path::PathBuf,
        project_id: i64,
        conversation_id: i64,
    }

    fn fixture(tag: &str) -> Fixture {
        let base = std::env::temp_dir().join(format!("devassist_timeline_{tag}"));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("project");
        std::fs::create_dir_all(&root).unwrap();
        let db = Db::open(&base.join("store.sqlite")).expect("open store");
        db.with(|conn| {
            conn.execute_batch(&format!(
                "INSERT INTO projects (id, name, root_path, is_git)
                   VALUES (1, 'p', '{}', 0);
                 INSERT INTO conversations (id, project_id, title) VALUES (1, 1, 'c');",
                root.to_string_lossy(),
            ))
            .unwrap();
            Ok(())
        })
        .unwrap();
        Fixture {
            db,
            root,
            project_id: 1,
            conversation_id: 1,
        }
    }

    /// One applied changeset that rewrites `page.html`, recording both bodies
    /// the way `apply_validated` now does.
    fn apply_change(fx: &Fixture, summary: &str, before: &str, after: &str) -> i64 {
        std::fs::write(fx.root.join("page.html"), after).unwrap();
        let id = fx
            .db
            .with_mut(|conn| {
                cs_store::create(
                    conn,
                    NewChangeset {
                        conversation_id: fx.conversation_id,
                        project_id: fx.project_id,
                        status: ChangesetStatus::Proposed,
                        summary,
                        origin: Origin::UserRequest,
                        repair_attempt: 0,
                        run_id: None,
                        edits: &[NewEdit {
                            path: "page.html".into(),
                            op: EditOp::Replace,
                            content: Some(after.to_owned()),
                            blocks_json: None,
                            validation_status: ValidationStatus::Valid,
                            pre_content: Some(before.to_owned()),
                            resolved_content: Some(after.to_owned()),
                            bodies_captured: true,
                        }],
                    },
                )
                .map(|changeset| changeset.id)
            })
            .unwrap();
        fx.db.with(|conn| cs_store::mark_applied(conn, id)).unwrap();
        id
    }

    fn body(fx: &Fixture) -> String {
        std::fs::read_to_string(fx.root.join("page.html")).unwrap_or_default()
    }

    /// The scenario as described: twenty changes, back to the third, then
    /// forward one at a time.
    #[test]
    fn twenty_changes_revert_to_the_third_then_walk_forward() {
        let fx = fixture("twenty");
        std::fs::write(fx.root.join("page.html"), "v0").unwrap();
        let mut ids = Vec::new();
        for n in 1..=20 {
            ids.push(apply_change(
                &fx,
                &format!("change {n}"),
                &format!("v{}", n - 1),
                &format!("v{n}"),
            ));
        }
        assert_eq!(body(&fx), "v20");

        // Back to position 3: the file holds what change 3 produced.
        revert_to(&fx.db, &fx.root, fx.project_id, 3).unwrap();
        assert_eq!(body(&fx), "v3");

        // Only position 4 may come forward.
        let entries = timeline(&fx.db, fx.project_id).unwrap();
        let reappliable: Vec<i64> = entries
            .iter()
            .filter(|e| e.can_reapply)
            .map(|e| e.position)
            .collect();
        assert_eq!(reappliable, vec![4], "one step at a time: {entries:#?}");

        // Walking forward restores each state in turn.
        for n in 4..=20 {
            reapply_next(&fx.db, &fx.root, fx.project_id, ids[n - 1]).unwrap();
            assert_eq!(body(&fx), format!("v{n}"), "after re-applying {n}");
        }
    }

    /// The rule the user asked for, stated as a test: skipping ahead is
    /// refused rather than writing a state the project never held.
    #[test]
    fn reapplying_out_of_order_is_refused() {
        let fx = fixture("order");
        std::fs::write(fx.root.join("page.html"), "v0").unwrap();
        let ids: Vec<i64> = (1..=5)
            .map(|n| {
                apply_change(
                    &fx,
                    &format!("change {n}"),
                    &format!("v{}", n - 1),
                    &format!("v{n}"),
                )
            })
            .collect();

        revert_to(&fx.db, &fx.root, fx.project_id, 2).unwrap();
        assert_eq!(body(&fx), "v2");

        // Position 5 is on the timeline but not next.
        let error = reapply_next(&fx.db, &fx.root, fx.project_id, ids[4]).unwrap_err();
        assert!(
            matches!(
                error,
                TimelineError::OutOfOrder {
                    expected: 3,
                    requested: 5
                }
            ),
            "got {error:?}",
        );
        assert_eq!(body(&fx), "v2", "a refused re-apply writes nothing");
    }

    /// Reverting to the position the project is already at is a no-op, not an
    /// error, and must not corrupt the file.
    #[test]
    fn reverting_to_the_current_position_changes_nothing() {
        let fx = fixture("noop");
        std::fs::write(fx.root.join("page.html"), "v0").unwrap();
        apply_change(&fx, "one", "v0", "v1");
        revert_to(&fx.db, &fx.root, fx.project_id, 1).unwrap();
        assert_eq!(body(&fx), "v1");
    }

    /// New work after a revert discards the abandoned tail, so those positions
    /// stop being offered — the behaviour every editor's undo history has.
    #[test]
    fn applying_after_a_revert_discards_what_came_after() {
        let fx = fixture("truncate");
        std::fs::write(fx.root.join("page.html"), "v0").unwrap();
        for n in 1..=5 {
            apply_change(
                &fx,
                &format!("change {n}"),
                &format!("v{}", n - 1),
                &format!("v{n}"),
            );
        }
        revert_to(&fx.db, &fx.root, fx.project_id, 2).unwrap();

        // Something new, from position 2.
        apply_change(&fx, "different", "v2", "different");

        let entries = timeline(&fx.db, fx.project_id).unwrap();
        assert_eq!(entries.len(), 3, "two kept plus the new one: {entries:#?}");
        assert_eq!(entries.last().unwrap().summary, "different");
        assert!(
            entries.iter().all(|e| !e.can_reapply),
            "the discarded tail is no longer offered: {entries:#?}",
        );
    }

    /// The first change must be undoable too, which means position 0 — before
    /// anything was applied — has to be a place the timeline can return to.
    #[test]
    fn the_first_change_can_be_undone() {
        let fx = fixture("first");
        std::fs::write(fx.root.join("page.html"), "original").unwrap();
        let id = apply_change(&fx, "the only change", "original", "changed");
        assert_eq!(body(&fx), "changed");

        let entries = timeline(&fx.db, fx.project_id).unwrap();
        let only = &entries[0];
        assert!(only.can_undo_this, "the first change is undoable");
        assert!(
            !only.can_revert_to,
            "nothing follows it, so reverting to it would do nothing",
        );

        revert_to(&fx.db, &fx.root, fx.project_id, 0).unwrap();
        assert_eq!(body(&fx), "original", "back to before anything was applied");

        // And it comes forward again.
        reapply_next(&fx.db, &fx.root, fx.project_id, id).unwrap();
        assert_eq!(body(&fx), "changed");
    }

    /// History applied before bodies were recorded must not offer a revert
    /// button that is guaranteed to fail. Reverting to position 1 needs
    /// position 2's bodies, not position 1's.
    #[test]
    fn a_revert_needing_unrecorded_bodies_is_not_offered() {
        let fx = fixture("legacy");
        std::fs::write(fx.root.join("page.html"), "v0").unwrap();
        apply_change(&fx, "recorded", "v0", "v1");
        let second = apply_change(&fx, "also recorded", "v1", "v2");

        // Simulate a pre-migration row: applied, but with no bodies kept.
        fx.db
            .with(|conn| {
                conn.execute(
                    "UPDATE edits SET pre_content = NULL, resolved_content = NULL,
                     bodies_captured = 0 WHERE changeset_id = ?1",
                    [second],
                )?;
                Ok(())
            })
            .unwrap();

        let entries = timeline(&fx.db, fx.project_id).unwrap();
        let first = entries.iter().find(|e| e.position == 1).unwrap();
        assert!(
            !first.can_revert_to,
            "undoing position 2 needs its bodies: {entries:#?}",
        );
    }

    /// Bodies for a change that can never be re-applied are released, while
    /// the ones still reachable are kept — otherwise the pruning would take
    /// away the timeline it exists to support.
    #[test]
    fn pruning_clears_only_what_left_the_timeline() {
        let fx = fixture("prune");
        std::fs::write(fx.root.join("page.html"), "v0").unwrap();
        for n in 1..=3 {
            apply_change(
                &fx,
                &format!("change {n}"),
                &format!("v{}", n - 1),
                &format!("v{n}"),
            );
        }
        revert_to(&fx.db, &fx.root, fx.project_id, 1).unwrap();
        // New work from position 1 drops 2 and 3 off the timeline.
        apply_change(&fx, "different", "v1", "different");

        let cleared = fx.db.with(cs_store::prune_unreachable_bodies).unwrap();
        assert_eq!(cleared, 2, "the two discarded changes lose their bodies");

        // What is still on the timeline keeps its bodies, so it stays walkable.
        let entries = timeline(&fx.db, fx.project_id).unwrap();
        for entry in &entries {
            let edits = fx
                .db
                .with(|conn| cs_store::list_edits(conn, entry.changeset_id))
                .unwrap();
            assert!(
                edits.iter().all(|edit| edit.bodies_captured),
                "position {} must stay replayable",
                entry.position,
            );
        }
    }

    /// A file edited by hand since it was applied must not be silently
    /// overwritten by a timeline move.
    #[test]
    fn a_hand_edited_file_blocks_the_move_rather_than_being_overwritten() {
        let fx = fixture("drift");
        std::fs::write(fx.root.join("page.html"), "v0").unwrap();
        let ids: Vec<i64> = (1..=2)
            .map(|n| {
                apply_change(
                    &fx,
                    &format!("change {n}"),
                    &format!("v{}", n - 1),
                    &format!("v{n}"),
                )
            })
            .collect();

        revert_to(&fx.db, &fx.root, fx.project_id, 1).unwrap();
        std::fs::write(fx.root.join("page.html"), "my own work").unwrap();

        let error = reapply_next(&fx.db, &fx.root, fx.project_id, ids[1]).unwrap_err();
        assert!(
            matches!(error, TimelineError::Drifted { .. }),
            "got {error:?}"
        );
        assert_eq!(body(&fx), "my own work", "the hand edit survives");
    }

    /// A created file is removed again when its change is undone, rather than
    /// being left as an empty file.
    #[test]
    fn undoing_a_create_removes_the_file() {
        let fx = fixture("create");
        let id = fx
            .db
            .with_mut(|conn| {
                cs_store::create(
                    conn,
                    NewChangeset {
                        conversation_id: fx.conversation_id,
                        project_id: fx.project_id,
                        status: ChangesetStatus::Proposed,
                        summary: "add a file",
                        origin: Origin::UserRequest,
                        repair_attempt: 0,
                        run_id: None,
                        edits: &[NewEdit {
                            path: "new.html".into(),
                            op: EditOp::Create,
                            content: Some("hello".into()),
                            blocks_json: None,
                            validation_status: ValidationStatus::Valid,
                            pre_content: None,
                            resolved_content: Some("hello".into()),
                            bodies_captured: true,
                        }],
                    },
                )
                .map(|changeset| changeset.id)
            })
            .unwrap();
        std::fs::write(fx.root.join("new.html"), "hello").unwrap();
        fx.db.with(|conn| cs_store::mark_applied(conn, id)).unwrap();
        apply_change(&fx, "then something else", "", "v1");

        revert_to(&fx.db, &fx.root, fx.project_id, 1).unwrap();
        assert!(
            fx.root.join("new.html").is_file(),
            "position 1 is the create"
        );

        // Position 0 is before anything was applied, so the created file goes
        // away rather than being left behind empty.
        revert_to(&fx.db, &fx.root, fx.project_id, 0).unwrap();
        assert!(
            !fx.root.join("new.html").exists(),
            "undoing a create removes the file",
        );
    }
}
