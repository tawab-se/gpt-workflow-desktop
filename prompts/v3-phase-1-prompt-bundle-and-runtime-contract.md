# V3 Phase 1 — Prompt bundle and runtime contract

Status: implemented on 2026-08-29 after explicit approval.

## Objective

Replace ad-hoc system-prompt string assembly with a typed, inspectable prompt
bundle and a structured runtime contract. Preserve current model behavior in
this phase: prompt wording, context placement, provider requests, tools,
streaming, Apply, repair, and reformat behavior must not change yet.

This phase creates the foundation required by phases 2–6. It must be possible to
see which prompt sections were selected, why they were selected, and their
estimated cost without logging project source or secrets.

## Binding boundaries

- Keep DevLoop's direct OpenAI, Anthropic, and Custom provider integrations.
- Do not import Codex, Claude Code, an agent SDK, a prompt preset, or an agent
  CLI dependency.
- Do not add shell, direct writes, Git mutation, MCP, plugins, subagents, or new
  user-facing settings.
- Preserve the Review Diff → Apply gate and every existing budget, path,
  denylist, cancellation, and checkpoint invariant.
- Do not add automated tests or test infrastructure.
- Prompt prose remains in `src-tauri/src/model/prompts/`; Rust holds types,
  selection rules, and structured data only.

## Current problem

`model/prompt.rs` concatenates base, project, changeset, mode, outline, and file
content directly into one string. `ChatRequest` also carries a second complete
reformat prompt. The runtime cannot report section identity, prompt version,
section size, active authorization, or why a section was included.

## Target types

Introduce provider-neutral types similar to:

```rust
pub enum PromptMode {
    Interactive,
    Repair,
    Reformat,
    LimitFinalization,
}

pub enum PromptSectionKind {
    Core,
    TaskContract,
    ProposalContract,
    ProjectGuidance,
    RuntimeContract,
    ProjectOutline,
    ProjectEvidence,
}

pub struct PromptSection {
    pub kind: PromptSectionKind,
    pub content: String,
    pub trusted: bool,
    pub cache_stable: bool,
}

pub struct RuntimeContract {
    pub mode: PromptMode,
    pub may_read_project: bool,
    pub may_search_web: bool,
    pub may_propose_changes: bool,
    pub may_write_project: bool,
    pub may_execute_commands: bool,
    pub available_tools: Vec<String>,
    pub limits: RuntimeLimits,
    pub project_state: ProjectPromptState,
    pub run_state: Option<RunPromptState>,
}

pub struct PromptManifest {
    pub version: &'static str,
    pub mode: PromptMode,
    pub sections: Vec<PromptSectionManifest>,
    pub available_tools: Vec<String>,
    pub estimated_tokens: i64,
}

pub struct PromptBundle {
    pub sections: Vec<PromptSection>,
    pub runtime: RuntimeContract,
    pub manifest: PromptManifest,
}
```

Names may change to match local conventions, but the distinctions must remain.
Do not represent mode, trust, authority, or section type as arbitrary strings
inside the assembler.

## Implementation

### 1. Split selection from rendering

- `prompt::build_bundle(...)` selects typed sections and constructs the runtime
  contract.
- `prompt::render_legacy_system(&PromptBundle)` reproduces the current system
  string exactly enough to avoid a behavioral migration in this phase.
- Provider transports continue receiving a rendered `String` until phase 3.
- Reformat uses a separately constructed `PromptBundle` with
  `PromptMode::Reformat`; do not parse or replace markers in a previous string.

### 2. Construct the runtime contract from real state

Include only state already available at request assembly:

- prompt mode and proposal availability;
- agent enabled/disabled;
- hosted web search enabled and provider-supported;
- available local tool names after dynamic availability filtering;
- round, local-call, web-call, tool-token, file, search-result, timeout, excerpt,
  run-budget, and daily-budget ceilings relevant to the request;
- project id, display name, Git/non-Git state, and discovery enabled;
- run id, repair attempt, and failed stage when this is a repair request.

Do not include API keys, environment variables, absolute project paths, full
commands, file bodies, logs, or database paths in the runtime contract.

### 3. Make tool availability single-source

- Expose one Agent registry function that returns the available tool names and
  provider schemas for the request.
- Use the same result for the provider tool list, runtime contract, and prompt
  manifest.
- Avoid evaluating availability separately in prompt assembly and the
  orchestrator.
