# V4 — Expanded capability toolset and proposal workspace

Status: proposed — execute only after explicit user approval.

## Objective

Give DevLoop substantially more Codex-like project awareness and iterative edit
planning while preserving its defining safety boundary: the model may inspect
the project and build a proposed changeset, but it may never write to the
project, execute arbitrary commands, mutate Git, or bypass Review Diff → Apply.

This plan specifically fixes the current inability to answer explicit questions
such as “does this exact path exist?” and lets the model safely rehearse file
creation, replacement, patching, and deletion against an in-memory overlay
before it submits the final changeset.

This is capability parity, not literal tool parity with Codex. OpenAI's current
Responses surface includes function tools and hosted tools such as web/file
search, shell, apply patch, code interpreter, computer use, MCP, skills, and tool
search. DevLoop should expose only the subset that fits its local, review-first
product contract. References:

- https://developers.openai.com/api/reference/cli/resources/responses/methods/create
- https://developers.openai.com/api/docs/models/gpt-5.6-sol

## Current baseline and actual gaps

The implemented tool surface is:

1. `list_project_files`
2. `search_project`
3. `inspect_symbols`
4. `read_project_files`
5. `get_git_context`
6. `get_run_diagnostics`
7. optional hosted `web_search`
8. terminal `propose_changeset`

`propose_changeset` already accepts `create`, `replace`, `patch`, and `delete`
edits. A valid `create` proposal is displayed as a diff and is written only
after Apply. Therefore, the missing capability is not a direct `create_file`
tool. The important gaps are:

- no exact, cheap path stat/existence operation;
- no deterministic literal/regex text search comparable to `rg`;
- no safe way to test several dependent edits against a virtual working tree;
- no tool for inspecting the draft diff and validation state before terminal
  submission;
- existing list/read tools cannot see files created or changed in a virtual
  draft, so later reasoning would otherwise observe stale disk state;
- no bounded control tools for maintaining a visible plan, asking one focused
  blocking question, or inspecting the harness limits remaining in the turn;
- Custom/OpenAI-compatible Chat Completions providers do not currently run the
  bounded multi-round local-tool loop;
- the registry is still a hand-built list rather than a compact typed catalog
  carrying classification, availability, schema, audit policy, and execution
  policy together.

## Non-negotiable boundaries

- No tool writes to the registered project before the user clicks Apply.
- No automatic Apply, approval bypass, or alternate write path is introduced.
- No arbitrary shell, terminal, package installation, process execution, or
  model-supplied command is introduced.
- The only commands DevLoop may run remain the user's saved build/start/test
  commands, and only through the existing post-Apply Runner.
- No Git mutation, checkout, reset, commit, branch, stash, fetch, pull, push, or
  remote access is exposed to the model.
- No MCP, plugin marketplace, skills runtime, browser/computer control, code
  interpreter, container, or hosted file-search/vector store is added.
- Every local path remains project-relative, root-confined, symlink-safe,
  exclusion-aware, and denylist-checked.
- Every content-bearing result remains bounded, revision-tagged, token-counted,
  cancellable, audited without content, and treated as untrusted evidence.
- `propose_changeset` remains the only terminal action that creates a durable
  proposal for the user.
- No raw file bodies, diffs, prompts, tool results, or secrets are persisted in
  agent audit rows.

## Target tool surface

Keep the eight current tools, make the applicable project-reading tools aware
of the turn-local proposal overlay, and add seven focused tools:

9. `inspect_project_paths` — exact path existence/type/revision checks.
10. `search_project_text` — deterministic literal or bounded regex search.
11. `apply_patch_to_proposal` — mutate only a turn-local virtual overlay.
12. `inspect_proposal` — inspect the virtual draft's validation and diff.
13. `update_plan` — maintain a concise turn-local execution plan.
14. `request_user_input` — pause for one focused user decision when required.
15. `get_context_remaining` — report exact remaining harness ceilings.

The final model-visible surface is fifteen tools when every optional capability
is available, and remains small enough to send eagerly. Availability is still
selected per request: hosted web search is provider/setting dependent,
proposal tools are available only for proposal-capable turns, and
`request_user_input` is unavailable in non-interactive repair execution. Do not
add tool search or deferred loading until measured schema size demonstrates a
real need.

Do not add a model-facing `cancel_current_operation` tool. Cancellation remains
a user-owned UI/harness action; an agent cancelling its own turn is not a useful
capability and would complicate truthful terminal outcomes.

## Overlay-aware existing tools

