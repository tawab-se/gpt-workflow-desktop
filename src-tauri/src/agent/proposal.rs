//! Turn-local proposal workspace.
//!
//! Draft edits are validated against the real working tree but are retained
//! only in memory. This module has no write path: the durable Changeset/Runner
//! flow remains the sole route to project mutation after the user clicks Apply.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{json, Value};

use crate::changeset::diff;
use crate::changeset::paths;
use crate::changeset::schema::{Changeset, Edit};
use crate::changeset::validate;
use crate::model::prompt::content_revision;
use crate::store::changesets::ValidationStatus;

pub const MAX_DRAFT_FILES: usize = 20;
pub const MAX_DRAFT_EDITS: usize = 60;
pub const MAX_DRAFT_BYTES: usize = 256 * 1024;
pub const MAX_DRAFT_DIFF_CHARS: usize = 12_000;

#[derive(Debug, Clone)]
struct SourceSnapshot {
    content: Option<String>,
    revision: Option<String>,
}

#[derive(Debug, Default)]
pub struct ProposalWorkspace {
    summary: String,
    edits: Vec<Edit>,
    sources: BTreeMap<String, SourceSnapshot>,
    effective: BTreeMap<String, Option<String>>,
    revision: Option<String>,
}

#[derive(Debug)]
pub struct ProposalApplyResult {
    pub provider_output: Value,
    pub result_meta: Value,
}

impl ProposalWorkspace {
    pub fn is_active(&self) -> bool {
        self.revision.is_some()
    }

    pub fn revision(&self) -> Option<&str> {
        self.revision.as_deref()
    }

    pub fn paths(&self) -> Vec<String> {
        self.effective.keys().cloned().collect()
    }

    pub fn effective_content(&self, path: &str) -> Option<Option<&str>> {
        self.effective.get(path).map(|content| content.as_deref())
    }

    pub fn remaining(&self) -> Value {
        let bytes = self
            .effective
            .values()
            .filter_map(Option::as_ref)
            .map(String::len)
            .sum::<usize>();
        json!({
            "active": self.is_active(),
            "filesRemaining": MAX_DRAFT_FILES.saturating_sub(self.effective.len()),
            "editsRemaining": MAX_DRAFT_EDITS.saturating_sub(self.edits.len()),
            "bytesRemaining": MAX_DRAFT_BYTES.saturating_sub(bytes),
            "revision": self.revision,
        })
    }

    pub fn apply(
        &mut self,
        root: &Path,
        summary: String,
        edits: Vec<Edit>,
    ) -> Result<ProposalApplyResult, String> {
        if edits.is_empty() {
            return Err("invalid_arguments: edits must not be empty".into());
        }
        if self.edits.len().saturating_add(edits.len()) > MAX_DRAFT_EDITS {
            return Err("draft_limit: proposal edit limit reached".into());
        }
        self.ensure_fresh(root)?;

        let mut candidate_sources = self.sources.clone();
        for edit in &edits {
            let resolved = paths::resolve(root, edit.path())
                .map_err(|error| format!("invalid_path: {error}"))?;
            if let std::collections::btree_map::Entry::Vacant(entry) =
                candidate_sources.entry(resolved.relative)
            {
                let content = read_optional_text(&resolved.absolute)?;
                let revision = content.as_deref().map(content_revision);
                entry.insert(SourceSnapshot { content, revision });
            }
        }
        if candidate_sources.len() > MAX_DRAFT_FILES {
            return Err("draft_limit: proposal file limit reached".into());
        }

        let mut candidate_edits = self.edits.clone();
        candidate_edits.extend(edits);
        let candidate = Changeset {
            summary: summary.clone(),
            edits: candidate_edits.clone(),
        };
        let validation = validate::validate(root, &candidate);
        if !validation.all_valid {
            return Err(validation.reasons.join("\n"));
        }

        let mut effective = BTreeMap::new();
        for outcome in &validation.edits {
            effective.insert(outcome.relative.clone(), outcome.new_text.clone());
        }
        let total_bytes = effective
            .values()
            .filter_map(Option::as_ref)
            .map(String::len)
            .sum::<usize>();
        if total_bytes > MAX_DRAFT_BYTES {
            return Err("draft_limit: proposal content byte limit reached".into());
        }

        let previous = self.normalized_changeset_from(&self.effective)?;
        let normalized = normalized_changeset(&summary, &candidate_sources, &effective)?;
        if normalized.edits.is_empty()
            || previous
                .as_ref()
                .is_some_and(|previous| previous.edits == normalized.edits)
        {
            // "produced no effective change" told the model that something was
            // wrong but not what, so a weaker model would re-send the identical
            // call and fail the same way. Name the files whose replacement text
            // matched what was already there, which is the difference between
            // "my anchor missed" and "I rewrote the file with a copy of
            // itself" — the two mistakes need opposite corrections.
            return Err(no_effect_message(&candidate_sources, &effective));
        }

        let revision = proposal_revision(&normalized)?;
        let files = normalized
            .edits
            .iter()
            .map(|edit| edit.path().to_owned())
            .collect::<Vec<_>>();
        let counts = operation_counts(&normalized.edits);
        let normalized_validation = validate::validate(root, &normalized);
        let stats = diff_stats(&normalized_validation);

        self.summary = summary;
        self.edits = candidate_edits;
        self.sources = candidate_sources;
        self.effective = effective;
        self.revision = Some(revision.clone());

        Ok(ProposalApplyResult {
            provider_output: json!({
                "draftRevision": revision,
                "paths": files,
                "operationCounts": counts,
                "validation": "valid",
                "diffStats": stats,
                "projectChanged": false,
            }),
            result_meta: json!({
                "draftRevision": revision,
                "paths": files,
                "fileCount": normalized.edits.len(),
                "operationCounts": counts,
                "validation": "valid",
                "projectChanged": false,
            }),
        })
    }

