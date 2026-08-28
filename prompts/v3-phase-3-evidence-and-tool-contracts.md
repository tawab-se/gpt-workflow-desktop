# V3 Phase 3 — Evidence placement and authoritative tool contracts

Status: proposed — requires Phases 1–2 and explicit approval.

## Objective

Move repository content, outlines, Git data, diagnostics, and web/tool results
out of the system prompt into structured evidence messages. Make provider tool
descriptions the authoritative source for tool-specific behavior.

This phase materially strengthens the trust boundary and reduces competition
between behavioral instructions and project data.

## Binding boundaries

- Context remains deterministic, bounded, recorded, denylisted, and
  project-root validated before dispatch.
- Do not weaken user exclusions or built-in deny patterns.
- No content-bearing evidence may be logged in prompt manifests or agent audit
  metadata.
- No tool gains mutation, shell, Runner, Exec, checkpoint, revert, or direct
  filesystem-write authority.
- No new user settings or visible UI are required.
- Preserve OpenAI, Anthropic, and Custom behavior; provider-specific rendering
  may differ while semantic content remains equivalent.

## Logical message model

Extend the Phase 1 prompt bundle with provider-neutral messages:

```rust
pub enum PromptMessageKind {
    ProjectGuidance,
    ProjectOutline,
    ProjectEvidence,
    ToolEvidence,
    RuntimeFeedback,
}

pub struct PromptMessage {
    pub kind: PromptMessageKind,
    pub authority: PromptAuthority,
    pub content: serde_json::Value,
}
```

Authority is typed, not inferred from labels. Project guidance is trusted user-
configured guidance below the current request. Project and tool evidence are
untrusted data.

## Structured evidence envelopes

Use compact JSON objects such as:

```json
{
  "type": "project_file",
  "source": "pinned | search | error_trace | changeset | agent_read",
  "path": "src/example.ts",
  "revision": "sha256:...",
  "lineRange": { "start": 1, "end": 80 },
  "truncated": false,
  "content": "..."
}
```

Requirements:

- Paths remain normalized and project-relative.
- Every content-bearing local result includes a content hash/revision computed
  after safety checks.
- Range reads identify their inclusive line range.
- Truncation, omission, denied state, and partial results are explicit.
- Do not duplicate the same file/range content in both seed context and a tool
  result during one request unless its revision changed.
- Symbol maps use their own compact envelope and state that signatures are not
  file bodies.
- Run diagnostics identify run/stage/attempt and retain redaction.
- Web results retain provider-native citation linkage.

## Project guidance placement

- Stop concatenating project instructions into the immutable core string.
- Render them as a distinct project-guidance message before the current request
  and after immutable/runtime instructions.
- Preserve JSON encoding and a clear boundary.
- Empty guidance emits no message.
- Update `AGENTS.md` section 16 because project guidance is no longer described
  as an appended system prompt.

## Provider rendering

### OpenAI Responses

- Keep stable core/task/runtime instructions in `instructions`.
- Put project guidance, outline, and seed evidence into ordered input messages.
- Preserve function-call and function-call-output item linkage across rounds.
- Keep hosted web-search citations native.

### Anthropic Messages

- Keep core/task/runtime instructions in `system` blocks.
- Put project guidance and seed evidence into ordered user content blocks before
  the current request.
- Preserve assistant tool-use and user tool-result pairing.

### Custom Chat Completions

- Keep core/task/runtime instructions in the system message.
- Render guidance/evidence as clearly typed synthetic user messages before the
  current user request.
- Maintain the widest practical OpenAI-compatible message shape; do not depend
  on Responses-only item types.

All renderers must preserve the current user request as the final user-authored
message, not merge it into evidence.

## Authoritative tool descriptions

For each available tool, update the provider description to state:

- purpose and appropriate trigger;
- important return fields;
- whether content may be partial/truncated;
- stable error codes and recovery behavior;
- retry safety;
- mutation/side-effect status.

Specific requirements:

- `list_project_files`: names/metadata only; partial/withheld/truncated fields.
- `search_project`: semantic blocks, ranking, sidecar-unavailable fallback.
- `inspect_symbols`: signatures only, no bodies.
- `read_project_files`: exact content/range, revision, bounded batch.
- `get_git_context`: explicit paths, read-only status/diff, truncation.
- `get_run_diagnostics`: persisted excerpts only, never full log paths/files.
- `web_search`: hosted external evidence with citations and independent cap.
- `propose_changeset`: terminal, review-only, no write occurs, exact structured
  schema enforced by provider where supported and always locally.

Remove duplicated routing prose from task prompts after descriptions become
authoritative. Cross-tool rules—use available evidence first, do not repeat an
unchanged call, retrieval before terminal proposal—remain in the task contract.

## Dedupe and freshness

- Track content revisions for seed and tool-returned evidence within a turn.
- If an identical safe revision/range is already present, return a compact
  structured `already_in_context` result rather than the body again.
- Preserve the existing canonical duplicate-call block.
- A changed revision is new evidence and may be returned.
- Do not cache content across turns.

## Expected files

- `src-tauri/src/model/prompt.rs`
- `src-tauri/src/model/mod.rs`
- `src-tauri/src/model/responses.rs`
- `src-tauri/src/model/anthropic.rs`
- `src-tauri/src/model/openai.rs`
- `src-tauri/src/agent/tools.rs`
- `src-tauri/src/agent/orchestrator.rs`
- relevant `src-tauri/src/context/` modules
- `src-tauri/src/runner/turn.rs`
- `AGENTS.md`, `PLAN.md`

No database migration is expected unless existing context-selection rows cannot
store the chosen revision metadata. Prefer keeping revisions request-local.

## Failure behavior

- A renderer that cannot represent a logical message returns a local parse/
  configuration error before dispatch; it must not silently drop evidence.
- Malformed evidence is rejected locally.
- Unavailable optional tools disappear from schemas and runtime contract.
- Missing Probe degrades to safe listing/reads as it does today.
- Evidence over budget is dropped by existing precedence rules and recorded.

## Manual acceptance

1. Inspect provider requests: no project file body, symbol map, diff, diagnostic,
   or web result appears inside immutable system instructions.
2. Current user request is last and remains distinct.
3. Instruction-like source/tool/web content cannot change authority.
4. Tool names in runtime contract, provider schemas, and Agent dispatch match.
5. Each tool returns documented partial/error/revision fields.
6. An identical read is not duplicated; a changed file revision is returned.
7. OpenAI, Anthropic, and Custom produce equivalent answers/proposals from the
   same fixture context.
8. Denied and excluded files remain absent and visibly recorded.

Run all required static checks and `pnpm tauri build`.

## Estimate

5–7 hours.

## Definition of done

- Behavioral instructions and untrusted evidence occupy distinct logical roles.
- Tool descriptions are complete and single-source.
- Provider renderers preserve equivalent ordering and authority.
- Evidence is revisioned, bounded, deduplicated, and never leaked to logs.
- Required checks and production build pass.

