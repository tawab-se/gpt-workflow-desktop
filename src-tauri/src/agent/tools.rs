//! Strict, read-only local Agent tools. Every path and content result passes
//! project-root, exclusion, denylist, token, and audit gates before dispatch.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use futures_util::StreamExt;
use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use regex::RegexBuilder;
use serde::Deserialize;
use serde_json::{json, Value};

use super::proposal::{ProposalWorkspace, MAX_DRAFT_DIFF_CHARS};
use crate::changeset::paths;
use crate::changeset::schema::{Changeset, Edit, ProposalSubmission};
use crate::context::{
    denylist, git_context,
    pins::{estimate_tokens, list_project_file_metadata, ProjectFileMetadata},
    sidecar::Sidecar,
};
use crate::model::prompt::content_revision;
use crate::secrets;
use crate::store::context::{ExcludedReason, NewSelection, RuleKind, SelectionSource};
use crate::store::messages::{self, Role};
use crate::store::projects::Stage;
use crate::store::{changesets as store_changesets, context as store_context, runs, Db};

pub const LIST_PROJECT_FILES: &str = "list_project_files";
pub const SEARCH_PROJECT: &str = "search_project";
pub const INSPECT_SYMBOLS: &str = "inspect_symbols";
pub const READ_PROJECT_FILES: &str = "read_project_files";
pub const GET_GIT_CONTEXT: &str = "get_git_context";
pub const GET_RUN_DIAGNOSTICS: &str = "get_run_diagnostics";
pub const INSPECT_PROJECT_PATHS: &str = "inspect_project_paths";
pub const SEARCH_PROJECT_TEXT: &str = "search_project_text";
pub const APPLY_PATCH_TO_PROPOSAL: &str = "apply_patch_to_proposal";
pub const INSPECT_PROPOSAL: &str = "inspect_proposal";
pub const UPDATE_PLAN: &str = "update_plan";
pub const REQUEST_USER_INPUT: &str = "request_user_input";
pub const GET_CONTEXT_REMAINING: &str = "get_context_remaining";
pub const VERIFY_PROPOSAL: &str = "verify_proposal";
/// The four single-purpose edit tools, declared in `tools.json`. An operation
/// is chosen by picking one of these, never by a tag inside a union.
pub const CREATE_FILE: &str = "create_file";
pub const PATCH_FILE: &str = "patch_file";
pub const REPLACE_FILE: &str = "replace_file";
pub const DELETE_FILE: &str = "delete_file";
pub const EDIT_TOOLS: [&str; 4] = [CREATE_FILE, PATCH_FILE, REPLACE_FILE, DELETE_FILE];
pub const GET_PROJECT_OVERVIEW: &str = "get_project_overview";
pub const LIST_PROJECT_COMMANDS: &str = "list_project_commands";
pub const FETCH_URL: &str = "fetch_url";
/// Tools whose schema, description, and roster line all come from
/// `tools.json`. Everything else is still declared inline below.
pub const DECLARED_TOOLS: [&str; 7] = [
    GET_PROJECT_OVERVIEW,
    LIST_PROJECT_COMMANDS,
    FETCH_URL,
    CREATE_FILE,
    PATCH_FILE,
    REPLACE_FILE,
    DELETE_FILE,
];

/// The most of a fetched page that is ever held in memory. Enforced against
/// the stated length and again as the bytes arrive, so a server that lies
/// about `Content-Length` cannot get past it.
const MAX_FETCH_BYTES: usize = 8 * 1024 * 1024;

const MAX_LIST_RESULTS: i64 = 200;
const MAX_EXTENSIONS: usize = 20;
const MAX_SYMBOLS_PER_FILE: i64 = 100;
const MAX_TEXT_QUERY_CHARS: usize = 500;
const MAX_REGEX_CHARS: usize = 1_000;
const MAX_TEXT_SEARCH_FILES: usize = 5_000;
const MAX_TEXT_SEARCH_BYTES: usize = 16 * 1024 * 1024;
const MAX_CONTEXT_LINES: i64 = 5;
const MAX_PLAN_STEPS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolAuthority {
    ReadProject,
    ReadExternal,
    MutateProposalOverlay,
    ControlTurn,
    /// Runs the project's own saved build or test command against the draft in
    /// an isolated export. It is the only authority that starts a process, and
    /// it still may not choose one: the model names a stage, never a command.
    VerifyProposal,
    FinalizeProposal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetClass {
    Metadata,
    Content,
    Hosted,
    Terminal,
}

#[derive(Debug, Clone, Copy)]
pub struct ToolDefinition {
    pub name: &'static str,
    pub authority: ToolAuthority,
    pub budget_class: BudgetClass,
    pub audit_content: bool,
}

pub const TOOL_CATALOG: &[ToolDefinition] = &[
    definition(
        LIST_PROJECT_FILES,
        ToolAuthority::ReadProject,
        BudgetClass::Metadata,
    ),
    definition(
        SEARCH_PROJECT,
        ToolAuthority::ReadProject,
        BudgetClass::Content,
    ),
    definition(
        INSPECT_SYMBOLS,
        ToolAuthority::ReadProject,
        BudgetClass::Content,
    ),
    definition(
        READ_PROJECT_FILES,
        ToolAuthority::ReadProject,
        BudgetClass::Content,
    ),
    definition(
        GET_GIT_CONTEXT,
        ToolAuthority::ReadProject,
        BudgetClass::Content,
    ),
    definition(
        GET_RUN_DIAGNOSTICS,
        ToolAuthority::ReadProject,
        BudgetClass::Content,
    ),
    definition(
        INSPECT_PROJECT_PATHS,
        ToolAuthority::ReadProject,
        BudgetClass::Metadata,
    ),
    definition(
        SEARCH_PROJECT_TEXT,
        ToolAuthority::ReadProject,
        BudgetClass::Content,
    ),
    definition(
        APPLY_PATCH_TO_PROPOSAL,
        ToolAuthority::MutateProposalOverlay,
        BudgetClass::Metadata,
    ),
    definition(
        INSPECT_PROPOSAL,
        ToolAuthority::ReadProject,
        BudgetClass::Content,
    ),
    definition(
        UPDATE_PLAN,
        ToolAuthority::ControlTurn,
        BudgetClass::Metadata,
    ),
    definition(
        REQUEST_USER_INPUT,
        ToolAuthority::ControlTurn,
        BudgetClass::Metadata,
    ),
    definition(
        GET_CONTEXT_REMAINING,
        ToolAuthority::ControlTurn,
        BudgetClass::Metadata,
    ),
    definition(
        GET_PROJECT_OVERVIEW,
        ToolAuthority::ReadProject,
        BudgetClass::Content,
    ),
    definition(
        LIST_PROJECT_COMMANDS,
        ToolAuthority::ReadProject,
        BudgetClass::Metadata,
    ),
    definition(FETCH_URL, ToolAuthority::ReadExternal, BudgetClass::Hosted),
    definition(
        CREATE_FILE,
        ToolAuthority::MutateProposalOverlay,
        BudgetClass::Metadata,
    ),
    definition(
        PATCH_FILE,
        ToolAuthority::MutateProposalOverlay,
        BudgetClass::Metadata,
    ),
    definition(
        REPLACE_FILE,
        ToolAuthority::MutateProposalOverlay,
        BudgetClass::Metadata,
    ),
    definition(
        DELETE_FILE,
        ToolAuthority::MutateProposalOverlay,
        BudgetClass::Metadata,
    ),
    definition(
        VERIFY_PROPOSAL,
        ToolAuthority::VerifyProposal,
        BudgetClass::Terminal,
    ),
    definition(
        "web_search",
        ToolAuthority::ReadExternal,
        BudgetClass::Hosted,
    ),
    definition(
        crate::changeset::schema::TOOL_NAME,
        ToolAuthority::FinalizeProposal,
        BudgetClass::Terminal,
    ),
];

const fn definition(
    name: &'static str,
    authority: ToolAuthority,
    budget_class: BudgetClass,
) -> ToolDefinition {
    ToolDefinition {
        name,
        authority,
        budget_class,
        audit_content: false,
    }
}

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
    interactive: bool,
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
            interactive: false,
        }
    }

    pub fn for_request(
        db: &Db,
        root: &Path,
        project_id: i64,
        agent_enabled: bool,
        web_search_enabled: bool,
        proposal_enabled: bool,
        interactive: bool,
    ) -> Self {
        Self::from_parts(
            availability(db, root, project_id),
            agent_enabled,
            web_search_enabled,
            proposal_enabled,
            interactive,
        )
    }

    /// The registry for an already-resolved environment. Separated from
    /// `for_request` so gating can be reasoned about — and tested — without a
    /// database or a repository on disk.
    pub fn from_parts(
        availability: Availability,
        agent_enabled: bool,
        web_search_enabled: bool,
        proposal_enabled: bool,
        interactive: bool,
    ) -> Self {
        Self {
            availability,
            agent_enabled,
            web_search_enabled: agent_enabled && web_search_enabled,
            proposal_enabled,
            interactive,
        }
    }

    pub fn available_names(&self) -> Vec<String> {
        TOOL_CATALOG
            .iter()
            .filter(|definition| self.definition_enabled(definition))
            .map(|definition| definition.name.to_owned())
            .collect()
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
        let mut specs = specs(
            changeset,
            self.availability,
            self.interactive,
            self.proposal_enabled,
        );
        // `fetch_url` rides the same external-access gate as hosted web search:
        // both reach outside the project, and one switch governs that.
        if self.web_search_enabled {
            if let Some(tool) = super::catalog::find(FETCH_URL) {
                specs.push(super::catalog::spec(tool));
            }
        }
        specs
    }

    pub fn web_search_enabled(&self) -> bool {
        self.web_search_enabled
    }

    fn definition_enabled(&self, definition: &ToolDefinition) -> bool {
        match definition.authority {
            ToolAuthority::FinalizeProposal => self.proposal_enabled,
            ToolAuthority::ReadExternal => self.agent_enabled && self.web_search_enabled,
            _ if !self.agent_enabled => false,
            _ => match definition.name {
                SEARCH_PROJECT | INSPECT_SYMBOLS => self.availability.probe,
                GET_GIT_CONTEXT => self.availability.git,
                GET_RUN_DIAGNOSTICS => self.availability.diagnostics,
                REQUEST_USER_INPUT => self.interactive,
                APPLY_PATCH_TO_PROPOSAL | INSPECT_PROPOSAL => self.proposal_enabled,
                name if EDIT_TOOLS.contains(&name) => self.proposal_enabled,
                GET_PROJECT_OVERVIEW | LIST_PROJECT_COMMANDS => true,
                // Needs a draft to rehearse and a committed tree to export.
                VERIFY_PROPOSAL => self.proposal_enabled && self.availability.git,
                _ => true,
            },
        }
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

/// Whether a tool can run alongside its neighbours in the same round.
///
/// Only the ones that read: reading files, searching, inspecting symbols or
/// paths, git context, run diagnostics, the project overview, a URL fetch.
/// They touch nothing the round shares, so four reads in one round can be four
/// reads at once instead of four round trips of one.
///
/// Everything else runs alone and in order. Draft edits must apply in the
/// order the model wrote them, verification runs a command, and a question to
/// the user blocks the turn — none of those are safe to interleave, and none
/// of them is what a round spends its time on anyway.
pub fn is_parallel_safe(name: &str) -> bool {
    TOOL_CATALOG
        .iter()
        .find(|definition| definition.name == name)
        .is_some_and(|definition| {
            matches!(
                definition.authority,
                ToolAuthority::ReadProject | ToolAuthority::ReadExternal
            )
        })
}

/// Whether this harness is the one that runs the tool.
///
/// Two tools in the catalog are not ours to run: `web_search` is executed by
/// the provider, and `propose_changeset` ends the turn rather than producing a
/// result. Everything else — `fetch_url` included — is dispatched by
/// `ToolExecution::execute`.
///
/// This used to exclude the whole `ReadExternal` authority, which swept up
/// `fetch_url` along with `web_search`. The tool was still offered to the
/// model whenever external access was on, so calling it came back
/// `unsupported_tool`, and calling it twice ended the turn — a tool that was
/// advertised, implemented, and impossible to use.
pub fn is_local(name: &str) -> bool {
    TOOL_CATALOG.iter().any(|definition| {
        definition.name == name
            && name != "web_search"
            && definition.authority != ToolAuthority::FinalizeProposal
    })
}

pub fn supported_names() -> &'static str {
    "Only tools selected by the active DevAssist capability registry are supported"
}