    pub fn inspect(
        &self,
        root: &Path,
        requested_paths: &[String],
        include_diff: bool,
        max_diff_chars: usize,
    ) -> Result<ProposalApplyResult, String> {
        if !self.is_active() {
            return Err("proposal_empty: no proposal draft exists".into());
        }
        self.ensure_fresh(root)?;
        let changeset = self
            .normalized_changeset_from(&self.effective)?
            .ok_or_else(|| "proposal_empty: no effective draft changes".to_owned())?;
        let allowed = if requested_paths.is_empty() {
            None
        } else {
            let mut selected = BTreeSet::new();
            for raw in requested_paths {
                let resolved =
                    paths::resolve(root, raw).map_err(|error| format!("invalid_path: {error}"))?;
                selected.insert(resolved.relative);
            }
            Some(selected)
        };
        let filtered = Changeset {
            summary: changeset.summary.clone(),
            edits: changeset
                .edits
                .into_iter()
                .filter(|edit| {
                    allowed
                        .as_ref()
                        .is_none_or(|paths| paths.contains(edit.path()))
                })
                .collect(),
        };
        let validation = validate::validate(root, &filtered);
        if !validation.all_valid {
            return Err(format!("stale_source: {}", validation.reasons.join("; ")));
        }
        let stats = diff_stats(&validation);
        let paths = filtered
            .edits
            .iter()
            .map(|edit| edit.path().to_owned())
            .collect::<Vec<_>>();
        let counts = operation_counts(&filtered.edits);
        let (patch, truncated) = if include_diff {
            bounded_diff(&validation, max_diff_chars.min(MAX_DRAFT_DIFF_CHARS))
        } else {
            (String::new(), false)
        };
        Ok(ProposalApplyResult {
            provider_output: json!({
                "draftRevision": self.revision,
                "summary": self.summary,
                "paths": paths,
                "operationCounts": counts,
                "validation": "valid",
                "diffStats": stats,
                "diff": include_diff.then_some(patch),
                "diffTruncated": truncated,
                "projectChanged": false,
            }),
            result_meta: json!({
                "draftRevision": self.revision,
                "paths": paths,
                "fileCount": filtered.edits.len(),
                "operationCounts": counts,
                "validation": "valid",
                "diffTruncated": truncated,
                "projectChanged": false,
            }),
        })
    }