The proposal workspace becomes the effective read view for compatible project
tools after the first successful draft mutation:

- `list_project_files` merges draft-created paths, hides draft-deleted paths,
  and reports overlay size/revision metadata for replaced or patched files.
- `read_project_files` reads the overlay first and returns a `proposal:...`
  revision for draft content; untouched paths continue to use safe disk
  evidence and existing revision deduplication.
- `inspect_project_paths` resolves state and operation compatibility against
  the overlay first, then disk.
- `search_project_text` searches the effective overlay view: draft content for
  touched paths plus safe disk content for untouched paths.

`search_project` and `inspect_symbols` remain Probe-backed views of disk in this
phase. Their results must disclose `proposalState: "disk_snapshot"` and the
current draft paths when an overlay exists, so the model does not mistake stale
semantic/symbol results for the proposed state. `get_git_context` deliberately
continues to describe the real working tree only.

## Tool contracts

### 1. `inspect_project_paths`

Purpose: answer exact existence and edit-compatibility questions without reading
file contents.

Strict input:

```json
{
  "paths": [
    { "path": "src/example.ts", "intended_operation": "create" }
  ]
}
```

`intended_operation` is nullable and, when present, is one of `create`,
`replace`, `patch`, or `delete`.

Return, per requested path:

```json
{
  "path": "src/example.ts",
  "state": "file | directory | missing | denied | unsafe",
  "sizeBytes": 1200,
  "lineCount": 42,
  "revision": "git-blob:...",
  "operationAllowed": true,
  "validationCode": null
}
```

Rules:

- Accept 1..`max_files_per_tool_call` paths.
- Preserve input order and return one result for each input.
- Normalize relative paths lexically first. For missing targets, canonicalize
  the nearest existing parent and prove it remains inside `root_path`.
- Refuse absolute paths, `..`, alternate data streams, unsafe Windows prefixes,
  and symlink escapes.
- A denied path returns `denied` without reading it or returning metadata that
  was not already supplied by the caller.
- `revision` is returned only for a readable, allowed file and uses the same
  content-revision algorithm as project evidence.
- `operationAllowed` and `validationCode` reuse Changeset's actual operation
  rules. Do not duplicate a weaker validator inside Agent.
- This tool is read-only and must not create a missing path.

Stable errors: `invalid_arguments`, `invalid_path`, `too_many_paths`.

### 2. `search_project_text`

Purpose: provide an `rg`-like exact search when semantic Probe search is the
wrong retrieval strategy—for identifiers, error strings, config keys, import
paths, and exact call sites.

Strict input:

```json
{
  "query": "createRoot(",
  "mode": "literal",
  "path_prefix": "src",
  "include_globs": ["*.ts", "*.tsx"],
  "case_sensitive": true,
  "context_lines": 2,
  "max_results": 40
}
```

Rules:

- `mode` is `literal` or `regex`; default behavior is represented explicitly in
  the strict request schema rather than inferred from omitted fields.
- Implement in-process with the existing gitignore-aware walker and Rust's
  linear-time regex engine, or extend the pinned Probe sidecar only if its
  verified version exposes an equivalent stable JSON operation. Never spawn the
  user's shell or a system `rg` executable.
- Bound query length, regex size, path/glob count, context lines, files scanned,
  bytes scanned, results, elapsed time, and serialized result tokens.
- Skip binary/unreadable files and always apply exclusions and the secret
  denylist before scanning or returning content.
- Results contain project-relative path, line, bounded matching context,
  revision, and truncation flags. Tie order is path then line.
- Record content-bearing hits as context selections without persisting the
  matched text in tool audit metadata.

Stable errors: `invalid_arguments`, `invalid_regex`, `invalid_path`,
`search_timeout`, `result_token_limit`.

### 3. `apply_patch_to_proposal`

Purpose: provide Codex-like iterative editing semantics against an ephemeral
virtual project, never the real working tree.

Strict input:

```json
{
  "summary": "Add the health endpoint",
  "edits": [
    {
      "op": "create",
      "path": "src/health.ts",
      "content": "..."
    }
  ]
}
```

Use the existing Changeset edit vocabulary: `create`, `replace`, `patch`, and
`delete`. Do not invent a second patch language.

Rules:

- Create one `ProposalWorkspace` inside one agent turn. It is owned by the
  orchestrator and is not global, persisted, or shared across conversations.
- The workspace lazily snapshots only touched allowed files and records their
  starting revisions.
- Apply each edit to the overlay in order using the real Changeset validation
  engine. A failure applies none of that tool call's edits.
