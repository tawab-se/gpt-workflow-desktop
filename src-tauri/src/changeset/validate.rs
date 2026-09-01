//! Validation against the working tree. AGENTS.md section 9's rules, run
//! before the diff is shown and again immediately before writing.
//!
//! Edits are validated in order against an in-memory overlay of the tree,
//! so a second edit to the same file sees the first one's result — the same
//! order `apply` writes in. The outcome carries the computed new text, so
//! `diff` and `apply` never recompute a patch differently from what was
//! validated.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::paths::{self, PathEscape};
use super::schema::{Changeset, Edit, PatchBlock};
use crate::store::changesets::ValidationStatus;

#[derive(Debug, Clone)]
pub struct EditOutcome {
    pub edit: Edit,
    /// Normalised project-relative path, or the model's raw string when the
    /// path was rejected.
    pub relative: String,
    /// Where on disk the edit resolves; `None` when the path was rejected.
    pub absolute: Option<PathBuf>,
    pub status: ValidationStatus,
    /// Human-readable failure, in the words sent back to the model.
    pub reason: Option<String>,
    /// Current on-disk text (empty for a `create` or a missing file).
    pub old_text: String,
    /// Text after the edit — `None` for `delete` or an invalid edit.
    pub new_text: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Validation {
    pub edits: Vec<EditOutcome>,
    pub all_valid: bool,
    /// Every failure, one line each, for the reformat request and the card.
    pub reasons: Vec<String>,
}

/// `None` in the overlay means "does not exist" (deleted, or never did).
type Overlay = HashMap<String, Option<String>>;

/// Where a file's current text comes from: `(relative, absolute)` →
/// content, or `None` when it does not exist. The working tree for a
/// proposal; a checkpoint for an applied changeset's Diff tab.
pub type TextSource<'a> = &'a dyn Fn(&str, &Path) -> Option<String>;

/// Validation against the working tree — the section 9 default.
pub fn validate(root: &Path, changeset: &Changeset) -> Validation {
    validate_with(root, changeset, &disk_text)
}

pub fn validate_with(root: &Path, changeset: &Changeset, source: TextSource<'_>) -> Validation {
    let mut outcomes = Vec::with_capacity(changeset.edits.len());
    let mut reasons = Vec::new();
    let mut overlay: Overlay = HashMap::new();

    if changeset.edits.is_empty() {
        reasons.push("the changeset contains no edits".to_owned());
    }

    for edit in &changeset.edits {
        let outcome = validate_one(root, edit, &mut overlay, source);
        if let Some(reason) = &outcome.reason {
            reasons.push(reason.clone());
        }
        outcomes.push(outcome);
    }

    let all_valid =
        !changeset.edits.is_empty() && outcomes.iter().all(|o| o.status == ValidationStatus::Valid);

    Validation {
        edits: outcomes,
        all_valid,
        reasons,
    }
}

fn validate_one(
    root: &Path,
    edit: &Edit,
    overlay: &mut Overlay,
    source: TextSource<'_>,
) -> EditOutcome {
    let resolved = match paths::resolve(root, edit.path()) {
        Ok(r) => r,
        Err(escape) => return rejected(edit, escape),
    };

    // Section 15's secret denylist, on the write side.
    //
    // It was already enforced on every read, so the model cannot see `.env`
    // or a private key — but nothing stopped it proposing to overwrite or
    // delete one, and a reviewer who knows secrets are unreadable reasonably
    // assumes they are unwritable. Enforced here rather than in the tools so
    // every path that builds an edit inherits it, including a changeset
    // restored from the database.
    if crate::context::denylist::is_denylisted(&resolved.relative) {
        return denylisted(edit, &resolved.relative);
    }

    let current = current_text(&resolved.relative, &resolved.absolute, overlay, source);
    let exists = current.is_some();
    let old_text = current.clone().unwrap_or_default();

    let (status, reason, new_text) = match edit {
        Edit::Create { content, .. } => {
            if exists {
                fail(
                    ValidationStatus::FileExists,
                    format!(
                        "{}: cannot create — the file already exists",
                        resolved.relative
                    ),
                )
            } else {
                (ValidationStatus::Valid, None, Some(content.clone()))
            }
        }
        Edit::Replace { content, .. } => {
            if exists {
                (ValidationStatus::Valid, None, Some(content.clone()))
            } else {
                missing(&resolved.relative, "replace")
            }
        }
        Edit::Delete { .. } => {
            if exists {
                (ValidationStatus::Valid, None, None)
            } else {
                missing(&resolved.relative, "delete")
            }
        }
        Edit::Patch { blocks, .. } => match current {
            None => missing(&resolved.relative, "patch"),
            Some(text) => apply_blocks(&resolved.relative, &text, blocks),
        },
    };

    // Feed the overlay so a later edit to the same path sees this result.
    let next = match (status, edit) {
        (ValidationStatus::Valid, Edit::Delete { .. }) => Some(None),
        (ValidationStatus::Valid, _) => Some(new_text.clone()),
        _ => None,
    };
    if let Some(value) = next {
        overlay.insert(resolved.relative.clone(), value);
    }

    EditOutcome {
        edit: edit.clone(),
        relative: resolved.relative,
        absolute: Some(resolved.absolute),
        status,
        reason,
        old_text,
        new_text,
    }
}

/// How many matches to describe before the list stops being useful.
const MAX_REPORTED_SITES: usize = 4;

/// Where each occurrence of an ambiguous search sits, as `line N: <text>`.
///
/// A bare "matched 2 times" tells the model the patch failed but not how to
/// fix it; a weaker model then retries the same ambiguous search until the
/// turn runs out. Naming the lines makes the difference between them visible,
/// which is exactly what the search has to capture to become unique.
fn match_sites(text: &str, search: &str) -> String {
    let first_line = search.lines().next().unwrap_or(search).trim();
    let mut out = String::new();
    let mut shown = 0;
    for (index, line) in text.lines().enumerate() {
        if !line.contains(first_line) {
            continue;
        }
        if shown == MAX_REPORTED_SITES {
            out.push_str("\n  …");
            break;
        }
        out.push_str(&format!("\n  line {}: {}", index + 1, excerpt_line(line)));
        shown += 1;
    }
    out
}

/// A search that matched nothing is usually right about the text and wrong
/// about the whitespace, so the closest line is worth naming: it shows the
/// model what the file actually contains where it expected its search.
fn near_miss_hint(text: &str, search: &str) -> String {
    let needle = search.lines().next().unwrap_or(search).trim();
    if needle.is_empty() {
        return String::new();
    }
    for (index, line) in text.lines().enumerate() {
        if line.trim() == needle {
            // Counting spaces inside a backticked example is exactly the step
            // a weaker model gets wrong, so the indentation is also stated in
            // words rather than left to be measured.
            return format!(
                " Line {} reads `{}` — the text matches but the leading \
                 whitespace does not. That line begins with {}, so copy it \
                 exactly as it appears, indentation included.",
                index + 1,
                excerpt_line(line),
                describe_indent(line),
            );
        }
    }
    // Nothing close: say so plainly rather than implying the file is wrong.
    " Read the file again and copy the search text from what it actually contains.".to_owned()
}

/// The line's leading whitespace, in words.
///
/// Mixed tabs and spaces are reported as they occur rather than summarised,
/// because "3 spaces" for a tab-indented line would send the model back with
/// the wrong character.
fn describe_indent(line: &str) -> String {
    let indent: String = line
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    if indent.is_empty() {
        return "no indentation".to_owned();
    }
    let spaces = indent.chars().filter(|c| *c == ' ').count();
    let tabs = indent.chars().filter(|c| *c == '\t').count();
    match (spaces, tabs) {
        (n, 0) => format!("{n} space{}", if n == 1 { "" } else { "s" }),
        (0, n) => format!("{n} tab{}", if n == 1 { "" } else { "s" }),
        (s, t) => format!(
            "{s} space{} and {t} tab{}",
            if s == 1 { "" } else { "s" },
            if t == 1 { "" } else { "s" },
        ),
    }
}

/// One line, shortened, for an error the model has to read.
///
/// Only the trailing end is trimmed. The near-miss hint tells the model its
/// whitespace is wrong and then shows it the line to copy, so stripping the
/// leading indentation here made the example reproduce the very failure it
/// was meant to fix: the model copied a de-indented line and missed again.
/// The indentation is the payload, not noise around it.
fn excerpt_line(line: &str) -> String {
    const MAX: usize = 120;
    let trimmed = line.trim_end();
    if trimmed.chars().count() <= MAX {
        return trimmed.to_owned();
    }
    let cut: String = trimmed.chars().take(MAX).collect();
    format!("{cut}…")
}

/// Section 9: each `search` must occur exactly once; blocks apply in order,
/// each against the result of the previous.
fn apply_blocks(
    relative: &str,
    text: &str,
    blocks: &[PatchBlock],
) -> (ValidationStatus, Option<String>, Option<String>) {
    if blocks.is_empty() {
        return fail(
            ValidationStatus::NoMatch,
            format!("{relative}: patch has no blocks"),
        );
    }
    let mut working = text.to_owned();
    for (index, block) in blocks.iter().enumerate() {
        let n = index + 1;
        if block.search.is_empty() {
            return fail(
                ValidationStatus::NoMatch,
                format!("{relative}: patch block {n} has an empty search string"),
            );
        }
        let count = working.matches(&block.search).count();
        match count {
            0 => {
                return fail(
                    ValidationStatus::NoMatch,
                    format!(
                        "no_match: {relative}: patch block {n} search text was not found in the file.{}",
                        near_miss_hint(&working, &block.search)
                    ),
                )
            }
            1 => working = working.replacen(&block.search, &block.replace, 1),
            _ => {
                return fail(
                    ValidationStatus::AmbiguousMatch,
                    format!(
                        "ambiguous_match: {relative}: patch block {n} search text matched {count} times, and a \
                         patch must name one place. Extend the search to include a nearby line \
                         that differs between them. Found at:{}",
                        match_sites(&working, &block.search)
                    ),
                )
            }
        }
    }
    (ValidationStatus::Valid, None, Some(working))
}

fn current_text(
    relative: &str,
    absolute: &Path,
    overlay: &Overlay,
    source: TextSource<'_>,
) -> Option<String> {
    if let Some(entry) = overlay.get(relative) {
        return entry.clone();
    }
    source(relative, absolute)
}

fn disk_text(_relative: &str, absolute: &Path) -> Option<String> {
    if !absolute.is_file() {
        return None;
    }
    let bytes = std::fs::read(absolute).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// A write refused because the path holds secrets.
///
/// `absolute: None` is the important part: `apply` takes the resolved absolute
/// path and treats `None` as unapplicable, so a refused edit cannot be written
/// even if a later caller ignored the status.
fn denylisted(edit: &Edit, relative: &str) -> EditOutcome {
    EditOutcome {
        edit: edit.clone(),
        relative: relative.to_owned(),
        absolute: None,
        status: ValidationStatus::PathEscape,
        reason: Some(format!(
            "{relative}: refused — this path is on the secret denylist and cannot be written"
        )),
        old_text: String::new(),
        new_text: None,
    }
}

fn rejected(edit: &Edit, escape: PathEscape) -> EditOutcome {
    EditOutcome {
        edit: edit.clone(),
        relative: edit.path().to_owned(),
        absolute: None,
        status: ValidationStatus::PathEscape,
        reason: Some(format!("{}: {escape}", edit.path())),
        old_text: String::new(),
        new_text: None,
    }
}

fn missing(relative: &str, verb: &str) -> (ValidationStatus, Option<String>, Option<String>) {
    fail(
        ValidationStatus::FileMissing,
        format!("{relative}: cannot {verb} — the file does not exist"),
    )
}

fn fail(
    status: ValidationStatus,
    reason: String,
) -> (ValidationStatus, Option<String>, Option<String>) {
    (status, Some(reason), None)
}

#[cfg(test)]
mod patch_feedback_tests {
    use super::*;

    /// The recorded failure: a heading that also appears in the file's doc
    /// comment. The model retried the same ambiguous search three times and
    /// the turn died, because the error named the problem but not the places.
    const FILE: &str = "\
import React from \"react\";

/**
 * \"Who Auto Accident Help Center Treats\" — 6 cards in a grid.
 */
export function WhoWeTreatSection() {
  return (
    <section>
      <h2 className=\"text-center\">
          Who Auto Accident Help Center Treats
      </h2>
    </section>
  );
}
";

    #[test]
    fn an_ambiguous_search_names_every_place_it_matched() {
        let sites = match_sites(FILE, "Who Auto Accident Help Center Treats");
        assert!(sites.contains("line 4"), "the comment: {sites}");
        assert!(sites.contains("line 10"), "the real heading: {sites}");
    }

    #[test]
    fn the_list_of_places_is_bounded() {
        let text = "needle\n".repeat(50);
        let sites = match_sites(&text, "needle");
        assert!(sites.contains('…'), "long lists are cut: {sites}");
        assert!(
            sites.matches("line ").count() <= MAX_REPORTED_SITES,
            "{sites}"
        );
    }

    #[test]
    fn a_whitespace_only_miss_names_the_line_it_almost_matched() {
        let hint = near_miss_hint(FILE, "Who Auto Accident Help Center Treats  ");
        assert!(hint.contains("Line 10"), "the indented heading: {hint}");
        assert!(hint.contains("whitespace"), "{hint}");
    }

    /// The hint told the model its whitespace was wrong and then showed the
    /// line with the indentation stripped, so copying the example reproduced
    /// the same miss. The example has to carry what it asks for.
    #[test]
    fn a_whitespace_miss_shows_the_indentation_it_says_to_copy() {
        let hint = near_miss_hint(FILE, "Who Auto Accident Help Center Treats  ");
        assert!(
            hint.contains("`          Who Auto Accident Help Center Treats`"),
            "the quoted line keeps its leading spaces: {hint}",
        );
        assert!(
            hint.contains("10 spaces"),
            "and the indentation is stated, not left to be counted: {hint}",
        );
    }

    #[test]
    fn indentation_is_described_by_what_it_actually_contains() {
        assert_eq!(describe_indent("no indent"), "no indentation");
        assert_eq!(describe_indent("  two"), "2 spaces");
        assert_eq!(describe_indent(" one"), "1 space");
        assert_eq!(describe_indent("\ttab"), "1 tab");
        // A tab reported as spaces would send the model back with the wrong
        // character, so mixed indentation is spelled out.
        assert_eq!(describe_indent("\t  mixed"), "2 spaces and 1 tab");
    }

    #[test]
    fn a_search_with_nothing_close_says_to_read_the_file_again() {
        let hint = near_miss_hint(FILE, "text that is simply not present");
        assert!(hint.contains("Read the file again"), "{hint}");
    }

    #[test]
    fn a_very_long_line_is_shortened_for_the_error() {
        let long = "x".repeat(400);
        assert!(excerpt_line(&long).chars().count() <= 121, "bounded");
        assert!(excerpt_line(&long).ends_with('…'));
    }
}

#[cfg(test)]
mod denylist_write_tests {
    use super::*;
    use crate::changeset::schema::Edit;

    fn root() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join("devassist-denylist-write");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// No stored source: the denylist decides before content is consulted.
    fn no_source(_relative: &str, _absolute: &std::path::Path) -> Option<String> {
        None
    }

    /// The model could not read `.env`, but nothing stopped it proposing to
    /// overwrite or delete one — and a reviewer who knows secrets are
    /// unreadable reasonably assumes they are unwritable.
    #[test]
    fn a_secret_path_cannot_be_written() {
        let root = root();
        let mut overlay = Overlay::default();
        for path in [".env", ".env.production", "id_rsa", "server.pem", ".npmrc"] {
            let edit = Edit::Replace {
                path: path.to_owned(),
                content: "stolen".to_owned(),
            };
            let outcome = validate_one(&root, &edit, &mut overlay, &no_source);
            assert_eq!(
                outcome.status,
                ValidationStatus::PathEscape,
                "{path} must be refused"
            );
            assert!(
                outcome.absolute.is_none(),
                "{path}: a refused edit must carry no writable path"
            );
        }
    }

    #[test]
    fn a_secret_path_cannot_be_deleted_either() {
        let root = root();
        let mut overlay = Overlay::default();
        let edit = Edit::Delete {
            path: ".env".to_owned(),
        };
        let outcome = validate_one(&root, &edit, &mut overlay, &no_source);
        assert_eq!(outcome.status, ValidationStatus::PathEscape);
    }

    #[test]
    fn an_ordinary_source_file_is_unaffected() {
        let root = root();
        let mut overlay = Overlay::default();
        let edit = Edit::Create {
            path: "src/app/page.tsx".to_owned(),
            content: "export default function Page() {}".to_owned(),
        };
        let outcome = validate_one(&root, &edit, &mut overlay, &no_source);
        assert_ne!(
            outcome.status,
            ValidationStatus::PathEscape,
            "ordinary edits must still work"
        );
    }
}
