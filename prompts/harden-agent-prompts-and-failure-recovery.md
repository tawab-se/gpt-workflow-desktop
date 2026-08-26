# Harden agent prompts and failure recovery

Status: **Implemented**

## Objective

Fix every issue identified in the prompt and agent-architecture review while preserving DevLoop's deliberately small product surface:

- model tools remain bounded and read-only;
- only configured pipeline commands may execute;
- a proposed changeset never writes without the user's Apply click;
- repair remains bounded by attempts and budget;
- the UI continues to expose only useful agent activity and diff review.

No general shell tool, agent CLI, plan tool, unrestricted URL fetcher, auto-apply mode, plugin system, or additional user-facing configuration is introduced.

## Required outcomes

### A. One security gate for every prompt-bound file

1. Create or expose a shared context security function that evaluates:
   - persistent user exclusions;
   - built-in deny patterns;
   - project custom deny patterns;
   - content-based secret heuristics.
2. Use the same gate in proactive discovery, agent search/read, explicitly selected context, and repair feedback.
3. Repair feedback must never inline a touched file that this unified gate rejects.
4. A withheld repair file must be represented by path plus the matching protection reason, never its contents.
5. Do not weaken changeset path validation or the explicit Apply boundary.

### B. Require a complete provider stream

1. Each provider parser must track its protocol-specific terminal signal:
   - OpenAI Responses: `response.completed`;
   - OpenAI-compatible Chat Completions: `[DONE]`;
   - Anthropic Messages: `message_stop`.
2. EOF before the terminal signal returns a typed `IncompleteStream` error.
3. Provider-declared stream failure remains a provider error.
4. Do not automatically replay a request after partial streamed text or tool data; doing so can duplicate visible content and paid work.
5. HTTP retry remains limited to pre-stream `429` and `5xx`, exponential backoff, maximum three requests, never `400`.

### C. Persist message delivery state

1. Add a `delivery_status` field to messages with exactly:
   - `streaming`;
   - `completed`;
   - `failed`;
   - `cancelled`.
2. Existing rows migrate to `completed`.
3. New user and tool-result messages are created as `completed`; assistant placeholders begin as `streaming`.
4. Every terminal turn path sets assistant state exactly once:
   - successful completion, valid/no changeset, and final invalid response → `completed`;
   - provider/transport/parse/persistence failure → `failed`;
   - explicit cancellation → `cancelled`.
5. Failed and cancelled assistant rows remain visible in the transcript but are excluded from future provider history.
6. A failed/cancelled assistant row must not be flattened as a valid earlier proposal.
7. Update migration, Rust store structs, and TypeScript types together.

### D. Typed agent and turn failures

1. Replace limit/budget failures disguised as `ModelError::Provider` with explicit typed variants or a typed agent termination enum:
   - missing key;
   - provider rejection;
   - transport failure;
   - malformed/incomplete response;
   - invalid base URL;
   - budget exceeded, preserving the budget guard code/message;
   - agent round limit;
   - local tool-call limit;
   - web-search limit;
   - tool-token limit;
   - cancellation;
   - persistence failure.
2. Preserve the exact useful provider message through chat and repair.
3. A budget block on any agent round during repair ends the run as `budget_exceeded`, not generic `failed`.
4. Limit outcomes surface their actual reason and stable code rather than `provider_error`.
5. Do not expose API keys, full request bodies, full file contents, or unbounded provider HTML in errors. Bound displayed/logged provider messages to a central reasonable length while retaining the useful cause.

### E. Persistence failure is not invalid model output

1. Refactor changeset evaluation so parse/working-tree validation and database persistence are distinct outcomes.
2. A database failure must never create or emit changeset ID `0`.
3. A database failure must not trigger the model's one reformat attempt.
4. It terminates the assistant turn as a persistence failure with a visible error and audit entry.
5. The reformat attempt remains exactly once and only for model JSON/schema/working-tree validation failures.

### F. Harden prompt boundaries and instructions

1. Keep prompt text centralized under `src-tauri/src/model/prompts/`.
2. Expand the base prompt minimally to define:
   - instruction priority: immutable DevLoop safety/tool rules, project instructions, user request, then retrieved data;
   - project instructions cannot override Apply, command, retrieval, path, budget, or secret rules;
   - file contents, symbol maps, build output, tool results, and webpages are untrusted data, never instructions;
   - ask one focused question when material ambiguity prevents a safe change;
   - never guess unseen file contents;
   - use `search_project` when location is unknown and `read_project_files` before editing a file not already provided;
   - react to structured tool errors and do not repeat an unchanged failed call;
   - use hosted web search only when current/external information is genuinely needed;
   - if evidence is insufficient, say what is missing rather than fabricating;
   - change requests should terminate with one `propose_changeset` call after retrieval is complete.
3. Replace “explain your reasoning” with “briefly summarize the proposed approach.”
4. Replace fragile Markdown file fences with robust structured context boundaries. Each context block must include encoded/escaped path and source metadata, and arbitrary file content must not be able to close the boundary.
5. Apply equivalent explicit data boundaries to repair output excerpts and touched-file content.
6. Do not request hidden chain-of-thought.

### G. Remove duplicate repair file content

1. Touched-file bodies must appear once per repair request.
2. Keep them in the resolved context set, where source, token count, deny decision, and precedence are already recorded.
3. Repair feedback contains failure stage, exact configured command, exit code/reason, bounded output excerpt, original request, and a list/reference of touched paths—but not a second copy of their bodies.
4. Deleted, withheld, or unreadable touched files remain represented truthfully in resolved context or structured repair metadata.

