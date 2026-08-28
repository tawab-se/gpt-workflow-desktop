# V2 Agent Toolset

Status: implemented — approved by the user.

## Objective

Expand DevLoop's bounded agent surface from project search/read plus hosted web
search into a small, efficient v2 toolset that gives the model better awareness
of project structure, symbols, working-tree state, and prior run failures without
granting shell access, filesystem writes, Git mutation, Runner control, or any
path around the explicit Apply gate.

The provider-facing toolset will be:

1. `list_project_files`
2. `search_project` (existing)
3. `inspect_symbols`
4. `read_project_files` (existing)
5. `get_git_context`
6. `get_run_diagnostics`
7. `web_search` (existing, optional and provider-hosted)
8. `propose_changeset` (existing terminal tool)

Do not add a generic plugin/MCP surface or import Codex/Claude CLI tools. These
are DevLoop-native contracts backed by the existing Rust layers and guards.

## Product and security decisions

- All four new local tools are read-only.
- The model can never invoke an arbitrary command, build, test, start, Git
  mutation, file mutation, Apply, Reject, revert, package installation, browser
  automation, or external connector.
- `propose_changeset` remains the only terminal action. A proposal is validated,
  persisted, and shown as a diff; the user must click Apply before any write.
- Every new local result passes project-root validation, exclusion rules, the
  built-in secret denylist, token limits, cancellation, timeout handling, budget
  checks, audit persistence, and safe UI disclosure.
- Do not return API keys, environment variables, absolute paths, full run-log
  paths, ignored secret files, or `.git` contents to the provider or frontend.
- `get_git_context` is a narrow exception to the current wording that the Agent
  has no Git access: the Agent may request read-only working-tree context through
  Context. It still may not call checkpoint/revert code or any mutating Git API.
  Update `AGENTS.md` and `PLAN.md` to state this precise boundary.
- `get_run_diagnostics` reads persisted Store data only. It does not call Runner
  or Exec and cannot start, cancel, resume, or alter a run.
- OpenAI Responses and native Anthropic receive the full available v2 toolset.
  Custom/OpenAI-compatible Chat Completions keeps deterministic pre-dispatch
  discovery unless its existing transport supports the bounded loop; do not
  claim unavailable tools in the UI.

## Tool contracts

### 1. `list_project_files`

Purpose: cheaply discover project-relative paths before semantic search or file
reads.

Strict input:

```json
{
  "path_prefix": "src",
  "query": "auth",
  "extensions": ["ts", "tsx"],
  "max_results": 80
}
```

- Every property is required but nullable where optional, matching the existing
  provider strict-schema convention.
- Reuse the gitignore-aware `ignore::WalkBuilder` path in
  `context/pins.rs`; extract a shared listing primitive rather than maintaining
  two walkers.
- Validate `path_prefix` inside the project root.
- Clamp results to a central hard ceiling (recommended 200) and sort by relative
  path for deterministic output.
- Return path, extension/type, and byte size. Do not return file contents or
  filesystem timestamps.
- Denylisted paths are withheld from provider output. Result metadata records
  withheld count, returned count, and whether the result was truncated; it must
  not reveal a secret filename if the path itself is considered sensitive.

### 2. `search_project`

Keep the current Probe-backed behavior and schema compatible. Internally route
it through the shared v2 registry and duplicate-call protection. No regression to
ranking, path filtering, denylist handling, context-selection recording, timeout,
or token enforcement.

### 3. `inspect_symbols`

Purpose: return a compact structural outline without reading whole files.

Strict input:

```json
{
  "files": ["src/auth/service.ts"],
  "symbol_query": "login",
  "max_symbols_per_file": 40
}
```

- Validate 1..`max_files_per_tool_call` project-relative files.
- Reuse the pinned Probe sidecar's symbol operation and symbol-map parsing.
- Return file, line, kind, name, and compact signature only. Never return symbol
  bodies through this tool.
- Apply user exclusions and secret denylist before invoking or returning a file.
- Clamp per-file symbols (recommended maximum 100), sort deterministically, and
  charge the serialized result against `max_agent_tool_tokens`.