pub fn specs(
    include_changeset: Value,
    available: Availability,
    interactive: bool,
    proposal_enabled: bool,
) -> Vec<Value> {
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
    for name in [GET_PROJECT_OVERVIEW, LIST_PROJECT_COMMANDS] {
        if let Some(tool) = super::catalog::find(name) {
            specs.push(super::catalog::spec(tool));
        }
    }
    specs.push(json!({"type":"function","name":INSPECT_PROJECT_PATHS,"description":DESC_INSPECT_PROJECT_PATHS,"strict":true,
      "parameters":{"type":"object","additionalProperties":false,"properties":{
        "paths":{"type":"array","minItems":1,"items":{"type":"object","additionalProperties":false,
          "properties":{"path":{"type":"string"},"intended_operation":{"type":["string","null"],"enum":["create","replace","patch","delete",null]}},
          "required":["path","intended_operation"]}}},"required":["paths"]}}));
    specs.push(json!({"type":"function","name":SEARCH_PROJECT_TEXT,"description":DESC_SEARCH_PROJECT_TEXT,"strict":true,
      "parameters":{"type":"object","additionalProperties":false,"properties":{
        "query":{"type":"string"},"mode":{"type":"string","enum":["literal","regex"]},
        "path_prefix":{"type":["string","null"]},"include_globs":{"type":"array","items":{"type":"string"},"maxItems":20},
        "case_sensitive":{"type":"boolean"},"context_lines":{"type":"integer","minimum":0,"maximum":5},"max_results":{"type":"integer","minimum":1,"maximum":200}},
        "required":["query","mode","path_prefix","include_globs","case_sensitive","context_lines","max_results"]}}));
    specs.push(json!({"type":"function","name":UPDATE_PLAN,"description":DESC_UPDATE_PLAN,"strict":true,
      "parameters":{"type":"object","additionalProperties":false,"properties":{
        "explanation":{"type":["string","null"]},"steps":{"type":"array","minItems":1,"maxItems":10,
          "items":{"type":"object","additionalProperties":false,"properties":{
            "step":{"type":"string"},"status":{"type":"string","enum":["pending","in_progress","completed"]}},
            "required":["step","status"]}}},"required":["explanation","steps"]}}));
    specs.push(json!({"type":"function","name":GET_CONTEXT_REMAINING,"description":DESC_GET_CONTEXT_REMAINING,"strict":true,
      "parameters":{"type":"object","additionalProperties":false,"properties":{},"required":[]}}));
    if interactive {
        specs.push(json!({"type":"function","name":REQUEST_USER_INPUT,"description":DESC_REQUEST_USER_INPUT,"strict":true,
          "parameters":{"type":"object","additionalProperties":false,"properties":{
            "question":{"type":"string"},"options":{"type":"array","maxItems":3,"items":{"type":"object","additionalProperties":false,
              "properties":{"label":{"type":"string"},"description":{"type":"string"}},"required":["label","description"]}}},
            "required":["question","options"]}}));
    }
    if proposal_enabled {
        specs.push(json!({"type":"function","name":APPLY_PATCH_TO_PROPOSAL,"description":DESC_APPLY_PATCH_TO_PROPOSAL,"strict":true,
          "parameters":{"type":"object","additionalProperties":false,"properties":{
            "summary":{"type":"string"},"edits":crate::changeset::schema::json_schema()["properties"]["edits"].clone()},
            "required":["summary","edits"]}}));
        specs.push(json!({"type":"function","name":INSPECT_PROPOSAL,"description":DESC_INSPECT_PROPOSAL,"strict":true,
          "parameters":{"type":"object","additionalProperties":false,"properties":{
            "paths":{"type":"array","items":{"type":"string"}},"include_diff":{"type":"boolean"},"max_diff_chars":{"type":"integer"}},
            "required":["paths","include_diff","max_diff_chars"]}}));
        for name in EDIT_TOOLS {
            if let Some(tool) = super::catalog::find(name) {
                specs.push(super::catalog::spec(tool));
            }
        }
        if available.git {
            specs.push(json!({"type":"function","name":VERIFY_PROPOSAL,"description":DESC_VERIFY_PROPOSAL,"strict":true,
              "parameters":{"type":"object","additionalProperties":false,"properties":{
                "stage":{"type":"string","enum":["build","test"]}},"required":["stage"]}}));
        }
        specs.push(include_changeset);
    }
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

pub const DESC_INSPECT_PROJECT_PATHS: &str = "Purpose: check exact project-relative path existence, type, revision, and compatibility with a create/replace/patch/delete you intend. Trigger: before every proposal, once, for every path you intend to touch — required before a create, because a path you have not read is not thereby known to exist. Returns `paths` ([{path, state, sizeBytes, lineCount, revision, operationAllowed, validationCode}]); `state` is `file`, `directory`, `missing`, or `denied`, and when you pass `intended_operation` the result carries `operationAllowed` with `validationCode` `file_exists` (create over an existing path) or `file_missing` (replace/patch/delete of a path that is not there) — the same codes the Changeset validator would reject with. Never returns file content. It resolves the active proposal overlay before disk, so a path created earlier in this turn reads as `file`. Errors (recover by fixing the argument): `invalid_arguments`, `invalid_path`, `too_many_paths`. Read-only; it never creates a path; safe to retry.";

pub const DESC_SEARCH_PROJECT_TEXT: &str = "Purpose: deterministic literal or bounded regular-expression search for identifiers, config keys, imports, and exact error text. Trigger: when you know the exact string and want every occurrence — prefer this over `search_project`, which ranks by meaning and may omit matches. Returns project-relative line matches with bounded context, revisions, and truncation flags. It searches draft content for touched paths and safe disk content elsewhere. Errors (recover by narrowing the query): `invalid_arguments`, `invalid_regex`, `invalid_path`, `search_timeout`, `result_token_limit`. Read-only; safe to retry only with changed input or changed proposal state.";

pub const DESC_APPLY_PATCH_TO_PROPOSAL: &str = "Purpose: apply create/replace/patch/delete edits to the turn-local proposal workspace so dependent edits can be rehearsed. Trigger: when edits depend on one another — a later patch anchoring on text an earlier edit introduced, or a set large enough that you want it validated incrementally rather than all at once. Returns draft revision, paths, operation counts, validation, and diff statistics. Draft only: the registered project is unchanged and nothing is persisted. Errors (recover by correcting the edit): Changeset validation codes, `draft_limit`, `stale_source`, `no_effect`, `proposal_unavailable`.";

pub const DESC_INSPECT_PROPOSAL: &str = "Purpose: validate and inspect the active proposal draft before terminal submission. Trigger: after building a draft and before calling propose_changeset, to confirm the operations and paths are the ones you intend. Returns draft revision, affected paths, operation counts, diff statistics, and an optional bounded unified diff. Read-only with respect to both proposal state and disk. Errors (recover by building a draft first or narrowing the request): `proposal_empty`, `invalid_path`, `stale_source`, `result_token_limit`.";

pub const DESC_UPDATE_PLAN: &str = "Purpose: replace the concise turn-local plan for work with dependent steps. Trigger: when the work has several steps you will carry across rounds; skip it for single-step work. Accepts 1-10 steps with at most one in_progress step and emits a sanitized Agent Activity update. It does not modify the project or create a durable project-management object. Errors (recover by fixing the argument): `invalid_arguments`, `too_many_steps`, `invalid_plan_state`. A rejected call has not run; correct it and call again.";

pub const DESC_REQUEST_USER_INPUT: &str = "Purpose: pause for one focused user decision only when the missing answer would materially change the result. Trigger: last resort, after retrieval has failed to recover the answer — never for something a read or a search would settle. One case where retrieval has NOT settled it: the request names text or a symbol to change, and it occurs in more than one file, with no wording in the request choosing between them. Editing the wrong one looks like success and reaches the user as a change that did nothing, so ask which file is meant, offering each candidate path as an option. Accepts one short question and zero or 2-3 options; free-form answers remain available. Unavailable during repair, reformat, and finalization. It does not loosen safety or modify the project. Errors: `invalid_arguments`, `input_already_pending`, `cancelled`, `interaction_unavailable`.";

#[cfg(test)]
mod ambiguity_guidance_tests {
    use super::*;

    /// The recorded failure: the request named a heading, the text existed in
    /// two files, and the model silently edited the wrong one — a default prop
    /// in a component the page never renders. The apply succeeded and the user
    /// saw nothing change. Asking is the correct move, so the tool that asks
    /// must say so where the model reads it.
    #[test]
    fn the_ask_tool_names_the_several_files_case() {
        assert!(
            DESC_REQUEST_USER_INPUT.contains("more than one file"),
            "the trigger must name it: {DESC_REQUEST_USER_INPUT}"
        );
        assert!(
            DESC_REQUEST_USER_INPUT.contains("last resort"),
            "without keeping the last-resort framing it would ask constantly"
        );
    }

    #[test]
    fn the_proposal_contract_says_to_choose_or_ask() {
        let contract = include_str!("../model/prompts/proposal.md");
        assert!(
            contract.contains("occurs in more than one file"),
            "the rule belongs in the contract too, not only the tool"
        );
        assert!(
            contract.contains("request_user_input"),
            "and it must name the tool that asks"
        );
    }
}

pub const DESC_VERIFY_PROPOSAL: &str = "Purpose: run this project's own saved build or test command against the current proposal draft and return the result. Trigger: after assembling a draft and before submitting it, whenever the change could fail to compile or break a test — this is the only way to find out before the user reviews it. Accepts a `stage` of `build` or `test`; you choose the stage, never the command, and the command is the one the user configured. Returns `ran`, `stage`, `passed`, `exitCode`, `timedOut`, `durationMs`, and a bounded `excerpt` of the output — read the excerpt, fix the draft with apply_patch_to_proposal, and verify again. When it cannot run it returns `ran: false` with `reason` `not_git`, `unborn_head`, `not_configured` (no command saved for that stage), or `budget_exhausted`; none of those means the draft is wrong, so proceed and say the change is unverified. The draft is rehearsed in a throwaway export of HEAD: the registered project is never written to. Strictly limited per turn because each call runs a real build.";

pub const DESC_GET_CONTEXT_REMAINING: &str = "Purpose: report exact remaining harness ceilings for rounds, local calls, tool-result tokens, hosted web calls, and proposal capacity. Trigger: when deciding whether to spend another retrieval round or to finalize with what you have. It never guesses the provider context window and exposes no prompt content, secrets, or paths. Read-only. Error: `context_unavailable`.";

/// One routing line per tool: the trigger, compressed. The full contract stays
/// in each `DESC_*` above and reaches the model as the tool's schema
/// description; this is the roster that gets rendered into the system prompt so
/// the behavioural contracts and the available tools are visible in one place.
///
/// The runtime contract carries `available_tools` too, but it is deliberately
/// not rendered (it is the only `cache_stable: false` section), so without this
/// the prompt never names a tool and the model must infer routing from schemas
/// alone.
fn roster_line(name: &str) -> Option<&'static str> {
    Some(match name {
        LIST_PROJECT_FILES => "discover layout, or confirm a path exists, without reading contents",
        SEARCH_PROJECT => "find code by meaning when you do not know which file holds it",
        SEARCH_PROJECT_TEXT => "find every exact occurrence of a string you already know",
        INSPECT_SYMBOLS => "read signatures and structure without file bodies",
        READ_PROJECT_FILES => "read exact source, and the anchors a patch needs",
        INSPECT_PROJECT_PATHS => {
            "confirm a path's existence and its compatibility with the operation you \
             intend; required before proposing a create"
        }
        GET_GIT_CONTEXT => "check for uncommitted user work on paths you plan to edit",
        GET_RUN_DIAGNOSTICS => "read the persisted failure output of a run",
        APPLY_PATCH_TO_PROPOSAL => "rehearse dependent edits in the draft workspace",
        INSPECT_PROPOSAL => "review the assembled draft before submitting it",
        UPDATE_PLAN => "record multi-step work as it progresses",
        REQUEST_USER_INPUT => {
            "ask one decisive question retrieval cannot answer, including which file was meant when the target text is in several"
        }
        GET_CONTEXT_REMAINING => "check remaining rounds and budget before spending another",
        VERIFY_PROPOSAL => {
            "run the project's own build or test against the draft before submitting it"
        }
        // Declared in tools.json, so the roster and the schema cannot drift.
        name if DECLARED_TOOLS.contains(&name) => {
            return super::catalog::find(name).map(|tool| tool.roster.as_str())
        }
        "web_search" => "consult external documentation",
        crate::changeset::schema::TOOL_NAME => "submit the finished proposal; this ends the turn",
        _ => return None,
    })
}

