//! Strict, read-only local Agent tools. Every path and content result passes
//! project-root, exclusion, denylist, token, and audit gates before dispatch.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::changeset::paths;
use crate::context::{
    denylist, git_context,
    pins::{estimate_tokens, list_project_file_metadata},
    sidecar::Sidecar,
};
use crate::secrets;
use crate::store::context::{ExcludedReason, NewSelection, RuleKind, SelectionSource};
use crate::store::{changesets as store_changesets, context as store_context, runs, Db};

pub const LIST_PROJECT_FILES: &str = "list_project_files";
pub const SEARCH_PROJECT: &str = "search_project";
pub const INSPECT_SYMBOLS: &str = "inspect_symbols";
pub const READ_PROJECT_FILES: &str = "read_project_files";
pub const GET_GIT_CONTEXT: &str = "get_git_context";
pub const GET_RUN_DIAGNOSTICS: &str = "get_run_diagnostics";

const MAX_LIST_RESULTS: i64 = 200;
const MAX_EXTENSIONS: usize = 20;
const MAX_SYMBOLS_PER_FILE: i64 = 100;

#[derive(Debug, Clone, Copy)]
pub struct Availability {
    pub probe: bool,
    pub git: bool,
    pub diagnostics: bool,
}

/// The tools selected once for one request. The same registry drives provider
/// schemas, the prompt runtime contract, and the safe prompt manifest so those
/// three views cannot drift during a turn.
#[derive(Debug, Clone)]
pub struct ToolRegistry {
    availability: Availability,
    agent_enabled: bool,
    web_search_enabled: bool,
    proposal_enabled: bool,
}

impl ToolRegistry {
    pub fn proposal_only() -> Self {
        Self {
            availability: Availability {
                probe: false,
                git: false,
                diagnostics: false,
            },
            agent_enabled: false,
            web_search_enabled: false,
            proposal_enabled: true,
        }
    }

    pub fn for_request(
        db: &Db,
        root: &Path,
        project_id: i64,
        agent_enabled: bool,
        web_search_enabled: bool,
        proposal_enabled: bool,
    ) -> Self {
        Self {
            availability: availability(db, root, project_id),
            agent_enabled,
            web_search_enabled: agent_enabled && web_search_enabled,
            proposal_enabled,
        }
    }

    pub fn available_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        if self.agent_enabled {
            names.push(LIST_PROJECT_FILES.to_owned());
            if self.availability.probe {
                names.push(SEARCH_PROJECT.to_owned());
                names.push(INSPECT_SYMBOLS.to_owned());
            }
            names.push(READ_PROJECT_FILES.to_owned());
            if self.availability.git {
                names.push(GET_GIT_CONTEXT.to_owned());
            }
            if self.availability.diagnostics {
                names.push(GET_RUN_DIAGNOSTICS.to_owned());
            }
            if self.web_search_enabled {
                names.push("web_search".to_owned());
            }
        }
        if self.proposal_enabled {
            names.push(crate::changeset::schema::TOOL_NAME.to_owned());
        }
        names
    }

    pub fn allows(&self, name: &str) -> bool {
        self.available_names()
            .iter()
            .any(|available| available == name)
    }

    pub fn response_specs(&self, changeset: Value) -> Vec<Value> {
        if !self.agent_enabled {
            return self
                .proposal_enabled
                .then_some(changeset)
                .into_iter()
                .collect();
        }
        specs(changeset, self.availability)
    }

    pub fn web_search_enabled(&self) -> bool {
        self.web_search_enabled
    }
}

pub fn availability(db: &Db, root: &Path, project_id: i64) -> Availability {
    Availability {
        probe: Sidecar::locate().is_ok(),
        git: git2::Repository::open(root).is_ok(),
        diagnostics: db
            .with(|connection| runs::latest_for_project(connection, project_id))
            .ok()
            .flatten()
            .is_some(),
    }
}

pub fn is_local(name: &str) -> bool {
    matches!(
        name,
        LIST_PROJECT_FILES
            | SEARCH_PROJECT
            | INSPECT_SYMBOLS
            | READ_PROJECT_FILES
            | GET_GIT_CONTEXT
            | GET_RUN_DIAGNOSTICS
    )
}