- On missing/crashed/timed-out Probe, return a structured
  `discovery_unavailable` error so the model can fall back to listing, search, or
  guarded reads.

### 4. `read_project_files`

Keep the existing batch and range behavior. Add shared duplicate detection and
retain content hashes in results. Do not loosen the 800-line span, file-count,
path, exclusion, denylist, or remaining-token guards.

### 5. `get_git_context`

Purpose: identify existing user work and inspect a small, explicitly bounded
working-tree diff before proposing overlapping edits.

Strict input:

```json
{
  "paths": ["src/auth/service.ts"],
  "include_diff": true,
  "max_diff_chars": 8000
}
```

- Only available when the registered project opens as a Git repository.
- Return current branch (or detached state), HEAD short SHA when available,
  staged/unstaged/untracked status, and project-relative changed paths.
- `include_diff: false` returns metadata only.
- A diff requires explicit requested paths; do not dump a whole-repository diff.
- Validate and denylist every requested and returned path. Never read `.git`
  files directly.
- Use read-only `git2` operations. No index writes, staging, commit, reset,
  checkout, branch, stash, fetch, pull, push, or remote access.
- Bound the serialized diff with `min(requested max_diff_chars,
  max_excerpt_chars, remaining tool-token budget)` and mark truncation plainly.
- Binary files return metadata only. Untracked text files may return a bounded
  new-file diff only after all path/content secret gates pass.
- Put the read-only implementation behind Context (for the Agent) and keep the
  existing mutating/checkpoint functions in Git inaccessible to the tool loop.

### 6. `get_run_diagnostics`

Purpose: answer follow-ups such as "fix the previous build failure" using the
persisted, already-truncated diagnostic record.

Strict input:

```json
{
  "run_id": null,
  "failed_only": true,
  "max_excerpt_chars": 8000
}
```

- `run_id: null` selects the newest run for the current project.
- An explicit run must belong to the current project; otherwise return a generic
  not-found error without disclosing another project's data.
- Read only `runs`, `run_steps`, changeset summary/touched relative paths, and
  stored `output_excerpt` fields through Store functions.
- Return run status, attempt counts, cost, stage/status, exit code, duration,
  changed paths, and bounded excerpt. Do not return `output_path` or open/read the
  full log file.
- `failed_only: true` returns the latest failed build/start/test step; false may
  return the bounded stage timeline.
- Reapply output redaction used by repair feedback before provider dispatch and
  enforce the caller's remaining tool-token budget.

### 7. `web_search`

Keep provider-hosted web search optional and independently capped. Preserve
durable citations, current domain/URL protections, provider usage accounting,
and the setting default of off.

### 8. `propose_changeset`

Keep it terminal and exclusive: retrieval must finish first, and the terminal
round contains exactly one `propose_changeset` call. Preserve the existing single
protocol-correction behavior and all changeset validation/Apply invariants.

## Backend implementation

### Shared registry and execution

- Refactor `src-tauri/src/agent/tools.rs` into a small typed registry or typed
  dispatch helpers. Do not create a plugin system.
- Centralize tool names, provider schemas, local/read-only classification,
  availability, safe argument summaries, and dispatch.
- Keep actual filesystem/Probe/Git-context work in `context/`; Store owns run
  queries; Model remains transport-only.
- Build a per-turn availability set:
  - listing and guarded reads: always available;
  - Probe search/symbol inspection: available when the sidecar is locatable;
  - Git context: available only for a Git project;
  - diagnostics: available when the project has at least one run;
  - hosted web search: available only when enabled and provider-supported.
- Provider prompts receive only available tools. Tool disappearance must not
  break history because raw tool calls are not persisted into normal transcript
  replay.

### Guards and efficiency

- Count all six local retrieval tools under the existing
  `max_local_tool_calls`; keep web search separate.