- `propose_changeset` remains terminal and is recorded separately from
  retrieval tools in the contract.

### 4. Add safe prompt observability

- Add a stable prompt version constant, initially `devloop-agent-v3.1`.
- Write one debug audit event before provider dispatch containing only:
  version, mode, section kinds, character/token estimates, available tool
  names, history-message count, evidence-block count, and provider/model.
- Never log raw project instructions, current user text, file content, tool
  output, image data, full system prompts, or secrets.
- Reuse existing structured logs; no schema migration or UI is required.

### 5. Preserve compatibility

- Keep `ChatRequest` usable by all three transports.
- Keep history filtering and changeset flattening unchanged.
- Keep existing repair and validation feedback message roles unchanged.
- Keep budget estimation based on the actual rendered request, not manifest
  estimates alone.

## Expected files

- `src-tauri/src/model/prompt.rs`
- `src-tauri/src/model/mod.rs`
- `src-tauri/src/runner/turn.rs`
- `src-tauri/src/runner/repair.rs`
- `src-tauri/src/ipc/chat.rs`
- `src-tauri/src/agent/tools.rs`
- `src-tauri/src/agent/orchestrator.rs`
- `AGENTS.md`, `PLAN.md`, `README.md` where architecture wording changes

No migration, frontend component, setting, or dependency is expected.

## Failure behavior

- Bundle construction errors fail before provider dispatch with a useful local
  error and audit event.
- Missing optional state omits that field or uses `null`; it must not fabricate
  state.
- Tool availability failure falls back to the existing safe minimum tools and
  records the reason.
- Manifest logging failure must not block the model request.

## Manual acceptance

1. Capture rendered normal, repair, and reformat requests and compare them with
   the pre-phase output; behaviorally significant content is preserved.
2. Confirm every request has one prompt version and typed mode.
3. Confirm the manifest tool names exactly match provider-exposed tools.
4. Confirm non-Git and no-run projects omit Git/diagnostic tools and state.
5. Confirm no raw source, prompt, key, user message, or absolute path appears in
   prompt-manifest log data.
6. Confirm reformat constructs a typed reformat bundle rather than modifying a
   previous prompt string.
7. Confirm OpenAI, Anthropic, and Custom still stream and propose changesets.

Run:

```text
pnpm typecheck
pnpm lint
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
git diff --check
pnpm tauri build
```

## Estimate

5–7 hours.

## Definition of done

- Prompt selection is typed and separate from rendering.
- Runtime authorization and availability are explicit structured state.
- Prompt manifests are safe, versioned, and auditable.
- Provider-visible behavior is intentionally unchanged.
- Required checks and the production build pass.

## Implementation result

Implemented the approved Phase 1 boundary without a database migration,
frontend change, new setting, or dependency:

- Added typed prompt modes, section kinds, prompt sections, runtime limits,
  project/run state, manifests, and bundles in `model/prompt.rs`.
- Added `devloop-agent-v3.1` and a compatibility renderer that deliberately
  omits the new runtime-contract section from provider-visible prompt text.
- Replaced complete prompt strings on `ChatRequest` with normal and reformat
  bundles; OpenAI, Anthropic, Custom-compatible transport, and cost estimation
  render the active bundle at the point of use.
- Added one request-level `ToolRegistry`. Its selected names drive provider
  schemas, hosted-web availability, the runtime contract, the prompt manifest,
  and budget estimation. Reformat retries use a separate proposal-only
  registry and a typed `Reformat` bundle.
- Added a pre-dispatch debug audit for normal/repair and reformat calls. It
  records identifiers, provider/model, prompt version/mode, section metadata,
  tool names, estimates, and counts only. It does not record prompt text,
  project source, user messages, tool output, images, secrets, commands, or
  absolute paths.
- Updated `AGENTS.md`, `PLAN.md`, and `README.md` to document the compatibility
  boundary and the single-source registry.

No approved behavior was intentionally changed. Live provider acceptance still
requires configured OpenAI/Anthropic credentials; the provider transports and
streaming paths compile through the production build.

Validation completed on 2026-08-29:

```text
pnpm typecheck                                      passed
pnpm lint                                           passed
cargo fmt --all --manifest-path src-tauri/Cargo.toml --check
                                                    passed
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
                                                    passed
git diff --check                                    passed
pnpm tauri build                                    passed
```

The production build generated the optimized binary plus `.deb`, `.rpm`, and
`.AppImage` packages on the Linux build host.