    pub fn finalize(&self, root: &Path, revision: &str) -> Result<Changeset, String> {
        self.ensure_fresh(root)?;
        if self.revision() != Some(revision) {
            return Err("stale_source: draft revision does not match the active proposal".into());
        }
        let changeset = self
            .normalized_changeset_from(&self.effective)?
            .ok_or_else(|| "proposal_empty: no effective draft changes".to_owned())?;
        let validation = validate::validate(root, &changeset);
        if !validation.all_valid {
            return Err(format!("stale_source: {}", validation.reasons.join("; ")));
        }
        Ok(changeset)
    }

    fn normalized_changeset_from(
        &self,
        effective: &BTreeMap<String, Option<String>>,
    ) -> Result<Option<Changeset>, String> {
        if self.sources.is_empty() {
            return Ok(None);
        }
        Ok(Some(normalized_changeset(
            &self.summary,
            &self.sources,
            effective,
        )?))
    }

    fn ensure_fresh(&self, root: &Path) -> Result<(), String> {
        for (path, snapshot) in &self.sources {
            let resolved =
                paths::resolve(root, path).map_err(|error| format!("invalid_path: {error}"))?;
            let current = read_optional_text(&resolved.absolute)?;
            let revision = current.as_deref().map(content_revision);
            if revision != snapshot.revision {
                return Err(format!(
                    "stale_source: {path} changed after the proposal draft started"
                ));
            }
        }
        Ok(())
    }
}

fn normalized_changeset(
    summary: &str,
    sources: &BTreeMap<String, SourceSnapshot>,
    effective: &BTreeMap<String, Option<String>>,
) -> Result<Changeset, String> {
    let mut edits = Vec::new();
    for (path, final_content) in effective {
        let source = sources
            .get(path)
            .ok_or_else(|| format!("proposal_unavailable: source snapshot missing for {path}"))?;
        if source.content.as_ref() == final_content.as_ref() {
            continue;
        }
        match (&source.content, final_content) {
            (None, Some(content)) => edits.push(Edit::Create {
                path: path.clone(),
                content: content.clone(),
            }),
            (Some(_), Some(content)) => edits.push(Edit::Replace {
                path: path.clone(),
                content: content.clone(),
            }),
            (Some(_), None) => edits.push(Edit::Delete { path: path.clone() }),
            (None, None) => {}
        }
    }
    Ok(Changeset {
        summary: summary.trim().to_owned(),
        edits,
    })
}

/// Why a draft call changed nothing, in terms the model can act on.
///
/// `normalized_changeset` drops any file whose new content equals its source,
/// so those files are precisely the mistake: the edit resolved to a copy of
/// what was already on disk. Naming them separates the two failures that look
/// identical from the outside — an anchor that matched nothing and left the
/// text alone, versus a replacement written out with the original content —
/// because a model told only "no effective change" re-sends the same call.
///
/// The `no_effect:` prefix is load-bearing: `orchestrator::tool_error_code`
/// matches on it to classify the failure as recoverable.
fn no_effect_message(
    sources: &BTreeMap<String, SourceSnapshot>,
    effective: &BTreeMap<String, Option<String>>,
) -> String {
    let unchanged = effective
        .iter()
        .filter(|(path, final_content)| {
            sources
                .get(*path)
                .is_some_and(|source| source.content.as_ref() == final_content.as_ref())
        })
        .map(|(path, _)| path.as_str())
        .collect::<Vec<_>>();

    if unchanged.is_empty() {
        return "no_effect: this call produced the same draft as the previous one. \
                Do not re-send it. Inspect the draft to see what is already staged, \
                then either edit something still outstanding or submit the current revision."
            .into();
    }

    format!(
        "no_effect: the new content for {} is identical to what is already there, \
         so nothing would change. Do not re-send the same edit. Read the file to see \
         its current text, then either anchor the patch on text that is actually \
         present, or write replacement content that differs from the original.",
        unchanged.join(", "),
    )
}

fn proposal_revision(changeset: &Changeset) -> Result<String, String> {
    let encoded = serde_json::to_string(changeset)
        .map_err(|error| format!("proposal_unavailable: {error}"))?;
    Ok(format!("proposal:{}", content_revision(&encoded)))
}