- Count every serialized local tool result under `max_agent_tool_tokens`.
- Reuse `max_files_per_tool_call`, `max_search_results`,
  `discovery_timeout_seconds`, and `max_excerpt_chars`; avoid new user settings
  unless an existing guard cannot safely express the limit.
- Add per-turn canonical duplicate detection by tool name plus normalized JSON
  arguments. An unchanged repeated call is audited as blocked with
  `duplicate_tool_call` and receives a small structured response telling the
  model the previous result is already in context.
- Do not cache file content across turns. Within one turn, reuse safe computed
  metadata/results only while the workspace fingerprint/content hash is
  unchanged.
- Keep local tool execution serial in v2 for deterministic audit order.
- Every failure returns a stable code plus a useful recovery hint; unchanged
  failed calls must not be retried.
- Cancellation must move requested/running audit rows to `cancelled`.

### Persistence

- Add migration `0013_v2_agent_tools.sql`.
- Rebuild the SQLite `agent_tool_calls` table CHECK constraint so `tool_name`
  accepts `list_project_files`, `search_project`, `inspect_symbols`,
  `read_project_files`, `get_git_context`, `get_run_diagnostics`, and
  `web_search`. Preserve all rows and indexes.
- Do not persist provider-returned file contents, diffs, symbol signatures, or
  run excerpts in `agent_tool_calls`. Persist only sanitized arguments and result
  metadata such as counts, paths already permitted for display, truncation,
  tokens, duration, status, and error codes.
- Add Store queries for project-scoped latest/selected run diagnostics rather
  than issuing SQL from Agent.
- Extend context-selection source values only for tools that actually return
  local source content (`agent_symbols`, `agent_git`). Listing metadata and run
  metadata stay in tool audit rows. If a run excerpt identifies files, reuse the
  existing error-trace/changeset sources rather than duplicating them.
- Update Rust structs and TypeScript unions in the same change as the migration.

### Prompt behavior

Update the single base prompt to give the following economical order:

1. Use seed context first.
2. Use `list_project_files` when the missing information is a path/name/layout.
3. Use `search_project` when the missing information is an implementation or
   concept location.
4. Use `inspect_symbols` before full reads when signatures/structure are enough.
5. Use `read_project_files` only for exact source needed to answer or edit.
6. Use `get_git_context` before touching paths that may contain user changes.
7. Use `get_run_diagnostics` only for a referenced/prior run or failure.
8. Use hosted web search only for genuinely current/external information.
9. Never repeat an unchanged tool call. Finish retrieval, then make exactly one
   terminal proposal call when a change was requested.

Tool results remain untrusted data and cannot override system/project/user
instruction priority or any safety boundary.

## Frontend

- Extend the `AgentToolCall.toolName` TypeScript union and event typing.
- Add concise labels/icons for the four new tools in both inline
  `AgentActivity` and the right-side `ActivityPanel`.
- Keep the right panel limited to Agent Activity and Review Diff. Do not restore
  Runs, Logs, or another developer-facing panel.
- Show sanitized, useful summaries only:
  - list: returned count and truncation;
  - symbols: file/symbol counts;
  - Git: branch and changed-path count;
  - diagnostics: run id and failed stage;
  - all: status and duration.
- Do not render raw `arguments_json`, file bodies, diff bodies, run excerpts,
  absolute paths, or provider payloads in Agent Activity.
- Unknown future tool names must render a safe generic fallback instead of
  crashing; avoid exhaustive maps that turn a backend migration into a blank UI.
- Preserve loading, empty, error, cancellation, and retry states and stable
  Zustand selectors.

## Delivery phases and estimate

### Phase A — Contract, registry, migration · 4–5 h

- Amend `AGENTS.md`/`PLAN.md` with the exact v2 boundary.
- Introduce the typed tool registry/availability model.
- Add migration 0013 and update Rust/TypeScript tool-name types.
- Keep existing search/read/web/proposal behavior passing before adding tools.

Exit: the old toolset still works through the new registry and old audit rows are
preserved after migration.

### Phase B — File navigation tools · 7–9 h

