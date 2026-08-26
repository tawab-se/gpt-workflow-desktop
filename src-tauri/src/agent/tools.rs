//! Strict local retrieval tool definitions and execution. All reads pass
//! through project-root, exclusion, and secret gates before provider output.

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::changeset::paths;
use crate::context::{denylist, pins::estimate_tokens, sidecar::Sidecar};
use crate::store::context::{ExcludedReason, NewSelection, RuleKind, SelectionSource};
use crate::store::{context as store_context, Db};

pub const SEARCH_PROJECT: &str = "search_project";
pub const READ_PROJECT_FILES: &str = "read_project_files";

pub fn specs(include_changeset: Value) -> Vec<Value> {
    vec![
        json!({"type":"function","name":SEARCH_PROJECT,"description":"Search the current project for relevant semantic code blocks. Use this before guessing which files contain an implementation.","strict":true,
          "parameters":{"type":"object","additionalProperties":false,"properties":{
            "query":{"type":"string"},"path_prefix":{"type":["string","null"]},"max_results":{"type":["integer","null"]}},
            "required":["query","path_prefix","max_results"]}}),
        json!({"type":"function","name":READ_PROJECT_FILES,"description":"Read up to a small bounded batch of known project files, optionally by inclusive line range.","strict":true,
          "parameters":{"type":"object","additionalProperties":false,"properties":{
            "files":{"type":"array","minItems":1,"items":{"type":"object","additionalProperties":false,
              "properties":{"path":{"type":"string"},"start_line":{"type":["integer","null"]},"end_line":{"type":["integer","null"]}},
              "required":["path","start_line","end_line"]}}},"required":["files"]}}),
        include_changeset,
    ]
}

#[derive(Debug)]
pub struct ToolOutput {
    pub provider_output: String,
    pub result_meta: Value,
    pub tokens: i64,
}

#[derive(Deserialize)]
struct SearchArgs {
    query: String,
    path_prefix: Option<String>,
    max_results: Option<i64>,
}

#[derive(Deserialize)]
struct ReadArgs {
    files: Vec<ReadFile>,
}

#[derive(Deserialize)]
struct ReadFile {
    path: String,
    start_line: Option<i64>,
    end_line: Option<i64>,
}

pub struct ToolExecution<'a> {
    pub db: &'a Db,
    pub root: &'a Path,
    pub project_id: i64,
    pub conversation_id: i64,
    pub message_id: i64,
    pub run_id: Option<i64>,
    pub attempt: i64,
    pub max_results: i64,
    pub max_files: i64,
    pub timeout_seconds: i64,
    pub remaining_tokens: i64,
}