/// The rendered roster for one resolved tool set. Empty when no tool is
/// available, so a non-agent request adds nothing to the prompt.
pub fn roster(available: &[String]) -> String {
    let lines: Vec<String> = available
        .iter()
        .filter_map(|name| roster_line(name).map(|why| format!("- `{name}` — {why}")))
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "## Available tools\n\nThese are the tools available on this request, and \
         the only ones. Each tool's schema description states its full contract, \
         arguments, result shape, and recoverable errors; consult it before calling. \
         Prefer a tool over an assumption whenever one applies.\n\n{}",
        lines.join("\n")
    )
}

#[derive(Debug)]
pub struct ToolOutput {
    pub provider_output: String,
    pub result_meta: Value,
    pub tokens: i64,
}

#[derive(Deserialize)]
struct OverviewArgs {
    #[serde(default)]
    max_directories: Option<i64>,
    #[serde(default)]
    max_files: Option<i64>,
}

#[derive(Deserialize)]
struct FetchUrlArgs {
    url: String,
    #[serde(default)]
    max_chars: Option<i64>,
}

#[derive(Deserialize)]
struct EditFileArgs {
    path: String,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    blocks: Option<Vec<crate::changeset::schema::PatchBlock>>,
}

#[derive(Deserialize)]
struct VerifyArgs {
    stage: String,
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

#[derive(Deserialize)]
struct InspectPathsArgs {
    paths: Vec<InspectPath>,
}

#[derive(Deserialize)]
struct InspectPath {
    path: String,
    intended_operation: Option<String>,
}

#[derive(Deserialize)]
struct TextSearchArgs {
    query: String,
    mode: String,
    path_prefix: Option<String>,
    include_globs: Vec<String>,
    case_sensitive: bool,
    context_lines: i64,
    max_results: i64,
}

#[derive(Deserialize)]
struct ProposalApplyArgs {
    summary: String,
    edits: Option<Vec<Edit>>,
}

#[derive(Deserialize)]
struct ProposalInspectArgs {
    paths: Vec<String>,
    include_diff: bool,
    max_diff_chars: i64,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
struct PlanStep {
    step: String,
    status: String,
}

#[derive(Deserialize)]
struct PlanArgs {
    explanation: Option<String>,
    steps: Vec<PlanStep>,
}

#[derive(Debug, Default)]
pub struct TurnPlan {
    pub explanation: Option<String>,
    pub steps: Vec<Value>,
}

#[derive(Deserialize)]
struct UserInputArgs {
    question: String,
    options: Vec<super::user_input::UserInputOption>,
}

pub struct ToolExecution<'a, R: tauri::Runtime> {
    pub app: &'a tauri::AppHandle<R>,
    pub call_id: &'a str,
    pub cancellation: &'a tokio_util::sync::CancellationToken,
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
    pub rounds_remaining: i64,
    pub local_calls_remaining: i64,
    pub web_calls_remaining: i64,
    pub proposal: &'a Mutex<ProposalWorkspace>,
    pub plan: &'a Mutex<TurnPlan>,
    /// Verifications already spent this turn. Turn-local, like the draft.
    pub verify_budget: &'a Mutex<super::verify::VerifyBudget>,
    pub max_verify_calls: i64,
    pub verify_timeout_seconds: i64,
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

impl<R: tauri::Runtime> ToolExecution<'_, R> {
    pub async fn execute(&self, name: &str, arguments: &str) -> Result<ToolOutput, String> {
        match name {
            LIST_PROJECT_FILES => self.list(arguments),
            SEARCH_PROJECT => self.search(arguments).await,
            INSPECT_SYMBOLS => self.symbols(arguments).await,
            READ_PROJECT_FILES => self.read(arguments),
            GET_GIT_CONTEXT => self.git(arguments),
            GET_RUN_DIAGNOSTICS => self.diagnostics(arguments),
            INSPECT_PROJECT_PATHS => self.inspect_paths(arguments),
            SEARCH_PROJECT_TEXT => self.text_search(arguments),
            APPLY_PATCH_TO_PROPOSAL => self.apply_to_proposal(arguments),
            INSPECT_PROPOSAL => self.inspect_proposal(arguments),
            UPDATE_PLAN => self.update_plan(arguments),
            REQUEST_USER_INPUT => self.request_user_input(arguments).await,
            VERIFY_PROPOSAL => self.verify_proposal(arguments).await,
            name if EDIT_TOOLS.contains(&name) => self.edit_file(name, arguments),
            GET_PROJECT_OVERVIEW => self.project_overview(arguments),
            LIST_PROJECT_COMMANDS => self.project_commands(),
            FETCH_URL => self.fetch_url(arguments).await,
            GET_CONTEXT_REMAINING => self.context_remaining(arguments),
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
        let mut candidates = list_project_file_metadata(
            self.root,
            &query,
            prefix.as_deref(),
            &extensions,
            requested.saturating_add(1),
        );
        if let Ok(proposal) = self.proposal.lock() {
            let mut by_path = candidates
                .into_iter()
                .map(|file| (file.path.clone(), file))
                .collect::<BTreeMap<_, _>>();
            for path in proposal.paths() {
                match proposal.effective_content(&path) {
                    Some(Some(content)) => {
                        let extension = Path::new(&path)
                            .extension()
                            .and_then(|value| value.to_str())
                            .map(str::to_ascii_lowercase);
                        let matches_prefix = prefix.as_deref().is_none_or(|prefix| {
                            path == prefix || path.starts_with(&format!("{prefix}/"))
                        });
                        let matches_query = query.is_empty()
                            || path
                                .to_ascii_lowercase()
                                .contains(&query.to_ascii_lowercase());
                        let matches_extension = extensions.is_empty()
                            || extension.as_ref().is_some_and(|value| {
                                extensions.iter().any(|item| {
                                    item.trim()
                                        .trim_start_matches('.')
                                        .eq_ignore_ascii_case(value)
                                })
                            });
                        if matches_prefix && matches_query && matches_extension {
                            by_path.insert(
                                path.clone(),
                                ProjectFileMetadata {
                                    path,
                                    extension,
                                    size_bytes: content.len() as u64,
                                    denylist_pattern: None,
                                },
                            );
                        }
                    }
                    Some(None) => {
                        by_path.remove(&path);
                    }
                    None => {}
                }
            }
            candidates = by_path.into_values().collect();
            candidates.sort_by(|a, b| a.path.cmp(&b.path));
            candidates.truncate(requested.saturating_add(1));
        }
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
        let draft_paths = self
            .proposal
            .lock()
            .map(|proposal| proposal.paths())
            .unwrap_or_default();
        let proposal_state = (!draft_paths.is_empty()).then_some("disk_snapshot");
        let value = json!({"results":results,"tokens":tokens,"proposalState":proposal_state,"draftPaths":draft_paths});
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
            // Same rule as `read`: outlining a dependency's source costs
            // tokens for code the project does not own and cannot change.
            if crate::context::skip::is_skipped_path(&resolved.relative) {
                return Err(format!(
                    "skipped_path: {} is inside a dependency or build directory.                      Outline the project's own source instead.",
                    resolved.relative
                ));
            }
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
        let draft_paths = self
            .proposal
            .lock()
            .map(|proposal| proposal.paths())
            .unwrap_or_default();
        let proposal_state = (!draft_paths.is_empty()).then_some("disk_snapshot");
        let value = json!({"files":files,"tokens":tokens,"proposalState":proposal_state,"draftPaths":draft_paths});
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
            // Pruning the walk hides a dependency tree from discovery, but a
            // path can also be named directly — and a single file from
            // `node_modules` can be tens of thousands of tokens of code the
            // model already knows and the user never wrote. Refused with a
            // reason, so the model looks at the project's own source instead
            // of retrying.
            if crate::context::skip::is_skipped_path(&resolved.relative) {
                return Err(format!(
                    "skipped_path: {} is inside a dependency or build directory.                      Read the project's own source instead — a dependency's                      contents are set by its package version, not by this project.",
                    resolved.relative
                ));
            }
            let mut selection = self.selection(&resolved.relative, SelectionSource::AgentRead);
            let overlay = self.proposal.lock().ok().and_then(|proposal| {
                proposal
                    .effective_content(&resolved.relative)
                    .map(|content| content.map(str::to_owned))
            });
            let from_proposal = overlay.is_some();
            let content = match overlay {
                Some(Some(content)) => content,
                Some(None) => {
                    return Err(format!("{} is deleted in the proposal", resolved.relative))
                }
                None if resolved.absolute.is_file() => std::fs::read_to_string(&resolved.absolute)
                    .map_err(|error| format!("{}: {error}", resolved.relative))?,
                None => return Err(format!("{} is not a readable file", resolved.relative)),
            };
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
            let content_hash = crate::model::prompt::content_revision(&content);
            let revision = if from_proposal {
                format!("proposal:{content_hash}")
            } else {
                content_hash
            };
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

    fn inspect_paths(&self, arguments: &str) -> Result<ToolOutput, String> {
        let args: InspectPathsArgs = parse_args(arguments)?;
        if args.paths.is_empty() || args.paths.len() > self.max_files as usize {
            return Err(format!(
                "too_many_paths: paths must contain 1–{} entries",
                self.max_files
            ));
        }
        let (excludes, denies) = self.rules()?;
        let proposal = self
            .proposal
            .lock()
            .map_err(|_| "proposal_unavailable: proposal state is unavailable".to_owned())?;
        let mut results = Vec::with_capacity(args.paths.len());
        let mut paths_meta = Vec::new();
        for requested in args.paths {
            let resolved = paths::resolve(self.root, &requested.path)
                .map_err(|error| format!("invalid_path: {error}"))?;
            if denied(&resolved.relative, "", &excludes, &denies).is_some() {
                results.push(json!({
                    "path": resolved.relative,
                    "state": "denied",
                    "sizeBytes": null,
                    "lineCount": null,
                    "revision": null,
                    "operationAllowed": false,
                    "validationCode": "denied"
                }));
                continue;
            }
            let overlay = proposal.effective_content(&resolved.relative);
            let (state, content, size, line_count) = match overlay {
                Some(Some(content)) => (
                    "file",
                    Some(content.to_owned()),
                    Some(content.len() as u64),
                    Some(content.lines().count() as i64),
                ),
                Some(None) => ("missing", None, None, None),
                None if resolved.absolute.is_file() => {
                    let content = std::fs::read_to_string(&resolved.absolute)
                        .map_err(|error| format!("invalid_path: {error}"))?;
                    if denied(&resolved.relative, &content, &excludes, &denies).is_some() {
                        results.push(json!({
                            "path": resolved.relative,
                            "state": "denied",
                            "sizeBytes": null,
                            "lineCount": null,
                            "revision": null,
                            "operationAllowed": false,
                            "validationCode": "denied"
                        }));
                        continue;
                    }
                    let size = content.len() as u64;
                    let lines = content.lines().count() as i64;
                    ("file", Some(content), Some(size), Some(lines))
                }
                None if resolved.absolute.is_dir() => ("directory", None, None, None),
                None => ("missing", None, None, None),
            };
            let revision = content.as_deref().map(content_revision);
            let (operation_allowed, validation_code) =
                operation_compatibility(state, requested.intended_operation.as_deref())?;
            paths_meta.push(resolved.relative.clone());
            results.push(json!({
                "path": resolved.relative,
                "state": state,
                "sizeBytes": size,
                "lineCount": line_count,
                "revision": revision,
                "operationAllowed": operation_allowed,
                "validationCode": validation_code,
            }));
        }
        output(
            json!({"paths":results}),
            json!({"paths":paths_meta,"count":results.len()}),
        )
    }

    fn text_search(&self, arguments: &str) -> Result<ToolOutput, String> {
        let args: TextSearchArgs = parse_args(arguments)?;
        let query = args.query.trim();
        if query.is_empty() || query.chars().count() > MAX_TEXT_QUERY_CHARS {
            return Err("invalid_arguments: query must contain 1–500 characters".into());
        }
        if args.mode == "regex" && query.chars().count() > MAX_REGEX_CHARS {
            return Err("invalid_regex: expression is too large".into());
        }
        if !matches!(args.mode.as_str(), "literal" | "regex") {
            return Err("invalid_arguments: mode must be literal or regex".into());
        }
        if !(0..=MAX_CONTEXT_LINES).contains(&args.context_lines) {
            return Err("invalid_arguments: context_lines must be between 0 and 5".into());
        }
        let requested = args.max_results.clamp(1, self.max_results.max(1)) as usize;
        let prefix = clean_optional(args.path_prefix)
            .map(|raw| {
                paths::resolve(self.root, &raw)
                    .map(|resolved| resolved.relative)
                    .map_err(|error| format!("invalid_path: {error}"))
            })
            .transpose()?;
        let globs = build_globs(&args.include_globs)?;
        let expression = if args.mode == "literal" {
            regex::escape(query)
        } else {
            query.to_owned()
        };
        let matcher = RegexBuilder::new(&expression)
            .case_insensitive(!args.case_sensitive)
            .size_limit(2 * 1024 * 1024)
            .build()
            .map_err(|_| "invalid_regex: expression could not be compiled".to_owned())?;
        let started = std::time::Instant::now();
        let timeout = Duration::from_secs(self.timeout_seconds.max(1) as u64);
        let (excludes, denies) = self.rules()?;
        let proposal = self
            .proposal
            .lock()
            .map_err(|_| "proposal_unavailable: proposal state is unavailable".to_owned())?;
        let mut effective = BTreeMap::<String, String>::new();
        let mut scanned_files = 0usize;
        let mut scanned_bytes = 0usize;
        let mut scan_limited = false;
        // The model has no use for someone else's dependency source, and
        // reading it costs tokens as well as time. See `context::skip`.
        let mut builder = WalkBuilder::new(self.root);
        builder.hidden(false).git_ignore(true).git_exclude(true);
        let walker = crate::context::skip::configure(&mut builder).build();
        for entry in walker {
            if self.cancellation.is_cancelled() {
                return Err("cancelled: lexical search cancelled".into());
            }
            if started.elapsed() > timeout {
                return Err("search_timeout: lexical search timed out".into());
            }
            if scanned_files >= MAX_TEXT_SEARCH_FILES || scanned_bytes >= MAX_TEXT_SEARCH_BYTES {
                scan_limited = true;
                break;
            }
            let Ok(entry) = entry else { continue };
            if entry.file_type().is_none_or(|kind| !kind.is_file()) {
                continue;
            }
            let Ok(relative) = entry.path().strip_prefix(self.root) else {
                continue;
            };
            let relative = relative.to_string_lossy().replace('\\', "/");
            if !path_selected(&relative, prefix.as_deref(), globs.as_ref()) {
                continue;
            }
            if proposal.effective_content(&relative).is_some() {
                continue;
            }
            let Ok(bytes) = std::fs::read(entry.path()) else {
                continue;
            };
            scanned_files += 1;
            scanned_bytes = scanned_bytes.saturating_add(bytes.len());
            let Ok(content) = String::from_utf8(bytes) else {
                continue;
            };
            if denied(&relative, &content, &excludes, &denies).is_none() {
                effective.insert(relative, content);
            }
        }
        for path in proposal.paths() {
            if !path_selected(&path, prefix.as_deref(), globs.as_ref()) {
                continue;
            }
            if let Some(Some(content)) = proposal.effective_content(&path) {
                if denied(&path, content, &excludes, &denies).is_none() {
                    effective.insert(path, content.to_owned());
                }
            } else {
                effective.remove(&path);
            }
        }
        drop(proposal);

        let mut results = Vec::new();
        let mut paths_meta = Vec::new();
        let mut tokens = 0i64;
        let mut truncated = scan_limited;
        'files: for (path, content) in effective {
            let lines = content.lines().collect::<Vec<_>>();
            for (index, line) in lines.iter().enumerate() {
                if self.cancellation.is_cancelled() {
                    return Err("cancelled: lexical search cancelled".into());
                }
                if started.elapsed() > timeout {
                    return Err("search_timeout: lexical search timed out".into());
                }
                if !matcher.is_match(line) {
                    continue;
                }
                if results.len() >= requested {
                    truncated = true;
                    break 'files;
                }
                let radius = args.context_lines as usize;
                let start = index.saturating_sub(radius);
                let end = (index + radius + 1).min(lines.len());
                let context = lines[start..end]
                    .iter()
                    .enumerate()
                    .map(|(offset, value)| format!("{:>6} | {value}", start + offset + 1))
                    .collect::<Vec<_>>()
                    .join("\n");
                let revision = content_revision(&content);
                let result = json!({
                    "path":path,
                    "line":index + 1,
                    "context":context,
                    "revision":revision,
                    "truncated":false,
                });
                let result_tokens = estimate_tokens(&result.to_string());
                if tokens + result_tokens > self.remaining_tokens {
                    truncated = true;
                    break 'files;
                }
                tokens += result_tokens;
                let mut selection = self.selection(&path, SelectionSource::AgentSearch);
                selection.included = true;
                selection.token_count = result_tokens;
                self.record(&selection)?;
                paths_meta.push(path.clone());
                results.push(result);
            }
        }
        let value = json!({"results":results,"tokens":tokens,"truncated":truncated});
        Ok(ToolOutput {
            provider_output: value.to_string(),
            result_meta: json!({"paths":paths_meta,"count":results.len(),"tokens":tokens,"truncated":truncated}),
            tokens,
        })
    }

    fn apply_to_proposal(&self, arguments: &str) -> Result<ToolOutput, String> {
        let args: ProposalApplyArgs = parse_args(arguments)?;
        let summary = args.summary.trim().to_owned();
        if summary.is_empty() || summary.chars().count() > 500 {
            return Err("invalid_arguments: summary must contain 1–500 characters".into());
        }
        let edits = args
            .edits
            .ok_or_else(|| "invalid_arguments: edits must be an array".to_owned())?;
        let (excludes, denies) = self.rules()?;
        for edit in &edits {
            let resolved = paths::resolve(self.root, edit.path())
                .map_err(|error| format!("invalid_path: {error}"))?;
            let proposed_content = match edit {
                Edit::Create { content, .. } | Edit::Replace { content, .. } => content.clone(),
                Edit::Patch { blocks, .. } => blocks
                    .iter()
                    .map(|block| block.replace.as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
                Edit::Delete { .. } => String::new(),
            };
            if denied(&resolved.relative, &proposed_content, &excludes, &denies).is_some() {
                return Err(format!(
                    "invalid_path: {} is excluded or denylisted",
                    resolved.relative
                ));
            }
        }
        let result = self
            .proposal
            .lock()
            .map_err(|_| "proposal_unavailable: proposal state is unavailable".to_owned())?
            .apply(self.root, summary, edits)?;
        output(result.provider_output, result.result_meta)
    }

    fn inspect_proposal(&self, arguments: &str) -> Result<ToolOutput, String> {
        let args: ProposalInspectArgs = parse_args(arguments)?;
        if args.paths.len() > self.max_files as usize {
            return Err(format!(
                "invalid_arguments: paths may contain at most {} entries",
                self.max_files
            ));
        }
        let max_chars = args
            .max_diff_chars
            .clamp(1, MAX_DRAFT_DIFF_CHARS as i64)
            .min(self.remaining_tokens.saturating_mul(4).max(1)) as usize;
        let result = self
            .proposal
            .lock()
            .map_err(|_| "proposal_unavailable: proposal state is unavailable".to_owned())?
            .inspect(self.root, &args.paths, args.include_diff, max_chars)?;
        output(result.provider_output, result.result_meta)
    }

    fn update_plan(&self, arguments: &str) -> Result<ToolOutput, String> {
        let args: PlanArgs = parse_args(arguments)?;
        if args.steps.is_empty() || args.steps.len() > MAX_PLAN_STEPS {
            return Err("too_many_steps: plan must contain 1–10 steps".into());
        }
        if args
            .steps
            .iter()
            .filter(|step| step.status == "in_progress")
            .count()
            > 1
        {
            return Err("invalid_plan_state: at most one step may be in_progress".into());
        }
        if args.steps.iter().any(|step| {
            step.step.trim().is_empty()
                || step.step.chars().count() > 160
                || !matches!(
                    step.status.as_str(),
                    "pending" | "in_progress" | "completed"
                )
        }) {
            return Err("invalid_arguments: plan steps or statuses are invalid".into());
        }
        let explanation = args
            .explanation
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        if explanation
            .as_ref()
            .is_some_and(|value| value.chars().count() > 300)
        {
            return Err("invalid_arguments: explanation is too long".into());
        }
        let steps = args
            .steps
            .into_iter()
            .map(|step| json!({"step":step.step.trim(),"status":step.status}))
            .collect::<Vec<_>>();
        {
            let mut plan = self
                .plan
                .lock()
                .map_err(|_| "invalid_plan_state: plan state is unavailable".to_owned())?;
            plan.explanation = explanation.clone();
            plan.steps = steps.clone();
        }
        use tauri::Emitter;
        self.app
            .emit(
                "agent:plan_updated",
                json!({"messageId":self.message_id,"explanation":explanation,"steps":steps}),
            )
            .ok();
        output(
            json!({"updated":true,"steps":steps}),
            json!({"count":steps.len(),"statuses":steps.iter().filter_map(|step|step.get("status")).collect::<Vec<_>>()}),
        )
    }

    /// The whole project's shape in one call.
    ///
    /// The Agent used to reconstruct this from a run of list and read calls and
    /// usually ran out of budget before it understood anything, which is why it
    /// could describe a file but not the project. Metadata only — this names
    /// what exists so a follow-up read can be aimed.
    fn project_overview(&self, arguments: &str) -> Result<ToolOutput, String> {
        let args: OverviewArgs = parse_args(arguments)?;
        let max_directories = args.max_directories.unwrap_or(60).clamp(1, 400) as usize;
        let max_files = args.max_files.unwrap_or(40).clamp(1, 400) as usize;
        let (excludes, denies) = self.rules()?;

        // No query, no prefix, no extension filter: the overview is the whole
        // visible tree. The cap is generous because this is metadata only.
        let files = list_project_file_metadata(self.root, "", None, &[], 20_000);
        let visible: Vec<&ProjectFileMetadata> = files
            .iter()
            .filter(|file| denied(&file.path, "", &excludes, &denies).is_none())
            .collect();

        let mut per_directory: BTreeMap<&str, (usize, u64)> = BTreeMap::new();
        let mut per_extension: BTreeMap<&str, usize> = BTreeMap::new();
        for file in &visible {
            let directory = file
                .path
                .rsplit_once('/')
                .map(|(head, _)| head)
                .unwrap_or(".");
            let entry = per_directory.entry(directory).or_insert((0, 0));
            entry.0 += 1;
            entry.1 += file.size_bytes;
            if let Some(extension) = file.extension.as_deref() {
                *per_extension.entry(extension).or_insert(0) += 1;
            }
        }

        let mut directories: Vec<Value> = per_directory
            .iter()
            .map(|(path, (count, bytes))| json!({"path": path, "files": count, "bytes": bytes}))
            .collect();
        directories.sort_by_key(|entry| std::cmp::Reverse(entry["files"].as_u64().unwrap_or(0)));
        let directory_total = directories.len();
        directories.truncate(max_directories);

        let mut languages: Vec<Value> = per_extension
            .iter()
            .map(|(extension, count)| json!({"extension": extension, "files": count}))
            .collect();
        languages.sort_by_key(|entry| std::cmp::Reverse(entry["files"].as_u64().unwrap_or(0)));
        languages.truncate(24);

        // Manifests and entry points are named, never inlined: the model asks
        // for the ones it wants with read_project_files.
        const MANIFESTS: [&str; 12] = [
            "package.json",
            "Cargo.toml",
            "pyproject.toml",
            "requirements.txt",
            "go.mod",
            "pom.xml",
            "build.gradle",
            "Gemfile",
            "composer.json",
            "pubspec.yaml",
            "Dockerfile",
            "docker-compose.yml",
        ];
        let manifests: Vec<&str> = visible
            .iter()
            .map(|file| file.path.as_str())
            .filter(|path| {
                MANIFESTS
                    .iter()
                    .any(|name| *path == *name || path.ends_with(&format!("/{name}")))
            })
            .collect();

        let frameworks = detect_frameworks(self.root, &manifests);

        const ENTRY_HINTS: [&str; 10] = [
            "src/main.",
            "src/index.",
            "src/lib.",
            "main.",
            "index.",
            "app/root.",
            "app/layout.",
            "cmd/",
            "src/app.",
            "server.",
        ];
        let entry_points: Vec<&str> = visible
            .iter()
            .map(|file| file.path.as_str())
            .filter(|path| ENTRY_HINTS.iter().any(|hint| path.starts_with(hint)))
            .take(24)
            .collect();

        let mut largest: Vec<&&ProjectFileMetadata> = visible.iter().collect();
        largest.sort_by_key(|file| std::cmp::Reverse(file.size_bytes));
        let largest_files: Vec<Value> = largest
            .iter()
            .take(max_files)
            .map(|file| json!({"path": file.path, "sizeBytes": file.size_bytes}))
            .collect();

        let provider_output = json!({
            "root": self.root.file_name().map(|name| name.to_string_lossy().into_owned()),
            "fileCount": visible.len(),
            "withheld": files.len().saturating_sub(visible.len()),
            "directoryCount": directory_total,
            "languages": languages,
            "frameworks": frameworks,
            "manifests": manifests,
            "entryPoints": entry_points,
            "directories": directories,
            "largestFiles": largest_files,
        });
        let meta = json!({
            "fileCount": visible.len(),
            "directoryCount": directory_total,
            "frameworks": frameworks,
        });
        output(provider_output, meta)
    }

    /// Which stages the user has configured, so the Agent knows what
    /// `verify_proposal` can actually run. Never the command text: section 12
    /// keeps that the user's to set and the model's only to select.
    fn project_commands(&self) -> Result<ToolOutput, String> {
        let commands = self
            .db
            .with(|connection| crate::store::projects::commands_for(connection, self.project_id))
            .map_err(|error| format!("project_unavailable: {error}"))?;
        let listed: Vec<Value> = commands
            .iter()
            .map(|command| {
                json!({
                    "stage": command.stage.as_str(),
                    "configured": command
                        .command
                        .as_deref()
                        .is_some_and(|text| !text.trim().is_empty()),
                    "enabled": command.enabled,
                    "workingDir": command.working_dir,
                    "timeoutSeconds": command.timeout_seconds,
                })
            })
            .collect();
        let configured: Vec<&str> = commands
            .iter()
            .filter(|command| {
                command.enabled
                    && command
                        .command
                        .as_deref()
                        .is_some_and(|text| !text.trim().is_empty())
            })
            .map(|command| command.stage.as_str())
            .collect();
        output(
            json!({ "commands": listed }),
            json!({ "configured": configured }),
        )
    }

    /// One external page, as text.
    ///
    /// The guard matters more than the fetch: without it this is an SSRF hole
    /// pointed at whatever the user's machine can reach.
    async fn fetch_url(&self, arguments: &str) -> Result<ToolOutput, String> {
        let args: FetchUrlArgs = parse_args(arguments)?;
        let max_chars = args.max_chars.unwrap_or(20_000).clamp(500, 200_000) as usize;
        let url = reqwest::Url::parse(args.url.trim())
            .map_err(|error| format!("invalid_url: {error}"))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(format!(
                "invalid_url: `{}` is not http or https",
                url.scheme()
            ));
        }
        let host = url
            .host_str()
            .ok_or("invalid_url: the address has no host")?
            .to_owned();
        if is_private_host(&host) {
            return Err(format!(
                "blocked_host: `{host}` is a private, loopback, or link-local address"
            ));
        }

        // A name check is not an address check: `intranet.example.com` is a
        // perfectly public-looking name that can resolve to 10.0.0.5, and the
        // page that suggested this URL to the model is not necessarily
        // trustworthy. Resolve first and judge what it actually points at.
        let port = url.port_or_known_default().unwrap_or(443);
        let resolved = {
            let lookup = format!("{host}:{port}");
            tokio::net::lookup_host(lookup)
                .await
                .map_err(|error| format!("fetch_failed: {host} could not be resolved: {error}"))?
                .map(|address| address.ip())
                .collect::<Vec<_>>()
        };
        if resolved.is_empty() {
            return Err(format!("fetch_failed: {host} resolved to no addresses"));
        }
        if let Some(private) = resolved.iter().find(|ip| is_private_address(ip)) {
            return Err(format!(
                "blocked_host: `{host}` resolves to {private}, a private, loopback, or link-local address"
            ));
        }

        let response = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(
                self.timeout_seconds.clamp(1, 60) as u64,
            ))
            // A redirect can leave the public internet for a private address,
            // so every hop is re-checked rather than trusted.
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                match attempt.url().host_str() {
                    Some(host) if is_private_host(host) => {
                        attempt.error("blocked_host: redirected to a private address")
                    }
                    _ if attempt.previous().len() > 5 => attempt.stop(),
                    _ => attempt.follow(),
                }
            }))
            .build()
            .map_err(|error| format!("fetch_failed: {error}"))?
            .get(url.clone())
            .header(
                "accept",
                "text/html,text/plain,application/json;q=0.9,*/*;q=0.5",
            )
            .send()
            .await
            .map_err(|error| format!("fetch_failed: {error}"))?;

        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        // Stated size first, then the real thing as it arrives. Reading the
        // whole body and *then* measuring it meant the ceiling could only
        // report a page that had already been downloaded into memory.
        if response
            .content_length()
            .is_some_and(|length| length > MAX_FETCH_BYTES as u64)
        {
            return Err("too_large: the page exceeds 8 MB".into());
        }
        let mut collected: Vec<u8> = Vec::new();
        let mut stream = std::pin::pin!(response.bytes_stream());
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| format!("fetch_failed: {error}"))?;
            if collected.len() + chunk.len() > MAX_FETCH_BYTES {
                return Err("too_large: the page exceeds 8 MB".into());
            }
            collected.extend_from_slice(&chunk);
        }
        let body = String::from_utf8_lossy(&collected).into_owned();
        let text = strip_markup(&body);
        let truncated = text.chars().count() > max_chars;
        let text: String = text.chars().take(max_chars).collect();

        output(
            json!({
                "url": url.as_str(),
                "status": status,
                "contentType": content_type,
                "truncated": truncated,
                "text": text,
            }),
            json!({ "host": host, "status": status, "chars": text.len() }),
        )
    }

    /// One edit into the turn-local draft, from one of the four single-purpose
    /// tools declared in `tools.json`.
    ///
    /// The operation comes from the tool name, so the model never picks it by
    /// emitting a discriminator inside a union — the construct under which
    /// every proposal collapsed to `delete`. The draft validates on every call,
    /// so a wrong operation is a message the model can act on in this turn,
    /// rather than a rejection after the terminal call when only one forced
    /// reformat attempt remains.
    fn edit_file(&self, tool: &str, arguments: &str) -> Result<ToolOutput, String> {
        let args: EditFileArgs = parse_args(arguments)?;
        let edit = match tool {
            CREATE_FILE => Edit::Create {
                path: args.path,
                content: args
                    .content
                    .ok_or("invalid_arguments: create_file requires content")?,
            },
            REPLACE_FILE => Edit::Replace {
                path: args.path,
                content: args
                    .content
                    .ok_or("invalid_arguments: replace_file requires content")?,
            },
            PATCH_FILE => {
                let blocks = args
                    .blocks
                    .filter(|blocks| !blocks.is_empty())
                    .ok_or("invalid_arguments: patch_file requires at least one block")?;
                Edit::Patch {
                    path: args.path,
                    blocks,
                }
            }
            DELETE_FILE => Edit::Delete { path: args.path },
            other => return Err(format!("invalid_arguments: unknown edit tool `{other}`")),
        };

        let mut proposal = self
            .proposal
            .lock()
            .map_err(|_| "proposal_unavailable: proposal state is unavailable".to_owned())?;
        // `apply` validates the whole draft and returns the reasons on failure,
        // which become the model's recovery path.
        // The draft's summary is incidental: the user-facing one is stated once
        // at the seal, where `resolve_proposal_submission` overrides it.
        let applied = proposal.apply(self.root, String::new(), vec![edit])?;
        output(applied.provider_output, applied.result_meta)
    }

    /// Rehearses the draft against the project's own build or test command.
    /// The model chooses a stage; the command comes from `project_commands`,
    /// exactly as the Runner reads it (section 12: the model may never propose,
    /// modify, or supply a command).
    async fn verify_proposal(&self, arguments: &str) -> Result<ToolOutput, String> {
        let args: VerifyArgs = parse_args(arguments)?;
        let stage = match args.stage.as_str() {
            "build" => Stage::Build,
            "test" => Stage::Test,
            other => {
                return Err(format!(
                    "invalid_arguments: stage must be build or test, not `{other}`"
                ))
            }
        };

        // Claimed before anything runs, so a call that dies mid-build still
        // counts. Not held across the await below.
        {
            let mut budget = self
                .verify_budget
                .lock()
                .map_err(|_| "verify_unavailable: verification state is unavailable".to_owned())?;
            if !budget.claim(self.max_verify_calls) {
                return output(
                    json!({
                        "ran": false,
                        "stage": args.stage,
                        "reason": "budget_exhausted",
                        "message": format!(
                            "the {} verification(s) allowed this turn are spent",
                            self.max_verify_calls
                        ),
                    }),
                    json!({"stage": args.stage, "ran": false, "reason": "budget_exhausted"}),
                );
            }
        }

        // The draft is resolved here, while the lock is held, and the guard is
        // dropped before the build starts.
        let draft = draft_snapshot(self.proposal)?;
        if draft.is_empty() {
            return Err("proposal_empty: there is no draft to verify".into());
        }
        let revision = self
            .proposal
            .lock()
            .ok()
            .and_then(|proposal| proposal.revision().map(str::to_owned));

        let verified = super::verify::rehearse(
            self.app,
            self.db,
            self.root,
            self.project_id,
            self.message_id,
            stage,
            &draft,
            std::time::Duration::from_secs(self.verify_timeout_seconds.max(1) as u64),
            self.max_excerpt_chars.max(0) as usize,
            self.cancellation,
        )
        .await
        .map_err(|error| format!("verify_failed: {error}"))?;

        // Remember what this answered, and for which draft: the harness reads
        // it at the seal, both to avoid repeating the build and to refuse a
        // draft already known not to build.
        if let super::verify::Verified::Ran(ran) = &verified {
            if let Ok(mut budget) = self.verify_budget.lock() {
                budget.last = Some(super::verify::Rehearsed {
                    revision,
                    passed: ran.passed,
                });
            }
        }

        match verified {
            super::verify::Verified::Unavailable(reason) => output(
                json!({
                    "ran": false,
                    "stage": args.stage,
                    "reason": reason.code(),
                    "message": reason.message(),
                }),
                json!({"stage": args.stage, "ran": false, "reason": reason.code()}),
            ),
            super::verify::Verified::Ran(ran) => output(
                json!({
                    "ran": true,
                    "stage": args.stage,
                    "passed": ran.passed,
                    "exitCode": ran.exit_code,
                    "timedOut": ran.timed_out,
                    "durationMs": ran.duration_ms,
                    "excerpt": ran.excerpt,
                }),
                json!({
                    "stage": args.stage,
                    "ran": true,
                    "passed": ran.passed,
                    "exitCode": ran.exit_code,
                    "timedOut": ran.timed_out,
                    "durationMs": ran.duration_ms,
                    "linked": ran.linked,
                }),
            ),
        }
    }

    async fn request_user_input(&self, arguments: &str) -> Result<ToolOutput, String> {
        let args: UserInputArgs = parse_args(arguments)?;
        let question = args.question.trim().to_owned();
        if question.is_empty() || question.chars().count() > 500 {
            return Err("invalid_arguments: question must contain 1–500 characters".into());
        }
        if !(args.options.is_empty() || (2..=3).contains(&args.options.len()))
            || args.options.iter().any(|option| {
                option.label.trim().is_empty()
                    || option.label.chars().count() > 80
                    || option.description.chars().count() > 200
            })
        {
            return Err(
                "invalid_arguments: options must contain zero or 2–3 concise choices".into(),
            );
        }
        let option_count = args.options.len();
        let answer = super::user_input::request(
            self.app,
            self.conversation_id,
            self.message_id,
            self.call_id,
            question,
            args.options,
            self.cancellation,
        )
        .await?;
        let message = self
            .db
            .with(|connection| {
                messages::create(connection, self.conversation_id, Role::User, &answer)
            })
            .map_err(|error| {
                format!("interaction_unavailable: could not persist answer: {error}")
            })?;
        use tauri::Emitter;
        self.app
            .emit("message:created", json!({"message":message}))
            .ok();
        output(
            json!({"answer":answer,"authority":"user"}),
            json!({"answered":true,"optionCount":option_count}),
        )
    }

    fn context_remaining(&self, arguments: &str) -> Result<ToolOutput, String> {
        let value: Value = parse_args(arguments)?;
        if value.as_object().is_none_or(|object| !object.is_empty()) {
            return Err("invalid_arguments: get_context_remaining accepts an empty object".into());
        }
        let proposal = self
            .proposal
            .lock()
            .map_err(|_| "context_unavailable: proposal state is unavailable".to_owned())?;
        output(
            json!({
                "roundsRemaining":self.rounds_remaining.max(0),
                "localToolCallsRemaining":self.local_calls_remaining.max(0),
                "toolResultTokensRemaining":self.remaining_tokens.max(0),
                "webSearchCallsRemaining":self.web_calls_remaining.max(0),
                "proposal":proposal.remaining(),
            }),
            json!({"countersReported":true,"proposalActive":proposal.is_active()}),
        )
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

/// The draft as `(path, content)` pairs, with `None` for a delete — the shape
/// a rehearsal lays over the copied project.
pub fn draft_snapshot(
    proposal: &Mutex<ProposalWorkspace>,
) -> Result<Vec<(String, Option<String>)>, String> {
    let proposal = proposal
        .lock()
        .map_err(|_| "proposal_unavailable: proposal state is unavailable".to_owned())?;
    Ok(proposal
        .paths()
        .into_iter()
        .filter_map(|path| {
            proposal
                .effective_content(&path)
                .map(|content| (path, content.map(str::to_owned)))
        })
        .collect())
}

fn parse_args<T: for<'de> Deserialize<'de>>(arguments: &str) -> Result<T, String> {
    serde_json::from_str(arguments).map_err(|e| format!("invalid arguments: {e}"))
}

pub fn resolve_proposal_submission(
    root: &Path,
    proposal: &Mutex<ProposalWorkspace>,
    arguments: &str,
) -> Result<String, String> {
    let submission: ProposalSubmission = parse_args(arguments)?;
    let changeset = match (submission.edits, submission.draft_revision) {
        (Some(edits), None) => Changeset {
            summary: submission.summary,
            edits: edits
                .into_iter()
                .map(crate::changeset::schema::WireEdit::into_edit)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| format!("invalid_arguments: {error}"))?,
        },
        (None, Some(revision)) => {
            let mut changeset = proposal
                .lock()
                .map_err(|_| "proposal_unavailable: proposal state is unavailable".to_owned())?
                .finalize(root, &revision)?;
            // The seal states the summary the user reads; edits built the draft
            // one at a time and had no view of the whole.
            changeset.summary = submission.summary;
            changeset
        }
        // Both supplied. The schema requires all three keys, so a smaller
        // model that built a draft with the edit tools and then also restated
        // it inline is describing one changeset twice, not asking for two
        // different things. Rejecting cost the turn a round to say something
        // the draft already answered, so the draft — the thing the tools
        // actually validated and the user is about to review — wins, and the
        // duplicate inline copy is dropped.
        (Some(edits), Some(revision)) => {
            let sealed = proposal
                .lock()
                .map_err(|_| "proposal_unavailable: proposal state is unavailable".to_owned())?
                .finalize(root, &revision);
            match sealed {
                Ok(mut changeset) => {
                    changeset.summary = submission.summary;
                    changeset
                }
                // The revision did not resolve, so the inline edits are the
                // only description of the change that is left.
                Err(_) => Changeset {
                    summary: submission.summary,
                    edits: edits
                        .into_iter()
                        .map(crate::changeset::schema::WireEdit::into_edit)
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|error| format!("invalid_arguments: {error}"))?,
                },
            }
        }
        (None, None) => return Err("invalid_arguments: provide edits or draft_revision".into()),
    };
    serde_json::to_string(&changeset).map_err(|error| format!("proposal_unavailable: {error}"))
}