pub fn supported_names() -> &'static str {
    "Only the available read-only project tools and terminal propose_changeset are supported"
}

pub fn specs(include_changeset: Value, available: Availability) -> Vec<Value> {
    let mut specs = vec![
        json!({"type":"function","name":LIST_PROJECT_FILES,"description":DESC_LIST_PROJECT_FILES,"strict":true,
          "parameters":{"type":"object","additionalProperties":false,"properties":{
            "path_prefix":{"type":["string","null"]},"query":{"type":["string","null"]},
            "extensions":{"type":["array","null"],"items":{"type":"string"}},"max_results":{"type":["integer","null"]}},
            "required":["path_prefix","query","extensions","max_results"]}}),
        json!({"type":"function","name":READ_PROJECT_FILES,"description":DESC_READ_PROJECT_FILES,"strict":true,
          "parameters":{"type":"object","additionalProperties":false,"properties":{
            "files":{"type":"array","minItems":1,"items":{"type":"object","additionalProperties":false,
              "properties":{"path":{"type":"string"},"start_line":{"type":["integer","null"]},"end_line":{"type":["integer","null"]}},
              "required":["path","start_line","end_line"]}}},"required":["files"]}}),
    ];
    if available.probe {
        specs.insert(1, json!({"type":"function","name":SEARCH_PROJECT,"description":DESC_SEARCH_PROJECT,"strict":true,
          "parameters":{"type":"object","additionalProperties":false,"properties":{
            "query":{"type":"string"},"path_prefix":{"type":["string","null"]},"max_results":{"type":["integer","null"]}},
            "required":["query","path_prefix","max_results"]}}));
        specs.insert(2, json!({"type":"function","name":INSPECT_SYMBOLS,"description":DESC_INSPECT_SYMBOLS,"strict":true,
          "parameters":{"type":"object","additionalProperties":false,"properties":{
            "files":{"type":"array","minItems":1,"items":{"type":"string"}},
            "symbol_query":{"type":["string","null"]},"max_symbols_per_file":{"type":["integer","null"]}},
            "required":["files","symbol_query","max_symbols_per_file"]}}));
    }
    if available.git {
        specs.push(json!({"type":"function","name":GET_GIT_CONTEXT,"description":DESC_GET_GIT_CONTEXT,"strict":true,
          "parameters":{"type":"object","additionalProperties":false,"properties":{
            "paths":{"type":"array","items":{"type":"string"}},"include_diff":{"type":"boolean"},
            "max_diff_chars":{"type":["integer","null"]}},"required":["paths","include_diff","max_diff_chars"]}}));
    }
    if available.diagnostics {
        specs.push(json!({"type":"function","name":GET_RUN_DIAGNOSTICS,"description":DESC_GET_RUN_DIAGNOSTICS,"strict":true,
          "parameters":{"type":"object","additionalProperties":false,"properties":{
            "run_id":{"type":["integer","null"]},"failed_only":{"type":"boolean"},
            "max_excerpt_chars":{"type":["integer","null"]}},"required":["run_id","failed_only","max_excerpt_chars"]}}));
    }
    specs.push(include_changeset);
    specs
}

/// Authoritative provider tool descriptions (V3 Phase 3). Each states purpose
/// and trigger, important return fields, whether content may be partial or
/// truncated, the stable error codes and how to recover, retry safety, and
/// mutation/side-effect status. These are single-source: `search_web` and
/// `propose_changeset` documentation live with their own definitions, and the
/// task prompts no longer restate per-tool routing.
pub const DESC_LIST_PROJECT_FILES: &str = "Purpose: list project-relative file paths with extension and byte size, without reading contents. Trigger: to discover layout or confirm a path before reading. Returns `files` ([{path, extension, sizeBytes}]), `withheld` (count hidden by exclusions/denylist), and `truncated`. Results are metadata only and may be truncated or withheld. Errors (recover by fixing the argument): `invalid_arguments` (query too long or bad extensions), `invalid_path` (path_prefix is not a directory). Read-only, no side effects; safe to retry, though an unchanged repeat returns nothing new.";