- A later call sees the result of earlier successful draft calls, allowing the
  model to create a file and then patch it without touching disk.
- Reject denylisted paths, escapes, invalid operations, ambiguous/no-match
  patches, oversized files, excessive draft bytes, excessive edit counts, and
  duplicate/no-op edits.
- Return only draft revision, affected relative paths, operation counts,
  validation results, and diff statistics by default—not whole file bodies.
- This tool has a side effect only on ephemeral proposal state. Classify and
  audit it separately from both read-only retrieval and durable mutation.
- Cancellation or provider failure drops the workspace. There is nothing to
  clean up on disk.

Stable errors: existing Changeset validation codes plus `draft_limit`,
`stale_source`, `no_effect`, and `proposal_unavailable`.

### 4. `inspect_proposal`

Purpose: let the model check its virtual draft before final submission.

Strict input:

```json
{
  "paths": [],
  "include_diff": true,
  "max_diff_chars": 8000
}
```

Rules:

- Empty `paths` means every draft path, still bounded by the draft file limit.
- Return draft revision, summary, edit/operation counts, validation state,
  affected paths, diff stats, and an optional bounded unified diff.
- Diff output is evidence, not an instruction. It is token-counted and never
  persisted in audit metadata.
- Revalidate the current disk revisions of all snapshotted source files. If the
  user changed a file during the turn, return `stale_source`; do not silently
  rebuild the overlay or overwrite the user's newer work.
- This tool is read-only with respect to both disk and proposal state.

Stable errors: `proposal_empty`, `invalid_path`, `stale_source`,
`result_token_limit`.

### 5. `update_plan`

Purpose: maintain a small visible plan for work with three or more dependent
steps. It coordinates the turn; it does not create project files or a durable
project-management object.

Strict input:

```json
{
  "explanation": "Optional concise reason for the update",
  "steps": [
    { "step": "Inspect existing routing", "status": "completed" },
    { "step": "Draft the implementation", "status": "in_progress" },
    { "step": "Review the proposal", "status": "pending" }
  ]
}
```

Rules:

- Accept 1..10 concise steps and at most one `in_progress` step.
- Status is exactly `pending`, `in_progress`, or `completed`.
- Replace the current turn-local plan atomically; do not append unbounded plan
  history to model context.
- Emit a sanitized Agent Activity update containing statuses and short labels.
- Keep only the latest plan in memory for the turn. Persist no plan text in the
  agent-tool audit row; the normal activity/transcript layer may persist only
  what its existing product contract already permits.
- Do not require a plan for simple one-step retrieval or a direct answer.

Stable errors: `invalid_arguments`, `too_many_steps`, `invalid_plan_state`.

### 6. `request_user_input`

Purpose: ask one focused question only when a missing user decision would
materially change the proposed result and safe progress cannot continue.

Strict input:

```json
{
  "question": "Which authentication flow should the proposal preserve?",
  "options": [
    { "label": "Existing session flow", "description": "Keep current behavior" },
    { "label": "Token flow", "description": "Use the newer token path" }
  ]
}
```

Rules:

- Accept exactly one short question per call, zero or 2..3 mutually exclusive
  options, and always allow a free-form user answer in the UI.
- The orchestrator pauses that turn and emits a typed request event. It resumes
  only with the matching typed response, or terminates as cancelled if the user
  cancels, closes the app, changes project/conversation, or interrupts the turn.
- Never invoke this tool during automatic repair, reformat, or limit
  finalization. Those paths must remain deterministic and non-interactive.
- Return the answer to the provider as user-authored evidence with higher
  authority than retrieved content. Do not treat it as a project instruction
  that can loosen safety, permissions, budgets, or the Apply gate.
- Do not persist the question or answer in `agent_tool_calls` arguments or
  result metadata. Persist only request/response status, duration, option count,
  and cancellation code. If conversation history needs the answer after the
  turn, store it through the existing message layer as user-authored content,
  not as an audit payload.
- Only one input request may be pending per conversation. A repeated unchanged
  question is blocked.

Stable errors: `invalid_arguments`, `input_already_pending`, `cancelled`,
`interaction_unavailable`.

### 7. `get_context_remaining`

Purpose: report harness-known limits so the model can stop exploring and finish
truthfully before hitting a ceiling. It does not estimate the provider's hidden
context window.

Strict input:

```json
{}
```

Return:

```json
{
  "roundsRemaining": 3,
  "localToolCallsRemaining": 7,
  "toolResultTokensRemaining": 9400,
  "webSearchCallsRemaining": 2,
  "proposal": {
    "active": true,
    "filesRemaining": 12,
    "editsRemaining": 35,
    "bytesRemaining": 180000
  }
}
```

Rules:

- Values come from the orchestrator's actual counters and hard ceilings; never
  ask the model to calculate them.
- Do not expose prompt bodies, hidden reasoning, secrets, prices, absolute
  paths, or a guessed provider context-window size.
- Count the call under the local-call ceiling, but return a compact result that
  consumes negligible tool-result budget.
- Safe to retry only after another call changes at least one counter or the
  proposal revision; unchanged duplicate calls are blocked normally.

Stable errors: `context_unavailable`.

### 8. Terminal `propose_changeset`

Preserve the direct schema path for single-call/Custom compatibility, and add a
draft-finalization alternative:

```json
{
  "summary": "Add the health endpoint",
  "draft_revision": "proposal:...",
  "edits": null
}
```

or the current direct form with `draft_revision: null` and `edits: [...]`.

Rules:

- With a draft revision, expand the validated overlay into the existing
  provider-neutral `Changeset` type inside the harness.
- Require an exact current draft revision; stale or unknown revisions fail.
- Recheck all starting file revisions immediately before creating the durable
  proposal row.
- The durable result remains `status = proposed`; no project file is written.
- Existing local validation, diff generation, reformat retry, superseding, and
  Apply behavior remain unchanged.
- The terminal call must still be alone in its round.

## Registry architecture

Replace parallel name/schema/dispatch conditionals with one typed catalog:

```rust
enum ToolAuthority {
    ReadProject,
    ReadExternal,
    MutateProposalOverlay,
    ControlTurn,
    FinalizeProposal,
}

struct ToolDefinition {
    name: ToolName,
    authority: ToolAuthority,
    availability: AvailabilityRule,
    schema: fn() -> Value,
    description: &'static str,
    audit_policy: AuditPolicy,
    budget_class: BudgetClass,
}
```

The selected per-request registry must remain the single source for:

- provider tool schemas;
- prompt runtime permissions and available names;
- prompt manifest tool names and capability flags;
- tool classification and terminal/mixed-call rules;
- call and token budget accounting;
- argument sanitization and audit policy;
- UI-safe tool labels/categories;
- dispatch eligibility.

Do not create a plugin system or dynamic external registry. This is a static
DevLoop-native catalog.

## Orchestrator changes

- Add a turn-local `ProposalWorkspace` beside duplicate-call and revision state.
- Add turn-local plan state and a single pending user-input request owned by
  the orchestrator, never by React component state alone.
- Continue executing local tools serially for deterministic ordering.
- Count all seven new tools under the local-call ceiling. Count content-bearing
  path/search/proposal inspection results under the result-token ceiling;
  `update_plan`, `request_user_input`, and `get_context_remaining` return only
  compact control results.
- Give proposal-overlay mutation its own hard ceilings for draft files, edits,
  total content bytes, and diff characters. Prefer internal constants derived
  from existing file/token limits instead of new user settings.
- Duplicate suppression must include the active proposal revision. The same
  read at the same revision is a duplicate; the same inspection after a draft
  change is not.
- Retrieval plus overlay mutation may occur in intermediate rounds. Terminal
  `propose_changeset` must remain the only call in the final proposal round.
- A pending `request_user_input` suspends provider dispatch without consuming an
  agent round. Resumption must recheck cancellation, active project,
  conversation ownership, budget, source revisions, and proposal freshness.
- One protocol correction remains the maximum for malformed/mixed terminal
  behavior.
- Limit finalization, cancellation, cost accounting, retries, and durable
  citations remain unchanged.

## Custom provider capability

Add a bounded Chat Completions agent adapter only after the new tools are stable
on OpenAI Responses and Anthropic.

- Reuse the same selected registry, `ToolExecution`, proposal workspace,
  budgets, duplicate suppression, audit, cancellation, and terminal rules.
- Map assistant `tool_calls` and `tool` result messages using conservative
  OpenAI-compatible shapes.
- Do not assume parallel calls, Responses reasoning items, hosted web search,
  or provider-native citations.
- Detect tool incompatibility only from specific unsupported `tools`/
  `tool_choice` response errors. Do not reinterpret every provider 400 as lack
  of tool support.
- On a clearly incompatible endpoint, fall back to the existing deterministic
  seed-context + single proposal path and record `no_agent_loop_single_call` in
  the prompt manifest and activity state.