fn operation_compatibility(
    state: &str,
    operation: Option<&str>,
) -> Result<(Option<bool>, Option<&'static str>), String> {
    let Some(operation) = operation else {
        return Ok((None, None));
    };
    let file = state == "file";
    let missing = state == "missing";
    match operation {
        "create" if missing => Ok((Some(true), None)),
        "create" => Ok((Some(false), Some("file_exists"))),
        "replace" | "patch" | "delete" if file => Ok((Some(true), None)),
        "replace" | "patch" | "delete" => Ok((Some(false), Some("file_missing"))),
        _ => Err("invalid_arguments: intended_operation is invalid".into()),
    }
}

/// Whether a host is one the Agent must not reach. A tool that fetches an
/// arbitrary address from inside the user's machine is an SSRF primitive unless
/// this holds, so it fails closed: anything that does not parse as a public IP
/// and is not a plain public hostname is refused.
/// Whether an address is one the agent must never reach: the machine itself,
/// the local network, or a cloud metadata endpoint.
fn is_private_address(address: &std::net::IpAddr) -> bool {
    match address {
        std::net::IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                // 100.64.0.0/10, carrier-grade NAT.
                || (v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1]))
                // 169.254/16 is link-local, which covers cloud metadata.
                || v4.octets()[..2] == [169, 254]
        }
        std::net::IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                // Unique-local and link-local.
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|v4| v4.is_private() || v4.is_loopback() || v4.is_link_local())
        }
    }
}