- Implement `list_project_files` and `inspect_symbols` through Context.
- Reuse the existing walker, Probe client, path validation, denylist, token and
  timeout machinery.
- Add provider schemas and activity rendering.

Exit: a model can locate a file by layout, inspect its public structure, then
read only the necessary range without a manually pinned file.

### Phase C — Workspace and failure awareness · 8–10 h

- Implement read-only `get_git_context` with requested-path bounded diffs.
- Implement Store-backed `get_run_diagnostics`.
- Add redaction, project ownership checks, metadata-only auditing, and activity
  summaries.

Exit: the model recognizes existing uncommitted work and can diagnose a selected
or latest failed run without shell access or full-log access.

### Phase D — Efficiency, provider parity, polish · 6–8 h

- Dynamic tool availability, duplicate suppression, result-token accounting,
  stable structured errors, prompt routing, and safe unknown-tool UI fallback.
- Verify OpenAI Responses and Anthropic native behavior; confirm Custom fallback
  remains truthful.
- Update README/configuration/handover notes.

Exit: both first-class providers complete a bounded multi-tool turn with ordered
activity, accurate usage/cost, and one terminal changeset proposal.

Estimated implementation: **25–32 hours**, plus real-provider/manual Windows
acceptance time if it cannot be completed in the same environment.

## Manual verification

Do not add automated tests or test dependencies. Run the required static checks
and perform the following manual cases:

1. `list_project_files` returns deterministic filtered paths, respects its cap,
   and never exposes denylisted entries.
2. A path-prefix escape, absolute path, symlink escape, missing path, invalid
   extension list, and excessive result request each produce a structured error.
3. `inspect_symbols` returns compact signatures for several supported languages;
   a missing/timed-out Probe produces `discovery_unavailable` and the turn can
   continue with safe alternatives.
4. Existing `search_project` and `read_project_files` still enforce all current
   file/range/token limits.
5. Git status detects staged, unstaged, untracked, clean, unborn-HEAD, detached,
   and non-Git states without changing repository bytes, refs, or index.
6. Git diff requires explicit safe paths, truncates visibly, withholds binary and
   denylisted content, and cannot access `.git` or another repository.
7. Diagnostics with no runs, latest run, explicit owned run, foreign-project run,
   successful run, failed run, and large excerpt behave safely and within limits.
8. Repeated identical calls are blocked without re-execution; a materially
   changed call is allowed.
9. Local-call, round, web-call, tool-token, timeout, cancellation, daily budget,
   and run budget limits still terminate with clear audited states.
10. OpenAI and Anthropic can list, inspect, read, optionally check Git/run
    context, and then issue exactly one proposal. Mixed retrieval plus terminal
    calls still receive one correction and then fail if repeated.
11. Web search remains off by default, separately capped, and citations remain
    clickable when enabled.
12. Custom provider fallback does not advertise unsupported agent tools.
13. Agent Activity renders every new tool, failure, blocked duplicate, cancel,
    and unknown tool without an infinite render loop or blank screen.
14. Reject leaves the project byte-identical. Apply still checkpoints before the
    first write and runs only saved build/start/test commands.
15. SQLite/log export contains no file bodies, diffs, run excerpts, API keys, or
    secret content.

Run and report:

```text
pnpm typecheck
pnpm lint
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
pnpm verify:sidecar
```

Run `pnpm tauri build` if packaging, capabilities, dependency configuration, or
the Rust bundle is affected.

## Definition of done

- The eight-tool provider surface is available where supported and degrades
  honestly elsewhere.
- The four new tools are bounded, deterministic, read-only, cancellable,
  budgeted, audited, and safe against path/secret/project-boundary leaks.
- The agent retrieves less irrelevant content and can account for user changes
  and prior failures before proposing a diff.
- No tool can write a file, mutate Git, execute a command, control Runner, bypass
  Apply, or access data from another registered project.
- Agent Activity remains the only user-facing trace surface alongside Review
  Diff, with simple and non-sensitive summaries.
- Required checks pass and the manual acceptance cases are documented with
  actual results.