- Keep the UI simple: no per-tool toggles or provider capability matrix in Basic
  settings. Surface one concise reduced-capability notice when fallback occurs.

## Data and persistence

- Add the next migration after the current highest migration to extend
  `agent_tool_calls.tool_name` for the seven new names. Preserve all rows and
  indexes.
- Do not add a proposal-draft table. Draft state is deliberately turn-local and
  disposable.
- Continue persisting durable proposals only through `changesets` and `edits`.
- Persist sanitized arguments and result metadata only. For overlay tools,
  metadata may include draft revision, affected relative paths, counts,
  validation codes, truncation, tokens, duration, and status—not content or
  diff bodies.
- Update Rust store types, generated/frontend TypeScript unions, export paths,
  and migration constraints together.

## UI behavior

Keep the right panel limited to Agent Activity and Review Diff.

- Add concise activity labels: Checking paths, Searching text, Drafting
  proposal, Reviewing proposal, Updating plan, Waiting for your answer, and
  Checking limits.
- Distinguish read-only activity from “Draft only — project unchanged.”
- Never show raw arguments, source, draft file bodies, or diff bodies in Agent
  Activity.
- Render the latest plan compactly inside Agent Activity rather than adding a
  new right-panel tab.
- Render a focused input card/dialog for `request_user_input`, disable duplicate
  submission, and restore the normal composer after answer or cancellation.
- The actual Review Diff remains the sole user-facing full diff and appears only
  after terminal proposal validation.
- Show a small capability fallback message for Custom endpoints that reject
  tool calling.
- Preserve unknown-tool fallback rendering and stable Zustand selectors.

## Delivery phases

### Phase A — Registry, path, lexical, and control tools · 9–12 hours

- Add `inspect_project_paths` and `search_project_text`.
- Refactor the registry into the typed static catalog.
- Add `update_plan`, `request_user_input`, and `get_context_remaining`, including
  typed pause/resume IPC and the compact Activity UI.
- Add migration/type/UI activity support for these five tools.
- Preserve all current eight tools and provider behavior.

Exit criteria: the agent can deterministically confirm a path is missing or
present, determine whether `create`/`patch` is valid, locate exact identifiers,
maintain a visible plan, ask one blocking question, inspect its remaining
limits, and then submit a valid direct changeset without any project write.

### Phase B — Ephemeral proposal workspace · 12–16 hours

- Extract reusable pure Changeset validation/application primitives.
- Implement `ProposalWorkspace`, `apply_patch_to_proposal`, and
  `inspect_proposal`.
- Add draft-revision finalization to `propose_changeset` while retaining direct
  edits compatibility.
- Add stale-source detection and overlay limits.
- Make list/read/path/lexical-search operations resolve against the effective
  overlay view and mark Probe-backed semantic/symbol results as disk snapshots.

Exit criteria: the agent can build a dependent multi-file draft, including new
files, inspect its virtual diff, and produce the same durable proposed
changeset—while the real project remains byte-identical before Apply.

### Phase C — Custom Chat Completions agent loop · 7–10 hours

- Implement the conservative generic multi-round adapter.
- Add precise unsupported-tool fallback and reduced-capability reporting.
- Verify at least one Mistral/OpenAI-compatible endpoint with real credentials.

Exit criteria: a compatible Custom provider can use local read/draft tools and
finish with one proposal; an incompatible provider falls back without breaking
chat or pretending tools ran.

### Phase D — Hardening, documentation, and acceptance · 5–7 hours

- Complete audit redaction, cancellation, limits, provider parity, activity UI,
  migration upgrade, and documentation.
- Extend `docs/prompt-evaluation.md` with path, lexical search, overlay, stale
  source, and Custom fallback scenarios.
- Update `AGENTS.md`, `PLAN.md`, `README.md`, and `STATUS.md` with actual results.

Estimated total: **33–46 hours**, plus real-provider and Windows acceptance time.

## Manual acceptance

Do not add automated test infrastructure. Use disposable Git and non-Git
projects containing ordinary source plus denylisted and symlink fixtures.

1. Exact existing file, directory, missing file, excluded file, denylisted file,
   absolute path, `..`, alternate-data-stream path, and symlink escape return the
   correct safe state.
2. `create` is allowed only for a safe missing target; replace/patch/delete only
   for a safe existing file.
3. Literal and regex searches are deterministic, bounded, cancellable, and do
   not reveal secret/binary/excluded content.
4. Invalid and oversized regexes fail with stable codes without blocking the
   turn.