/// The same judgement made on a host string, before anything is resolved.
///
/// This is the cheap half: it catches a literal address and the names that are
/// local by definition. `fetch_url` also checks what the name actually
/// resolves to, because a public-looking name can point anywhere.
fn is_private_host(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(address) = bare.parse::<std::net::IpAddr>() {
        return is_private_address(&address);
    }
    let lower = host.to_ascii_lowercase();
    lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
        || lower == "metadata.google.internal"
}

/// Reduces a fetched page to readable text. Not a parser — it drops script and
/// style bodies, strips tags, and collapses whitespace, which is enough for
/// documentation and keeps a page of markup from eating the token budget.
fn strip_markup(body: &str) -> String {
    let mut out = String::with_capacity(body.len() / 2);
    let mut depth_tag = false;
    let lower = body.to_ascii_lowercase();
    let mut skip_to: Option<usize> = None;

    for (index, character) in body.char_indices() {
        if let Some(end) = skip_to {
            if index < end {
                continue;
            }
            skip_to = None;
        }
        if character == '<' {
            for (open, close) in [("<script", "</script>"), ("<style", "</style>")] {
                if lower[index..].starts_with(open) {
                    skip_to = lower[index..]
                        .find(close)
                        .map(|offset| index + offset + close.len());
                    break;
                }
            }
            if skip_to.is_some() {
                continue;
            }
            depth_tag = true;
            continue;
        }
        if character == '>' {
            depth_tag = false;
            out.push(' ');
            continue;
        }
        if !depth_tag {
            out.push(character);
        }
    }

    let collapsed: Vec<&str> = out.split_whitespace().collect();
    let text = collapsed.join(" ");
    text.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

/// Frameworks named by the manifests actually present. Cheap and shallow on
/// purpose: it points the model at what to read, it does not stand in for
/// reading it.
fn detect_frameworks(root: &Path, manifests: &[&str]) -> Vec<String> {
    let mut found = Vec::new();
    for manifest in manifests {
        let Ok(text) = std::fs::read_to_string(root.join(manifest)) else {
            continue;
        };
        let lower = text.to_ascii_lowercase();
        for (needle, label) in [
            ("\"next\"", "Next.js"),
            ("@remix-run", "Remix"),
            ("react-router", "React Router"),
            ("\"react\"", "React"),
            ("\"vue\"", "Vue"),
            ("\"svelte\"", "Svelte"),
            ("\"@angular/core\"", "Angular"),
            ("\"express\"", "Express"),
            ("\"fastify\"", "Fastify"),
            ("@nestjs/core", "NestJS"),
            ("\"vite\"", "Vite"),
            ("\"tailwindcss\"", "Tailwind CSS"),
            ("\"prisma\"", "Prisma"),
            ("\"drizzle-orm\"", "Drizzle"),
            ("\"jest\"", "Jest"),
            ("\"vitest\"", "Vitest"),
            ("\"playwright\"", "Playwright"),
            ("tauri", "Tauri"),
            ("axum", "Axum"),
            ("actix-web", "Actix Web"),
            ("django", "Django"),
            ("flask", "Flask"),
            ("fastapi", "FastAPI"),
        ] {
            if lower.contains(needle) && !found.iter().any(|entry| entry == label) {
                found.push(label.to_owned());
            }
        }
    }
    found
}

fn build_globs(patterns: &[String]) -> Result<Option<GlobSet>, String> {
    if patterns.is_empty() {
        return Ok(None);
    }
    if patterns.len() > MAX_EXTENSIONS {
        return Err("invalid_arguments: include_globs may contain at most 20 patterns".into());
    }
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        if pattern.trim().is_empty() || pattern.chars().count() > 120 {
            return Err("invalid_arguments: include_globs contains an invalid pattern".into());
        }
        builder.add(
            Glob::new(pattern)
                .map_err(|error| format!("invalid_arguments: invalid glob: {error}"))?,
        );
    }
    builder
        .build()
        .map(Some)
        .map_err(|error| format!("invalid_arguments: invalid glob set: {error}"))
}