pub const DESC_SEARCH_PROJECT: &str = "Purpose: find relevant semantic code blocks by meaning, ranked. Trigger: before guessing which files contain an implementation. Returns `results` ([{path, start_line, end_line, rank, content}]) and `tokens`; content is a bounded excerpt, not whole files, and the set may be capped by max_results and the token budget. Error (recover by listing/reading directly): `discovery_unavailable` when the Probe sidecar is missing or times out. Read-only, no side effects; safe to retry, but do not repeat the same query unchanged.";

pub const DESC_INSPECT_SYMBOLS: &str = "Purpose: read compact function, class, type, and export signatures for known files. Trigger: when signatures and structure are enough and file bodies are not needed. Returns `files` ([{path, symbols:[{line, kind, name, signature}]}]) and `tokens`; signatures only, never bodies, and per-file symbols may be capped. Errors (recover by correcting input or reading instead): `invalid_arguments`, `invalid_path`, `discovery_unavailable` (Probe missing). Read-only, no side effects; safe to retry.";

pub const DESC_READ_PROJECT_FILES: &str = "Purpose: read exact source for a small bounded batch of known files, optionally by inclusive line range. Trigger: when you need precise content or patch anchors. Returns `files` (each {path, start_line, end_line, revision, content} on success) and `tokens`; a file may instead carry `error`: `denied` (excluded or denylisted) or `range_required` with `line_count` (too large — request a range). `revision` identifies the exact safe content; if the content is already present at the same revision the result is `already_in_context` instead of the body. Batch and range size are bounded. Argument errors: `invalid_path`, `invalid_arguments`. Read-only, no write occurs; safe to retry.";

pub const DESC_GET_GIT_CONTEXT: &str = "Purpose: read bounded Git working-tree status and, for explicitly named paths, optional unified diffs. Trigger: before editing paths that may hold uncommitted user work. Returns `branch`, `detached`, `head`, `changed` ([{path, status}]) with `changedTruncated`, and `diffs` ([{path, patch, truncated}]) with an overall `truncated`; diffs are capped by max_diff_chars. Error (recover by correcting the path): `invalid_path`. Read-only; never mutates Git; safe to retry.";

pub const DESC_GET_RUN_DIAGNOSTICS: &str = "Purpose: read the persisted diagnostics for the latest or a selected run. Trigger: when a run failure is relevant to the task. Returns `runId`, `status`, `attemptsUsed`/`attemptsLimit`, `costUsd`, `paths`, and `steps` ([{attempt, stage, status, exitCode, durationMs, excerpt, truncated}]); only bounded persisted excerpts are returned, never full log files or their paths, and excerpts may be truncated. Error (recover by omitting run_id for the latest run): `run_not_found`. Read-only; never executes or controls a run; safe to retry.";

#[derive(Debug)]
pub struct ToolOutput {
    pub provider_output: String,
    pub result_meta: Value,
    pub tokens: i64,
}