impl ToolExecution<'_> {
    pub async fn execute(&self, name: &str, arguments: &str) -> Result<ToolOutput, String> {
        match name {
            SEARCH_PROJECT => self.search(arguments).await,
            READ_PROJECT_FILES => self.read(arguments),
            _ => Err(format!("unknown local tool `{name}`")),
        }
    }

    async fn search(&self, arguments: &str) -> Result<ToolOutput, String> {
        let args: SearchArgs =
            serde_json::from_str(arguments).map_err(|e| format!("invalid arguments: {e}"))?;
        let query = args.query.trim();
        if query.is_empty() || query.chars().count() > 500 {
            return Err("query must contain 1–500 characters".into());
        }
        let prefix = args
            .path_prefix
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty());
        if let Some(prefix) = prefix {
            let resolved = paths::resolve(self.root, prefix).map_err(|e| e.to_string())?;
            if !resolved.absolute.is_dir() {
                return Err("path_prefix must name an existing project directory".into());
            }
        }
        let max = args
            .max_results
            .unwrap_or(12)
            .clamp(1, self.max_results.min(20)) as usize;
        let sidecar = Sidecar::locate().map_err(|e| format!("discovery_unavailable: {e}"))?;
        let mut hits = sidecar
            .search(
                self.root,
                query,
                max,
                Duration::from_secs(self.timeout_seconds.max(1) as u64),
            )
            .await
            .map_err(|e| e.to_string())?;
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.file.cmp(&b.file))
                .then_with(|| a.start.cmp(&b.start))
        });
        let (excludes, denies) = self.rules()?;
        let mut results = Vec::new();
        let mut paths_meta = Vec::new();
        let mut tokens = 0i64;
        for hit in hits {
            let Some(relative) = relative_path(self.root, &hit.file) else {
                continue;
            };
            if prefix.is_some_and(|p| relative != p && !relative.starts_with(&format!("{p}/"))) {
                continue;
            }
            let mut selection = NewSelection {
                conversation_id: self.conversation_id,
                message_id: self.message_id,
                run_id: self.run_id,
                attempt: self.attempt,
                path: &relative,
                source: SelectionSource::AgentSearch,
                rank_score: Some(hit.score),
                token_count: 0,
                included: false,
                excluded_reason: None,
                denylist_pattern: None,
            };
            let denial = denied(&relative, &hit.code, &excludes, &denies);
            if let Some((reason, pattern)) = denial {
                selection.excluded_reason = Some(reason);
                selection.denylist_pattern = pattern.as_deref();
                self.db
                    .with(|c| store_context::record_selection(c, &selection))
                    .map_err(|e| e.to_string())?;
                continue;
            }
            let hit_tokens = estimate_tokens(&hit.code);
            selection.token_count = hit_tokens;
            if tokens + hit_tokens > self.remaining_tokens {
                selection.excluded_reason = Some(ExcludedReason::OverTokenLimit);
                self.db
                    .with(|c| store_context::record_selection(c, &selection))
                    .map_err(|e| e.to_string())?;
                continue;
            }
            tokens += hit_tokens;
            selection.included = true;
            self.db
                .with(|c| store_context::record_selection(c, &selection))
                .map_err(|e| e.to_string())?;
            paths_meta.push(relative.clone());
            results.push(json!({"path":relative,"start_line":hit.start,"end_line":hit.end,"rank":hit.score,"content":hit.code}));
        }
        let value = json!({"results":results,"tokens":tokens});
        Ok(ToolOutput {
            provider_output: value.to_string(),
            result_meta: json!({"paths":paths_meta,"count":paths_meta.len(),"tokens":tokens}),
            tokens,
        })
    }

    fn read(&self, arguments: &str) -> Result<ToolOutput, String> {
        let args: ReadArgs =
            serde_json::from_str(arguments).map_err(|e| format!("invalid arguments: {e}"))?;
        if args.files.is_empty() || args.files.len() > self.max_files as usize {
            return Err(format!("files must contain 1–{} entries", self.max_files));
        }
        let (excludes, denies) = self.rules()?;
        let mut results = Vec::new();
        let mut paths_meta = Vec::new();
        let mut tokens = 0i64;
        for requested in args.files {
            let resolved = paths::resolve(self.root, &requested.path).map_err(|e| e.to_string())?;
            if !resolved.absolute.is_file() {
                return Err(format!("{} is not a readable file", resolved.relative));
            }
            let mut selection = NewSelection {
                conversation_id: self.conversation_id,
                message_id: self.message_id,
                run_id: self.run_id,
                attempt: self.attempt,
                path: &resolved.relative,
                source: SelectionSource::AgentRead,
                rank_score: None,
                token_count: 0,
                included: false,
                excluded_reason: None,
                denylist_pattern: None,
            };
            let content = match std::fs::read_to_string(&resolved.absolute) {
                Ok(content) => content,
                Err(error) => {
                    selection.excluded_reason = Some(ExcludedReason::Unreadable);
                    self.db
                        .with(|c| store_context::record_selection(c, &selection))
                        .map_err(|e| e.to_string())?;
                    return Err(format!("{}: {error}", resolved.relative));
                }
            };
            if let Some((reason, pattern)) =
                denied(&resolved.relative, &content, &excludes, &denies)
            {
                selection.excluded_reason = Some(reason);
                selection.denylist_pattern = pattern.as_deref();
                self.db
                    .with(|c| store_context::record_selection(c, &selection))
                    .map_err(|e| e.to_string())?;
                results.push(json!({"path":resolved.relative,"error":"denied"}));
                continue;
            }
            let lines: Vec<&str> = content.lines().collect();
            let (start,end) = match (requested.start_line, requested.end_line) {
                (None,None) => (1, lines.len().max(1) as i64),
                (Some(s),Some(e)) if s > 0 && e >= s && e-s < 800 => (s,e),
                _ => return Err("line ranges must provide ordered start_line/end_line and span at most 800 lines".into()),
            };
            let selected = lines
                .iter()
                .enumerate()
                .filter(|(i, _)| {
                    let n = *i as i64 + 1;
                    n >= start && n <= end
                })
                .map(|(i, line)| format!("{:>6} | {line}", i + 1))
                .collect::<Vec<_>>()
                .join("\n");
            let file_tokens = estimate_tokens(&selected);
            selection.token_count = file_tokens;
            if tokens + file_tokens > self.remaining_tokens {
                selection.excluded_reason = Some(ExcludedReason::OverTokenLimit);
                self.db
                    .with(|c| store_context::record_selection(c, &selection))
                    .map_err(|e| e.to_string())?;
                results.push(json!({"path":resolved.relative,"error":"range_required","line_count":lines.len()}));
                continue;
            }
            tokens += file_tokens;
            selection.included = true;
            self.db
                .with(|c| store_context::record_selection(c, &selection))
                .map_err(|e| e.to_string())?;
            let hash = git2::Oid::hash_object(git2::ObjectType::Blob, content.as_bytes())
                .map_err(|e| e.to_string())?
                .to_string();
            paths_meta.push(resolved.relative.clone());
            results.push(json!({"path":resolved.relative,"start_line":start,"end_line":end,"content_hash":hash,"content":selected}));
        }
        let value = json!({"files":results,"tokens":tokens});
        Ok(ToolOutput {
            provider_output: value.to_string(),
            result_meta: json!({"paths":paths_meta,"count":paths_meta.len(),"tokens":tokens}),
            tokens,
        })
    }

    fn rules(&self) -> Result<(Vec<String>, Vec<String>), String> {
        let excludes = self
            .db
            .with(|c| store_context::list_rules_by_kind(c, self.project_id, RuleKind::Exclude))
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|r| r.pattern)
            .collect();
        let denies = self
            .db
            .with(|c| store_context::list_rules_by_kind(c, self.project_id, RuleKind::Deny))
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|r| r.pattern)
            .collect();
        Ok((excludes, denies))
    }
}

fn relative_path(root: &Path, raw: &str) -> Option<String> {
    let root = root.canonicalize().ok()?;
    let path = Path::new(raw);
    let absolute = if path.is_absolute() {
        path.canonicalize().ok()?
    } else {
        root.join(path).canonicalize().ok()?
    };
    let relative = absolute
        .strip_prefix(&root)
        .ok()?
        .to_string_lossy()
        .replace('\\', "/");
    paths::resolve(&root, &relative)
        .ok()
        .filter(|r| r.absolute.is_file())
        .map(|r| r.relative)
}

fn denied(
    path: &str,
    content: &str,
    excludes: &[String],
    denies: &[String],
) -> Option<(ExcludedReason, Option<String>)> {
    match denylist::prompt_denial(path, content, excludes, denies) {
        Some(denylist::PromptDenial::UserExcluded) => Some((ExcludedReason::UserExcluded, None)),
        Some(denylist::PromptDenial::Secret(pattern)) => {
            Some((ExcludedReason::Denylisted, Some(pattern)))
        }
        None => None,
    }
}