fn path_selected(path: &str, prefix: Option<&str>, globs: Option<&GlobSet>) -> bool {
    if prefix.is_some_and(|prefix| path != prefix && !path.starts_with(&format!("{prefix}/"))) {
        return false;
    }
    globs.is_none_or(|patterns| patterns.is_match(path))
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

#[cfg(test)]
mod roster_tests {
    use super::*;

    /// Drift guard: the roster is derived from the catalog, so a tool added to
    /// `TOOL_CATALOG` without a routing line would be offered to the model in
    /// the schemas and silently omitted from the prompt.
    #[test]
    fn every_catalog_tool_has_a_roster_line() {
        let missing: Vec<&str> = TOOL_CATALOG
            .iter()
            .filter(|tool| roster_line(tool.name).is_none())
            .map(|tool| tool.name)
            .collect();
        assert!(
            missing.is_empty(),
            "tools missing a roster line: {missing:?}"
        );
    }

    #[test]
    fn roster_lists_only_the_available_tools() {
        let available = vec![
            LIST_PROJECT_FILES.to_owned(),
            INSPECT_PROJECT_PATHS.to_owned(),
        ];
        let rendered = roster(&available);
        assert!(rendered.contains("`list_project_files`"));
        assert!(rendered.contains("`inspect_project_paths`"));
        assert!(!rendered.contains("`read_project_files`"));
        assert!(!rendered.contains("`web_search`"));
        assert_eq!(rendered.lines().filter(|l| l.starts_with("- `")).count(), 2);
    }

    /// Verification needs both a draft to rehearse and a committed tree to
    /// export; without either there is nothing it could do.
    #[test]
    fn verification_requires_a_proposal_and_a_git_tree() {
        let git = Availability {
            probe: false,
            git: true,
            diagnostics: false,
        };
        let no_git = Availability {
            probe: false,
            git: false,
            diagnostics: false,
        };

        let with_both = ToolRegistry::from_parts(git, true, false, true, true);
        assert!(with_both.allows(VERIFY_PROPOSAL));

        let without_git = ToolRegistry::from_parts(no_git, true, false, true, true);
        assert!(!without_git.allows(VERIFY_PROPOSAL));

        let without_proposal = ToolRegistry::from_parts(git, true, false, false, true);
        assert!(!without_proposal.allows(VERIFY_PROPOSAL));

        // A non-agent request has no local tools at all.
        let no_agent = ToolRegistry::from_parts(git, false, false, true, true);
        assert!(!no_agent.allows(VERIFY_PROPOSAL));
    }

    /// The schema must offer exactly the two stages that exit. START runs
    /// forever, so it has no place inside a turn.
    #[test]
    fn verification_offers_only_build_and_test() {
        let git = Availability {
            probe: false,
            git: true,
            diagnostics: false,
        };
        let specs = specs(json!({"name": "propose_changeset"}), git, true, true);
        let verify = specs
            .iter()
            .find(|spec| spec["name"] == VERIFY_PROPOSAL)
            .expect("verify_proposal must be offered");
        assert_eq!(
            verify["parameters"]["properties"]["stage"]["enum"],
            json!(["build", "test"])
        );
        assert_eq!(verify["strict"], json!(true));
    }

    #[test]
    fn the_verification_budget_runs_out() {
        let mut budget = super::super::verify::VerifyBudget::default();
        assert!(budget.claim(2));
        assert!(budget.claim(2));
        assert!(!budget.claim(2));
        assert_eq!(budget.remaining(2), 0);

        // A zero budget disables verification without removing the tool.
        let mut none = super::super::verify::VerifyBudget::default();
        assert!(!none.claim(0));
    }

    #[test]
    fn a_tool_the_model_is_offered_is_a_tool_the_harness_will_run() {
        let registry = ToolRegistry::from_parts(
            Availability {
                probe: false,
                git: false,
                diagnostics: false,
            },
            true,
            // External access on: this is the configuration that offers
            // `fetch_url`.
            true,
            true,
            true,
        );
        for name in registry.available_names() {
            // Two are advertised without being dispatched here: `web_search`
            // is the provider's own, and `propose_changeset` ends the turn
            // instead of returning a result.
            if name == "web_search" || name == crate::changeset::schema::TOOL_NAME {
                continue;
            }
            assert!(
                is_local(&name),
                "`{name}` is offered to the model but the loop would refuse it"
            );
        }
        assert!(is_local(FETCH_URL));
        assert!(!is_local("web_search"));
        assert!(!is_local(crate::changeset::schema::TOOL_NAME));
    }

    #[test]
    fn roster_is_empty_without_tools() {
        assert!(roster(&[]).is_empty());
        assert!(roster(&["not_a_tool".to_owned()]).is_empty());
    }

    /// The create-before-proposing rule is the one routing fact the prompt
    /// contracts never state; it has to survive here.
    #[test]
    fn path_inspection_line_requires_checking_before_a_create() {
        let line = roster_line(INSPECT_PROJECT_PATHS).expect("line");
        assert!(line.contains("before proposing a create"));
    }

    /// Every tool description states when to reach for it, not just what it
    /// returns. The six original tools carried a `Trigger:` clause; the seven
    /// V4 tools did not, and none of them was ever selected.
    #[test]
    fn every_description_states_a_trigger() {
        let described = [
            DESC_LIST_PROJECT_FILES,
            DESC_SEARCH_PROJECT,
            DESC_INSPECT_SYMBOLS,
            DESC_READ_PROJECT_FILES,
            DESC_GET_GIT_CONTEXT,
            DESC_GET_RUN_DIAGNOSTICS,
            DESC_INSPECT_PROJECT_PATHS,
            DESC_SEARCH_PROJECT_TEXT,
            DESC_APPLY_PATCH_TO_PROPOSAL,
            DESC_INSPECT_PROPOSAL,
            DESC_UPDATE_PLAN,
            DESC_REQUEST_USER_INPUT,
            DESC_GET_CONTEXT_REMAINING,
            DESC_VERIFY_PROPOSAL,
        ];
        for description in described {
            assert!(
                description.contains("Trigger:"),
                "description without a Trigger clause: {}",
                &description[..60.min(description.len())]
            );
        }
    }
}

#[cfg(test)]
mod fetch_guard_tests {
    use super::{is_private_address, is_private_host, strip_markup};

    /// `fetch_url` takes an address the model chose and requests it from inside
    /// the user's machine. Without this guard that is a server-side request
    /// forgery primitive aimed at whatever the machine can reach — a cloud
    /// metadata endpoint, a router admin page, a service bound to localhost.
    #[test]
    fn a_name_that_resolves_into_the_private_range_is_judged_by_its_address() {
        // The name half cannot see this; the address half is what catches it.
        assert!(!is_private_host("intranet.example.com"));
        for address in ["10.0.0.5", "127.0.0.1", "169.254.169.254", "::1", "fd00::1"] {
            assert!(
                is_private_address(&address.parse().unwrap()),
                "{address} should be refused"
            );
        }
        for address in ["93.184.216.34", "2606:2800:220:1:248:1893:25c8:1946"] {
            assert!(
                !is_private_address(&address.parse().unwrap()),
                "{address} is public"
            );
        }
    }

    #[test]
    fn private_and_local_addresses_are_refused() {
        for host in [
            "localhost",
            "LOCALHOST",
            "app.localhost",
            "printer.local",
            "db.internal",
            "metadata.google.internal",
            "127.0.0.1",
            "127.53.1.9",
            "0.0.0.0",
            "10.0.0.1",
            "172.16.4.9",
            "172.31.255.255",
            "192.168.1.1",
            // Cloud metadata lives here on every major provider.
            "169.254.169.254",
            // Carrier-grade NAT.
            "100.64.0.1",
            "::1",
            "[::1]",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
        ] {
            assert!(is_private_host(host), "`{host}` must be refused");
        }
    }

    #[test]
    fn ordinary_public_hosts_are_allowed() {
        for host in [
            "example.com",
            "docs.rs",
            "api.github.com",
            "8.8.8.8",
            "1.1.1.1",
            "172.32.0.1",
            "100.128.0.1",
            "2606:4700:4700::1111",
        ] {
            assert!(!is_private_host(host), "`{host}` should be reachable");
        }
    }

    /// 172.16/12 is private but 172.32 is not, and 100.64/10 is shared address
    /// space while 100.128 is not. Off-by-one here is the whole guard.
    #[test]
    fn the_range_boundaries_are_right() {
        assert!(is_private_host("172.16.0.0"));
        assert!(is_private_host("172.31.255.255"));
        assert!(!is_private_host("172.15.255.255"));
        assert!(!is_private_host("172.32.0.0"));
        assert!(is_private_host("100.64.0.0"));
        assert!(is_private_host("100.127.255.255"));
        assert!(!is_private_host("100.63.255.255"));
        assert!(!is_private_host("100.128.0.0"));
        assert!(is_private_host("169.254.0.1"));
        assert!(!is_private_host("169.253.0.1"));
    }

    #[test]
    fn script_and_style_bodies_never_reach_the_model() {
        let page = "<html><head><style>.a{color:red}</style>\
                    <script>var secret = 'do not surface this';</script></head>\
                    <body><h1>Title</h1><p>Real  text   here.</p></body></html>";
        let text = strip_markup(page);
        assert!(!text.contains("do not surface this"));
        assert!(!text.contains("color:red"));
        assert!(text.contains("Title"));
        assert!(text.contains("Real text here."), "{text}");
        assert!(!text.contains('<'), "markup leaked: {text}");
    }

    #[test]
    fn entities_are_decoded_and_whitespace_collapsed() {
        let text = strip_markup("<p>a &amp; b</p>\n\n\n   <p>c&nbsp;d</p>");
        assert_eq!(text, "a & b c d");
    }
}