#[derive(Deserialize)]
struct ListArgs {
    path_prefix: Option<String>,
    query: Option<String>,
    extensions: Option<Vec<String>>,
    max_results: Option<i64>,
}
#[derive(Deserialize)]
struct SearchArgs {
    query: String,
    path_prefix: Option<String>,
    max_results: Option<i64>,
}
#[derive(Deserialize)]
struct SymbolsArgs {
    files: Vec<String>,
    symbol_query: Option<String>,
    max_symbols_per_file: Option<i64>,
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
#[derive(Deserialize)]
struct GitArgs {
    paths: Vec<String>,
    include_diff: bool,
    max_diff_chars: Option<i64>,
}
#[derive(Deserialize)]
struct DiagnosticsArgs {
    run_id: Option<i64>,
    failed_only: bool,
    max_excerpt_chars: Option<i64>,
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
    pub max_excerpt_chars: i64,
    /// Request-local revisions already present in the model's context — seeded
    /// from the prompt bundle's evidence and grown as reads return new content
    /// (V3 Phase 3 dedupe/freshness). Never cached across turns. A `Mutex`
    /// (not `RefCell`) so the agent future stays `Send`; the guard is never
    /// held across an await.
    pub seen_revisions: &'a Mutex<HashSet<String>>,
}

/// The freshness key for a piece of file evidence: path, optional inclusive
/// range, and content revision. An identical key already in context means the
/// body does not need to be returned again; a changed revision is a new key
/// and therefore new evidence.
pub fn revision_key(path: &str, range: Option<(i64, i64)>, revision: &str) -> String {
    match range {
        Some((start, end)) => format!("{path}@{start}-{end}#{revision}"),
        None => format!("{path}@full#{revision}"),
    }
}

/// Seeds the request-local revision set from the seed evidence already placed
/// in the prompt bundle, so a tool read of the same path/range/revision is
/// recognised as already in context (V3 Phase 3). Whole-file seed blocks are
/// keyed as full-file; range blocks keep their range.
pub fn seed_revisions(req: &crate::model::ChatRequest) -> Mutex<HashSet<String>> {
    let mut set = HashSet::new();
    for message in req.evidence_messages() {
        let content = &message.content;
        if content.get("type").and_then(Value::as_str) != Some("project_file") {
            continue;
        }
        let (Some(path), Some(revision)) = (
            content.get("path").and_then(Value::as_str),
            content.get("revision").and_then(Value::as_str),
        ) else {
            continue;
        };
        let range = content
            .get("lineRange")
            .and_then(|value| Some((value.get("start")?.as_i64()?, value.get("end")?.as_i64()?)));
        set.insert(revision_key(path, range, revision));
    }
    Mutex::new(set)
}

impl ToolExecution<'_> {
    pub async fn execute(&self, name: &str, arguments: &str) -> Result<ToolOutput, String> {
        match name {
            LIST_PROJECT_FILES => self.list(arguments),
            SEARCH_PROJECT => self.search(arguments).await,
            INSPECT_SYMBOLS => self.symbols(arguments).await,
            READ_PROJECT_FILES => self.read(arguments),
            GET_GIT_CONTEXT => self.git(arguments),
            GET_RUN_DIAGNOSTICS => self.diagnostics(arguments),
            _ => Err(format!("unknown local tool `{name}`")),
        }
    }