fn operation_counts(edits: &[Edit]) -> Value {
    let mut create = 0;
    let mut replace = 0;
    let mut patch = 0;
    let mut delete = 0;
    for edit in edits {
        match edit {
            Edit::Create { .. } => create += 1,
            Edit::Replace { .. } => replace += 1,
            Edit::Patch { .. } => patch += 1,
            Edit::Delete { .. } => delete += 1,
        }
    }
    json!({"create":create,"replace":replace,"patch":patch,"delete":delete})
}

fn diff_stats(validation: &validate::Validation) -> Value {
    let files = diff::file_diffs(validation);
    json!({
        "files": files.len(),
        "additions": files.iter().map(|file| file.additions).sum::<i64>(),
        "deletions": files.iter().map(|file| file.deletions).sum::<i64>(),
    })
}

fn bounded_diff(validation: &validate::Validation, max_chars: usize) -> (String, bool) {
    let mut output = String::new();
    for file in diff::file_diffs(validation) {
        let patch = similar::TextDiff::from_lines(&file.old_text, &file.new_text)
            .unified_diff()
            .header(&format!("a/{}", file.path), &format!("b/{}", file.path))
            .to_string();
        output.push_str(&patch);
    }
    if output.chars().count() <= max_chars {
        return (output, false);
    }
    let mut bounded = output.chars().take(max_chars).collect::<String>();
    bounded.push_str("\n... diff truncated ...");
    (bounded, true)
}

fn read_optional_text(path: &Path) -> Result<Option<String>, String> {
    if !path.exists() {
        return Ok(None);
    }
    if !path.is_file() {
        return Err("invalid_path: proposal edits must target files".into());
    }
    let bytes = std::fs::read(path).map_err(|error| format!("invalid_path: {error}"))?;
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| "invalid_path: proposal files must be UTF-8 text".into())
}

pub fn validation_code(status: ValidationStatus) -> &'static str {
    match status {
        ValidationStatus::Valid => "valid",
        ValidationStatus::AmbiguousMatch => "ambiguous_match",
        ValidationStatus::NoMatch => "no_match",
        ValidationStatus::PathEscape => "path_escape",
        ValidationStatus::FileMissing => "file_missing",
        ValidationStatus::FileExists => "file_exists",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("proposal_no_effect_{tag}"));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create temp root");
        root
    }

    /// Rewriting a file with the text it already holds is the mistake a weak
    /// model actually makes, and the message has to name the file so it can
    /// tell that from an anchor that missed.
    #[test]
    fn no_effect_names_the_file_whose_content_was_unchanged() {
        let root = temp_root("names_file");
        std::fs::write(root.join("index.html"), "<h1>Hello</h1>\n").unwrap();

        let mut workspace = ProposalWorkspace::default();
        let error = workspace
            .apply(
                &root,
                "no-op".into(),
                vec![Edit::Replace {
                    path: "index.html".into(),
                    content: "<h1>Hello</h1>\n".into(),
                }],
            )
            .expect_err("rewriting a file with its own content changes nothing");

        assert!(
            error.starts_with("no_effect:"),
            "prefix drives classification: {error}"
        );
        assert!(
            error.contains("index.html"),
            "the file must be named: {error}"
        );
        assert!(
            error.contains("identical"),
            "the reason must be stated, not just the outcome: {error}",
        );
    }

    /// The guard must not stand between a user and the fiftieth revision of
    /// the same file: each turn gets a fresh workspace that re-reads from
    /// disk, so genuinely different content always applies.
    #[test]
    fn repeated_real_edits_to_one_file_keep_applying() {
        let root = temp_root("iterate");
        std::fs::write(root.join("page.html"), "<h1>v0</h1>\n").unwrap();

        for revision in 1..=50 {
            let mut workspace = ProposalWorkspace::default();
            workspace
                .apply(
                    &root,
                    format!("revision {revision}"),
                    vec![Edit::Replace {
                        path: "page.html".into(),
                        content: format!("<h1>v{revision}</h1>\n"),
                    }],
                )
                .unwrap_or_else(|error| panic!("revision {revision} must apply: {error}"));
            // The turn-local draft is not a write path, so stage the content
            // the way an applied changeset would before the next iteration.
            std::fs::write(root.join("page.html"), format!("<h1>v{revision}</h1>\n")).unwrap();
        }
    }
}