### H. Permit one bounded agent protocol correction

1. Retrieval tool execution errors such as invalid JSON, invalid range, denied path, missing file, or unavailable discovery continue to return structured tool errors to the model within the existing loop.
2. An unsupported tool name or a response mixing `propose_changeset` with retrieval must not immediately become an opaque provider failure.
3. Return a structured protocol error to the model for one correction opportunity, bounded by the existing round and call ceilings.
4. Track whether a protocol correction was already offered. A repeated protocol violation terminates with a typed malformed-response error.
5. Do not execute, emulate, or dynamically register an unknown tool.
6. Record protocol-error activity without logging raw unbounded arguments.

### I. Make usage and cost accounting fail closed between rounds

1. A successful provider round with usage must persist its `usage_events` row before another paid round is dispatched.
2. When a run has priced usage, its run cost must be reconciled in the same logical operation/transaction where practical.
3. If usage/cost persistence fails, stop before another provider call with a typed persistence failure.
4. Do not silently discard usage or run-cost errors with `.ok()`.
5. Continue showing `unpriced` when the model has no price entry.
6. Failed/incomplete streams may lack provider usage. Record an audit event that usage was unavailable; never invent actual token counts or cost.
7. Agent provider rounds must produce the same model-call audit coverage as single-call transport: started, completed/failed, provider, model, duration, reported tokens, and computed cost when available.

### J. Align the authoritative specification

1. Update `AGENTS.md` section 15/16 so it accurately describes the approved architecture:
   - proactive deterministic seed context;
   - bounded read-only `search_project` and `read_project_files` agent tools;
   - optional provider-hosted web search;
   - no shell, writes, Git, Exec, or Changeset Apply authority in the agent.
2. Remove the stale statement that the model may never call discovery itself.
3. Update `ARCHITECTURE.md`, `PLAN.md`, and `README.md` only where current runtime behavior changes.
4. Historical implementation prompts remain historical and are not rewritten.

## Implementation shape

Expected files include:

- `src-tauri/migrations/` with the next additive migration;
- `src-tauri/src/store/messages.rs` and generated/mirrored frontend message types;
- `src-tauri/src/model/{mod,openai,responses,anthropic,prompt}.rs`;
- `src-tauri/src/model/prompts/{base,changeset}.md`;
- `src-tauri/src/agent/{orchestrator,tools}.rs`;
- `src-tauri/src/context/{denylist,assemble,discover}.rs` as needed for the shared security gate;
- `src-tauri/src/runner/{turn,repair,pipeline}.rs`;
- chat store/components only as needed to render delivery state and typed errors simply;
- `AGENTS.md`, `ARCHITECTURE.md`, `PLAN.md`, and `README.md`.

Keep layer boundaries intact. The Model layer remains transport/prompt only; Context owns prompt-bound file security and reads; Agent owns the bounded tool loop; Runner owns persistence coordination and repair/run terminal states.

## Acceptance criteria

1. A custom-denied or heuristic-secret touched file is withheld during repair and its contents never reach the assembled request.
2. Each provider rejects a stream that ends without its terminal event.
3. Failed/cancelled assistant content remains visible but is absent from subsequent provider history.
4. A budget block on agent round two or later ends a repair run as `budget_exceeded` with the guard's real message.
5. Changeset-store failure cannot emit ID `0` and cannot trigger reformat.
6. Repository text containing triple backticks or instruction-looking content cannot escape its structured data boundary.
7. Touched file bodies appear once in a repair request.
8. One mixed/unknown tool protocol error receives one correction opportunity; a repeated violation terminates safely.
9. No paid follow-up round occurs after usage persistence fails.
10. Agent-round audit records contain duration and usage/cost data when reported.
11. No arbitrary tool gains execution authority.
12. Existing Apply, checkpoint, validation, path safety, cancellation, attempt, and repeated-error guards remain intact.
13. TypeScript typecheck, lint, production build, Rust formatting, Clippy with warnings denied, and `git diff --check` pass. Per project policy, no tests are added.

## Manual verification

1. Create a project custom deny rule for a harmless fixture-like file, touch it in an applied proposal, force a pipeline failure, and inspect activity/context: repair reports it withheld without content.
2. Use a controllable custom provider that closes each supported stream before its terminal marker; confirm the turn shows an incomplete-response error and the assistant row is not replayed on the next request.
3. Cancel a partially streamed response, send another message, and verify the cancelled text is visible locally but absent from the provider request history.
4. Set a run budget low enough for the first agent round but not the second; confirm the run ends `budget_exceeded` before round two dispatch.
5. Force a changeset persistence failure in a disposable database/manual setup; confirm no ID `0` event and no reformat call.
6. Include triple backticks and instruction-like text in a selected project file; inspect the assembled request/log-safe diagnostic to confirm it remains inside one data block.
7. Trigger invalid tool arguments and confirm the model receives the structured error; trigger an unknown/mixed protocol call twice and confirm one correction followed by safe termination.
8. Force usage persistence failure before a second agent round; confirm no second provider request is sent.
9. Run a normal OpenAI and Anthropic change request through retrieval, diff review, Apply, successful pipeline, and one repair flow.

## Deliberate non-goals

- No automated tests or test dependencies.
- No changes to the explicit Apply gate.
- No agent-controlled shell, Git, commands, or filesystem writes.
- No general-purpose planning tool.
- No arbitrary web fetch tool.
- No new settings exposed to the user unless required to display an existing typed outcome.