    fn list(&self, arguments: &str) -> Result<ToolOutput, String> {
        let args: ListArgs = parse_args(arguments)?;
        let prefix = clean_optional(args.path_prefix)
            .map(|prefix| -> Result<String, String> {
                let resolved = paths::resolve(self.root, &prefix).map_err(|e| e.to_string())?;
                if !resolved.absolute.is_dir() {
                    return Err("path_prefix must name an existing project directory".into());
                }
                Ok(resolved.relative)
            })
            .transpose()?;
        let query = clean_optional(args.query).unwrap_or_default();
        if query.chars().count() > 500 {
            return Err("query must contain at most 500 characters".into());
        }
        let extensions = args.extensions.unwrap_or_default();
        if extensions.len() > MAX_EXTENSIONS
            || extensions.iter().any(|value| {
                let value = value.trim().trim_start_matches('.');
                value.is_empty()
                    || value.len() > 20
                    || !value
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '#')
            })
        {
            return Err("extensions must contain at most 20 simple extension names".into());
        }
        let requested = args.max_results.unwrap_or(80).clamp(1, MAX_LIST_RESULTS) as usize;
        let candidates = list_project_file_metadata(
            self.root,
            &query,
            prefix.as_deref(),
            &extensions,
            requested.saturating_add(1),
        );
        let (excludes, denies) = self.rules()?;
        let mut files = Vec::new();
        let mut withheld = 0usize;
        let mut truncated = candidates.len() > requested;
        for file in candidates.into_iter().take(requested) {
            if file.denylist_pattern.is_some()
                || denied(&file.path, "", &excludes, &denies).is_some()
            {
                withheld += 1;
                continue;
            }
            let candidate =
                json!({"path":file.path,"extension":file.extension,"sizeBytes":file.size_bytes});
            let mut next_files = files.clone();
            next_files.push(candidate.clone());
            let next_tokens = estimate_tokens(&json!({"files":next_files}).to_string());
            if next_tokens > self.remaining_tokens {
                truncated = true;
                break;
            }
            files.push(candidate);
        }
        let value = json!({"files":files,"withheld":withheld,"truncated":truncated});
        output(
            value,
            json!({"count":files.len(),"withheld":withheld,"truncated":truncated}),
        )
    }

    async fn search(&self, arguments: &str) -> Result<ToolOutput, String> {
        let args: SearchArgs = parse_args(arguments)?;
        let query = args.query.trim();
        if query.is_empty() || query.chars().count() > 500 {
            return Err("query must contain 1–500 characters".into());
        }
        let prefix = args
            .path_prefix
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .map(|prefix| -> Result<String, String> {
                let resolved = paths::resolve(self.root, &prefix).map_err(|e| e.to_string())?;
                if !resolved.absolute.is_dir() {
                    return Err("path_prefix must name an existing project directory".into());
                }
                Ok(resolved.relative)
            })
            .transpose()?;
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
            .map_err(|e| format!("discovery_unavailable: {e}"))?;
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
            if prefix
                .as_deref()
                .is_some_and(|p| relative != p && !relative.starts_with(&format!("{p}/")))
            {
                continue;
            }
            let mut selection = self.selection(&relative, SelectionSource::AgentSearch);
            selection.rank_score = Some(hit.score);
            if let Some((reason, pattern)) = denied(&relative, &hit.code, &excludes, &denies) {
                selection.excluded_reason = Some(reason);
                selection.denylist_pattern = pattern.as_deref();
                self.record(&selection)?;
                continue;
            }
            let hit_tokens = estimate_tokens(&hit.code);
            selection.token_count = hit_tokens;
            if tokens + hit_tokens > self.remaining_tokens {
                selection.excluded_reason = Some(ExcludedReason::OverTokenLimit);
                self.record(&selection)?;
                continue;
            }
            tokens += hit_tokens;
            selection.included = true;
            self.record(&selection)?;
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

    async fn symbols(&self, arguments: &str) -> Result<ToolOutput, String> {
        let args: SymbolsArgs = parse_args(arguments)?;
        if args.files.is_empty() || args.files.len() > self.max_files as usize {
            return Err(format!("files must contain 1–{} entries", self.max_files));
        }
        let query = clean_optional(args.symbol_query)
            .unwrap_or_default()
            .to_ascii_lowercase();
        if query.chars().count() > 200 {
            return Err("symbol_query must contain at most 200 characters".into());
        }
        let cap = args
            .max_symbols_per_file
            .unwrap_or(40)
            .clamp(1, MAX_SYMBOLS_PER_FILE) as usize;
        let (excludes, denies) = self.rules()?;
        let mut allowed = Vec::new();
        for raw in args.files {
            let resolved = paths::resolve(self.root, &raw).map_err(|e| e.to_string())?;
            if !resolved.absolute.is_file() {
                return Err(format!("{} is not a readable file", resolved.relative));
            }
            let content = std::fs::read_to_string(&resolved.absolute)
                .map_err(|e| format!("{}: {e}", resolved.relative))?;
            let mut selection = self.selection(&resolved.relative, SelectionSource::AgentSymbols);
            if let Some((reason, pattern)) =
                denied(&resolved.relative, &content, &excludes, &denies)
            {
                selection.excluded_reason = Some(reason);
                selection.denylist_pattern = pattern.as_deref();
                self.record(&selection)?;
                continue;
            }
            allowed.push(resolved.relative);
        }
        if allowed.is_empty() {
            return output(json!({"files":[]}), json!({"count":0,"fileCount":0}));
        }
        let sidecar = Sidecar::locate().map_err(|e| format!("discovery_unavailable: {e}"))?;
        let listed = sidecar
            .symbols(
                self.root,
                &allowed,
                Duration::from_secs(self.timeout_seconds.max(1) as u64),
            )
            .await
            .map_err(|e| format!("discovery_unavailable: {e}"))?;
        let mut files = Vec::new();
        let mut total = 0usize;
        let mut tokens = 0i64;
        for file in listed {
            let Some(relative) = relative_path(self.root, &file.file) else {
                continue;
            };
            if !allowed.contains(&relative) {
                continue;
            }
            let mut symbols = file
                .symbols
                .into_iter()
                .filter(|symbol| {
                    query.is_empty()
                        || format!("{} {} {}", symbol.kind, symbol.name, symbol.signature)
                            .to_ascii_lowercase()
                            .contains(&query)
                })
                .collect::<Vec<_>>();
            symbols.sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.name.cmp(&b.name)));
            let symbols=symbols.into_iter().take(cap).map(|symbol|json!({"line":symbol.line,"kind":symbol.kind,"name":symbol.name,"signature":symbol.signature})).collect::<Vec<_>>();
            let section = json!({"path":relative,"symbols":symbols});
            let section_tokens = estimate_tokens(&section.to_string());
            let mut selection = self.selection(&relative, SelectionSource::AgentSymbols);
            selection.token_count = section_tokens;
            if tokens + section_tokens > self.remaining_tokens {
                selection.excluded_reason = Some(ExcludedReason::OverTokenLimit);
                self.record(&selection)?;
                continue;
            }
            tokens += section_tokens;
            selection.included = true;
            self.record(&selection)?;
            total += symbols.len();
            files.push(section);
        }
        let value = json!({"files":files,"tokens":tokens});
        Ok(ToolOutput {
            provider_output: value.to_string(),
            result_meta: json!({"count":total,"fileCount":files.len(),"tokens":tokens}),
            tokens,
        })
    }

    fn read(&self, arguments: &str) -> Result<ToolOutput, String> {
        let args: ReadArgs = parse_args(arguments)?;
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
            let mut selection = self.selection(&resolved.relative, SelectionSource::AgentRead);
            let content = std::fs::read_to_string(&resolved.absolute)
                .map_err(|error| format!("{}: {error}", resolved.relative))?;
            if let Some((reason, pattern)) =
                denied(&resolved.relative, &content, &excludes, &denies)
            {
                selection.excluded_reason = Some(reason);
                selection.denylist_pattern = pattern.as_deref();
                self.record(&selection)?;
                results.push(json!({"path":resolved.relative,"error":"denied"}));
                continue;
            }
            let lines: Vec<&str> = content.lines().collect();
            let(start,end)=match(requested.start_line,requested.end_line){(None,None)=>(1,lines.len().max(1)as i64),(Some(s),Some(e))if s>0&&e>=s&&e-s<800=>(s,e),_=>return Err("line ranges must provide ordered start_line/end_line and span at most 800 lines".into())};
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
                self.record(&selection)?;
                results.push(json!({"path":resolved.relative,"error":"range_required","line_count":lines.len()}));
                continue;
            }
            let revision = crate::model::prompt::content_revision(&content);
            // Dedupe/freshness: if this exact path+range is already present at
            // the same revision (seed context or a prior read this turn), return
            // a compact marker instead of the body. A changed revision is a new
            // key and is returned as fresh evidence.
            let key = revision_key(&resolved.relative, Some((start, end)), &revision);
            let already_present = self
                .seen_revisions
                .lock()
                .map(|set| set.contains(&key))
                .unwrap_or(false);
            if already_present {
                selection.included = true;
                self.record(&selection)?;
                results.push(json!({"path":resolved.relative,"start_line":start,"end_line":end,"revision":revision,"already_in_context":true}));
                continue;
            }
            tokens += file_tokens;
            selection.included = true;
            self.record(&selection)?;
            if let Ok(mut set) = self.seen_revisions.lock() {
                set.insert(key);
            }
            paths_meta.push(resolved.relative.clone());
            results.push(json!({"path":resolved.relative,"start_line":start,"end_line":end,"revision":revision,"content":selected}));
        }
        let value = json!({"files":results,"tokens":tokens});
        Ok(ToolOutput {
            provider_output: value.to_string(),
            result_meta: json!({"paths":paths_meta,"count":paths_meta.len(),"tokens":tokens}),
            tokens,
        })
    }

    fn git(&self, arguments: &str) -> Result<ToolOutput, String> {
        let args: GitArgs = parse_args(arguments)?;
        if args.paths.len() > self.max_files as usize {
            return Err(format!(
                "paths may contain at most {} entries",
                self.max_files
            ));
        }
        if args.include_diff && args.paths.is_empty() {
            return Err("include_diff requires at least one explicit path".into());
        }
        let snapshot = git_context::snapshot(self.root)?;
        let (excludes, denies) = self.rules()?;
        let changed_limit = self.max_results.clamp(1, MAX_LIST_RESULTS) as usize;
        let mut changed = snapshot
            .changed
            .into_iter()
            .filter(|item| {
                paths::resolve(self.root, &item.path).is_ok()
                    && denied(&item.path, "", &excludes, &denies).is_none()
            })
            .collect::<Vec<_>>();
        let changed_truncated = changed.len() > changed_limit;
        changed.truncate(changed_limit);
        let max_chars = args
            .max_diff_chars
            .unwrap_or(8_000)
            .clamp(1, self.max_excerpt_chars.max(1))
            .min(self.remaining_tokens.saturating_mul(4).max(1)) as usize;
        let mut diffs = Vec::new();
        let mut used = 0usize;
        let mut truncated = false;
        for raw in args.paths {
            let resolved = paths::resolve(self.root, &raw).map_err(|e| e.to_string())?;
            let relative = resolved.relative;
            if denied(&relative, "", &excludes, &denies).is_some() {
                continue;
            }
            if !args.include_diff {
                continue;
            }
            let patch = git_context::diff_for_path(self.root, &relative)?;
            if patch.is_empty() {
                continue;
            }
            if denied(&relative, &patch, &excludes, &denies).is_some() {
                let mut selection = self.selection(&relative, SelectionSource::AgentGit);
                selection.excluded_reason = Some(ExcludedReason::Denylisted);
                self.record(&selection)?;
                continue;
            }
            let remaining = max_chars.saturating_sub(used);
            if remaining == 0 {
                truncated = true;
                break;
            }
            let (patch, cut) = truncate_chars(&patch, remaining);
            truncated |= cut;
            used += patch.chars().count();
            let mut selection = self.selection(&relative, SelectionSource::AgentGit);
            selection.included = true;
            selection.token_count = estimate_tokens(&patch);
            self.record(&selection)?;
            diffs.push(json!({"path":relative,"patch":patch,"truncated":cut}));
            if cut {
                break;
            }
        }
        let value = json!({"branch":snapshot.branch,"detached":snapshot.detached,"head":snapshot.head,"changed":changed,"changedTruncated":changed_truncated,"diffs":diffs,"truncated":truncated});
        let tokens = estimate_tokens(&value.to_string());
        Ok(ToolOutput {
            provider_output: value.to_string(),
            result_meta: json!({"branch":snapshot.branch,"changedCount":changed.len(),"diffCount":diffs.len(),"truncated":truncated,"tokens":tokens}),
            tokens,
        })
    }

    fn diagnostics(&self, arguments: &str) -> Result<ToolOutput, String> {
        let args: DiagnosticsArgs = parse_args(arguments)?;
        let run = self
            .db
            .with(|connection| match args.run_id {
                Some(id) => runs::get_for_project(connection, self.project_id, id),
                None => runs::latest_for_project(connection, self.project_id),
            })
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "run not found for this project".to_owned())?;
        let steps = self
            .db
            .with(|connection| runs::list_steps(connection, run.id))
            .map_err(|e| e.to_string())?;
        let edits = self
            .db
            .with(|connection| store_changesets::list_edits(connection, run.changeset_id))
            .map_err(|e| e.to_string())?;
        let (excludes, denies) = self.rules()?;
        let paths = edits
            .into_iter()
            .map(|edit| edit.path)
            .filter(|path| {
                paths::resolve(self.root, path).is_ok()
                    && denied(path, "", &excludes, &denies).is_none()
            })
            .take(self.max_files.max(1) as usize)
            .collect::<Vec<_>>();
        let selected = if args.failed_only {
            steps
                .into_iter()
                .rev()
                .find(|step| step.status == runs::StepStatus::Failed)
                .into_iter()
                .collect::<Vec<_>>()
        } else {
            steps
        };
        let ceiling = args
            .max_excerpt_chars
            .unwrap_or(8_000)
            .clamp(1, self.max_excerpt_chars.max(1))
            .min(self.remaining_tokens.saturating_mul(4).max(1)) as usize;
        let mut remaining = ceiling;
        let mut step_values = Vec::new();
        let mut failed_stage = None;
        for step in selected {
            if step.status == runs::StepStatus::Failed {
                failed_stage = Some(step.stage.as_str().to_owned());
            }
            let redacted = secrets::redact(step.output_excerpt.as_deref().unwrap_or_default());
            let (excerpt, cut) = truncate_chars(&redacted, remaining);
            remaining = remaining.saturating_sub(excerpt.chars().count());
            step_values.push(json!({"attempt":step.attempt,"stage":step.stage,"status":step.status,"exitCode":step.exit_code,"durationMs":step.duration_ms,"excerpt":excerpt,"truncated":cut}));
            if remaining == 0 {
                break;
            }
        }
        let value = json!({"runId":run.id,"status":run.status,"attemptsUsed":run.attempts_used,"attemptsLimit":run.attempts_limit,"costUsd":run.cost_usd_total,"paths":paths,"steps":step_values});
        let tokens = estimate_tokens(&value.to_string());
        Ok(ToolOutput {
            provider_output: value.to_string(),
            result_meta: json!({"runId":run.id,"failedStage":failed_stage,"count":step_values.len(),"tokens":tokens}),
            tokens,
        })
    }

    fn selection<'a>(&self, path: &'a str, source: SelectionSource) -> NewSelection<'a> {
        NewSelection {
            conversation_id: self.conversation_id,
            message_id: self.message_id,
            run_id: self.run_id,
            attempt: self.attempt,
            path,
            source,
            rank_score: None,
            token_count: 0,
            included: false,
            excluded_reason: None,
            denylist_pattern: None,
        }
    }
    fn record(&self, selection: &NewSelection<'_>) -> Result<(), String> {
        self.db
            .with(|connection| store_context::record_selection(connection, selection))
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    fn rules(&self) -> Result<(Vec<String>, Vec<String>), String> {
        let excludes = self
            .db
            .with(|connection| {
                store_context::list_rules_by_kind(connection, self.project_id, RuleKind::Exclude)
            })
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|rule| rule.pattern)
            .collect();
        let denies = self
            .db
            .with(|connection| {
                store_context::list_rules_by_kind(connection, self.project_id, RuleKind::Deny)
            })
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|rule| rule.pattern)
            .collect();
        Ok((excludes, denies))
    }
}

fn parse_args<T: for<'de> Deserialize<'de>>(arguments: &str) -> Result<T, String> {
    serde_json::from_str(arguments).map_err(|e| format!("invalid arguments: {e}"))
}
fn clean_optional(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}
fn output(value: Value, mut meta: Value) -> Result<ToolOutput, String> {
    let provider_output = value.to_string();
    let tokens = estimate_tokens(&provider_output);
    if let Some(object) = meta.as_object_mut() {
        object.insert("tokens".into(), json!(tokens));
    }
    Ok(ToolOutput {
        provider_output,
        result_meta: meta,
        tokens,
    })
}
fn truncate_chars(value: &str, max_chars: usize) -> (String, bool) {
    if value.chars().count() <= max_chars {
        return (value.to_owned(), false);
    }
    let mut result = value.chars().take(max_chars).collect::<String>();
    result.push_str("\n... truncated ...");
    (result, true)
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
        .filter(|resolved| resolved.absolute.is_file())
        .map(|resolved| resolved.relative)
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