5. Draft creation, replacement, ordered exact patches, deletion, multi-call
   dependent edits, and no-op detection work only in the overlay.
6. Before terminal proposal and before Apply, hash the real project and confirm
   it is byte-identical.
7. Inspecting a draft returns bounded validation/diff evidence without
   persisting content in logs or SQLite.
8. Changing a touched file externally during the turn produces `stale_source`
   and preserves the user's newer file.
9. Listing, reading, exact path inspection, and lexical search see effective
   draft content; Git context remains explicitly tied to the real working tree.
10. Plan updates enforce one in-progress step and remain compact in Agent
    Activity without creating a new panel or leaking plan text to audit rows.
11. User input pauses and resumes the matching turn, rejects duplicate or stale
    responses, is unavailable during repair/reformat/finalization, and cancels
    cleanly on project/conversation switch, interruption, or app close.
12. Context-remaining values match the real counters before and after tool,
    web, and proposal calls and never claim knowledge of a provider window.
13. Draft file/edit/byte/diff, local-call, token, round, cost, timeout, duplicate,
   and cancellation ceilings terminate truthfully.
14. Direct `propose_changeset` remains compatible when no draft tools are used.
15. Reject leaves the project unchanged. Apply still creates a checkpoint first
    and only then writes the finalized changeset.
16. OpenAI Responses and Anthropic complete path check → exact search/read →
    draft create/edit → inspect → terminal proposal.
17. A tool-capable Custom endpoint completes the same local sequence without
    hosted web features.
18. A Custom endpoint that rejects tools falls back once, surfaces reduced
    capability, and completes the existing single-call flow.
19. Agent Activity renders all new success, failure, blocked, cancelled, and
    fallback states without exposing source or causing a render loop.
20. Database/log export contains no project contents, draft contents, diff
    bodies, raw prompts, user text, keys, or absolute paths.

Run:

```text
pnpm typecheck
pnpm lint
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
pnpm verify:sidecar
git diff --check
pnpm tauri build
```

Repeat the production package and the core cases on Windows 10/11 x64 before
client release.

## Expected implementation areas

- `src-tauri/src/agent/tools.rs`
- `src-tauri/src/agent/orchestrator.rs`
- `src-tauri/src/agent/mod.rs`
- a focused turn-local proposal-workspace module under `agent/` or
  `changeset/`
- reusable pure validation helpers under `src-tauri/src/changeset/`
- `src-tauri/src/context/` for safe stat and lexical search primitives
- model provider/tool-call renderers for Custom parity
- typed IPC/events for pending user-input requests and responses
- the next `src-tauri/migrations/` migration
- Store/IPC/TypeScript tool-name types
- Agent Activity, plan, and user-input components
- `docs/prompt-evaluation.md`, `AGENTS.md`, `PLAN.md`, `README.md`, `STATUS.md`

No new backend service, cloud storage, project-write API, command execution
surface, MCP/plugin system, or user-facing tool configuration is expected.

## Definition of done

- The model can explicitly and safely determine whether a target exists.
- The model can perform deterministic lexical and semantic retrieval.
- The model can rehearse creates and dependent edits in an ephemeral overlay.
- Compatible reads observe that overlay consistently within the turn.
- The model can maintain a concise plan, request one necessary user decision,
  and inspect exact remaining harness limits.
- The real project remains unchanged until Review Diff → Apply.
- The final durable proposal still uses the existing validated Changeset and
  Runner pipeline.
- First-class providers have full parity and Custom providers degrade honestly.
- All limits, denylists, path guards, budgets, cancellation, audit redaction,
  checkpoints, and Apply invariants remain enforced.
- Required checks, real-provider scenarios, and Windows production acceptance
  are documented with actual results.

## Implementation result — 2026-08-29

Implemented Phases A–D in one approved pass. The typed registry now exposes all
seven planned additions; proposal mutation is turn-local and overlay-aware;
focused input and plan progress are wired through typed Tauri events; audit
arguments and failures are metadata-only; migration 14 preserves prior tool
history; and Custom Chat Completions has a sequential local-tool loop with one
visible proposal-only fallback when function tools are rejected.

Static verification passed: TypeScript typecheck, ESLint, Rust formatting,
Clippy with warnings denied, sidecar verification, diff whitespace validation,
the complete SQLite migration-chain integrity check, and the production Tauri
build. Linux bundles were produced successfully. Live OpenAI, Anthropic, and
Custom/Mistral scenarios and Windows 10/11 production acceptance remain pending
credentials and target hardware and are not represented as completed.
