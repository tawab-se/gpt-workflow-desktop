# Agentic retrieval and web search

**Status:** implemented
**Touches:** `AGENTS.md` §§3–6, 8–10, 14–19, 21–22; `PLAN.md` §§4, 6–11; chat, model, context, runner, cost, store, settings, and Files UI
**Estimate:** 30–38 h (about 4–5 focused development days), including manual acceptance and documentation
**Prerequisites:** Phases 2, 3, 5, 6, and 7 are already delivered. The Probe sidecar must be available for the full search path; pinned/read-only fallback must continue to work when it is unavailable.

---

## 1. Objective

Give the model a small, bounded set of tools so it can retrieve missing project context over multiple provider turns and optionally search the public web before answering or proposing a changeset.

The fastest safe implementation is:

1. Keep calling model APIs directly from the Rust backend. Do **not** embed Codex CLI, a Codex GitHub project, an agent SDK, or a generic MCP runtime.
2. Add an `agent/` orchestration layer that owns a bounded OpenAI Responses API tool loop.
3. Expose exactly two local read-only tools backed by the existing Context layer:
   - `search_project`
   - `read_project_files`
4. Enable OpenAI's hosted `web_search` tool when the user opts in.
5. Keep the existing strict `propose_changeset` function as the only way the model can propose disk changes.
6. Preserve the explicit Apply gate. Tool use may read context but may never write files, run commands, create commits, or apply a changeset.

This changes the earlier product decision that all context must be resolved before the first request. It does **not** change the rest of the security or execution model.

---

## 2. Binding scope decisions

| # | Decision | Reason |
| --- | --- | --- |
| A1 | Use the OpenAI **Responses API** for agentic turns, implemented with the existing `reqwest` stack. | It natively supports hosted web search, custom function tools, streaming output items, and multi-step tool-call continuation. |
| A2 | Do not plug in Codex CLI or copy a Codex agent runtime from GitHub. | It adds a large execution surface and conflicts with the direct-provider, no-agent-CLI architecture. DevLoop only needs a small retrieval loop. |
| A3 | Add `src-tauri/src/agent/` between IPC/Runner and Model. | Model remains provider transport; Context remains the only local-file retrieval authority; Agent coordinates repeated calls, budgets, persistence, and cancellation. |
| A4 | Local tools are read-only and execute serially (`parallel_tool_calls: false`) in v1. | Deterministic auditing and limit enforcement are more important than small latency savings. |
| A5 | Agentic retrieval defaults **on** for the official OpenAI base URL. Web search defaults **off** until enabled by the user. | Local retrieval is the requested core behavior. Web search sends queries to an external hosted tool and adds variable cost, so it needs an explicit setting. |
| A6 | Custom OpenAI-compatible base URLs retain Chat Completions unless the user explicitly selects Responses compatibility. | Many compatible endpoints do not implement `/responses`; never silently break existing local/OpenRouter/Azure-style configurations. |
| A7 | `store: false` on Responses requests. DevLoop replays the required response output items itself. | SQLite remains the local source of truth and provider-side conversation retention is not required. |
| A8 | Existing proactive discovery becomes a **seed**, not a duplicate full retrieval pass. | Pinned attachments, repair error-trace files, touched files, and a due symbol map are supplied first. The model calls search/read for additional files. |
| A9 | No new write or execution tool. | The model may not call shell, Git, build/test, arbitrary HTTP fetch, browser automation, or direct file writes. The saved Runner commands remain the only executable commands. |
| A10 | Generic MCP/plugin support remains out of scope. | The client need is met by three focused tools without a marketplace, permission system, or arbitrary third-party servers. |

---

## 3. Required specification amendment

Before implementation code, update `AGENTS.md` and `PLAN.md` so the repository's binding design matches the client's new requirement.

Amend the documents as follows:

- Remove “model-driven retrieval” from the out-of-scope list, replacing it with a narrow allowance for bounded, read-only project search/read tools and hosted web search.
- Keep arbitrary shell access, direct model writes, agent CLI dependencies, generic MCP, embeddings, vector databases, browser automation, and arbitrary URL fetching out of scope.
- Add **Agent** (`src-tauri/src/agent/`) to the architecture. It may call Model, Context, Cost, and Store. It may not call Changeset application, Git, or Exec.
- Change the Context rule from “called once before dispatch” to: Context prepares mandatory seed context and executes all local retrieval tool calls. Model transport never reads the filesystem.
- Add the tool-loop limits and audit records below to §§6, 14, 17, 18, and 19.
- Update PLAN's rejected-options section: model-driven retrieval is now accepted only with hard call/token/cost ceilings and pre-dispatch budget checks on every provider round.
- Add this feature as a post-Phase-8 enhancement with its actual estimate and acceptance steps.

Do not weaken the Apply invariant in §10. An agentic proposal is still a `proposed` changeset and cannot touch disk before the user clicks Apply.

---

## 4. User-visible behavior

For a normal chat request:

1. DevLoop records the user's message.
2. Context supplies mandatory seed context:
   - attachments and persistent pins;
   - a due symbol map;
   - no automatic broad search result dump when agentic retrieval is active.
3. DevLoop sends the request with the available tools.
4. The model may search the project, read selected files, search the web, answer in prose, or call `propose_changeset`.
5. Each local tool call is validated, executed, audited, and returned to the provider using the matching `call_id`.
6. Tool activity appears compactly in the transcript and local file selections appear in the Files tab.
7. If a changeset is proposed, existing validation, diff generation, Reject, and Apply behavior is unchanged.

For repair:

- Error-trace files and files touched by the failed changeset remain mandatory seed context.
- The same local tools are available to find related files.
- Web search is available only if the user-enabled setting is on.
- The repair must end in `propose_changeset`; existing attempt and run-budget ceilings still bind.

If agentic retrieval is disabled or Responses is unsupported, fall back visibly to the current deterministic pre-dispatch discovery and Chat Completions flow. Do not silently omit all automatic context.

---

## 5. Tool contracts

All custom function schemas use strict mode, `additionalProperties: false`, and locally deserialize into Rust types before execution.

### 5.1 `search_project`

Purpose: find relevant semantic code blocks and file paths using the bundled Probe sidecar.

Input:

```json
{
  "query": "authentication token refresh",
  "path_prefix": "src",
  "max_results": 12
}
```

- `query`: required non-empty string, maximum 500 characters.
- `path_prefix`: nullable project-relative directory prefix; reject absolute paths, `..`, symlink escapes, and missing directories.
- `max_results`: nullable integer, default 12, hard-clamped to `min(20, max_search_results)`.

Output contains result number, safe project-relative path, enclosing symbol/block label, line range, rank, and a bounded semantic excerpt. It never returns absolute paths.

Rules:

- Use `context::sidecar` and existing deterministic ranking/tie-breaking.
- Apply user exclusions, built-in denylist, custom deny rules, canonical path validation, and per-call/cumulative token limits before returning any content.
- If Probe is unavailable, return a structured tool error explaining that only direct reads of known safe paths remain available; do not fail the conversation.
- Record every candidate in `context_selections`, including excluded/withheld rows, before returning the tool output to the provider.

### 5.2 `read_project_files`

Purpose: read a small batch of known files after search or symbol-map inspection.

Input:

```json
{
  "files": [
    { "path": "src/auth/session.ts", "start_line": null, "end_line": null }
  ]
}
```

- One to five files per call.
- `path` must be project-relative and resolve inside `root_path` after canonicalization.
- Optional line ranges are inclusive, positive, ordered, and limited to 800 lines per file.
- A whole-file read that exceeds the remaining tool token budget returns metadata plus a structured `range_required` error; it is not silently truncated.

Rules:

- Apply exclusions, built-in and custom deny patterns, content heuristics, binary/unreadable checks, and symlink escape protection on every call—even for previously pinned or searched files.
- Return line-numbered UTF-8 text and a stable content hash so the model can reason about what version it saw.
- Record included and withheld selections before returning output.
- Never persist file contents in the tool-audit table or logs.

### 5.3 `web_search`

- Use the hosted Responses API tool `{ "type": "web_search" }`; do not implement scraping or arbitrary fetch in Rust.
- Request `web_search_call.action.sources` in `include` so source metadata is available.
- Preserve URL citation annotations on assistant messages and render citations visibly as clickable links.
- Do not allow local/private URLs to be opened through this feature. The hosted tool, not DevLoop, performs retrieval.
- Count and cap hosted search calls independently from local function calls.

### 5.4 `propose_changeset`

Retain the existing strict schema and local validation. It is a terminal tool for the turn: once received, do not execute later sibling calls from the same output. Reject the mixed output as malformed if ordering is ambiguous.

---

## 6. Agent loop and Responses transport

### 6.1 Backend structure

Add:

```text
src-tauri/src/agent/
  mod.rs          public request/result types
  orchestrator.rs bounded multi-round loop
  tools.rs        schemas, parsing, dispatch
  limits.rs       per-turn counters and enforcement
  audit.rs        store/event helpers without file contents
```

Refactor Model into provider transports without leaking provider wire types into Agent:

```text
src-tauri/src/model/
  mod.rs
  openai_chat.rs       current compatibility implementation
  openai_responses.rs  new Responses streaming implementation
  prompt.rs
```

The provider-facing completion type must preserve ordered output items, including opaque reasoning items, messages/annotations, function calls with `call_id`, hosted web-search calls/sources, and usage. Agent replays the prior response output plus matching `function_call_output` items on the next request, as required by Responses function calling.

### 6.2 Loop

```text
seed request
  -> pre-dispatch budget check
  -> stream one Responses call
  -> persist actual usage
  -> if prose/complete: finish
  -> if propose_changeset: validate and finish
  -> if local function call:
       enforce limits
       persist call-start metadata
       execute through Context
       persist selections and call-result metadata
       append response output + function_call_output(call_id)
       repeat
  -> if guard/cancel/error: end cleanly with a visible reason
```

Requirements:

- Check cancellation before dispatch, while streaming, before each tool execution, and before the next round.
- Perform the existing daily/run budget estimate before **every** provider round, not only the first.
- Record actual usage for every round as its own `usage_events` row and reconcile the run total after each completion.
- Stream only user-facing assistant text to `message:delta`; never stream raw function arguments or reasoning summaries into the assistant content.
- Preserve the current one-time invalid-changeset reformat attempt. The reformat request may use only `propose_changeset`, not retrieval/web tools.
- Set `parallel_tool_calls: false` initially.
- Set `store: false` and do not use `previous_response_id`; retain the exact required output items only for the in-memory active loop.
- On app restart, an interrupted chat tool loop is not resumed. Its assistant message becomes stopped/failed with its recorded audit trail. Existing paused repair behavior remains intact at the run level.

### 6.3 Compatibility strategy

Add provider transport setting:

- `auto` (default): Responses only for the canonical OpenAI base URL; Chat Completions elsewhere.
- `responses`: user asserts the endpoint supports `/responses`.
- `chat_completions`: always use the current path.

When Chat Completions is selected, use current pre-dispatch discovery and disable hosted web search with a clear Settings note. Do not attempt to emulate hosted web search through a third party.

---

## 7. Limits and settings

Add backend-enforced settings with these defaults:

| Setting | Default | Behavior |
| --- | ---: | --- |
| `agentic_retrieval_enabled` | `true` | When false, use current proactive discovery. |
| `web_search_enabled` | `false` | Hosted web tool omitted when false. |
| `provider_transport` | `auto` | Capability selection described above. |
| `max_agent_rounds` | `6` | Stop before dispatching round 7. |
| `max_local_tool_calls` | `12` | Stop before executing call 13. |
| `max_web_search_calls` | `3` | Passed/enforced for hosted search calls. |
| `max_agent_tool_tokens` | `16000` | Cumulative local tool-output ceiling per user/repair turn. |
| `max_files_per_tool_call` | `5` | Hard cap for `read_project_files`. |

Put the two feature toggles and provider transport in Provider settings. Put numeric guards in the Advanced Limits section with defaults, validation, and reset controls. Read settings at the start of each chat or repair turn; changes apply to the next turn.

The Responses `max_tool_calls` field only limits built-in tools. Enforce all local-call and round limits inside Agent.

When a limit is hit, do not make another provider call merely to ask for a graceful summary. End with a deterministic local explanation, preserve any already-streamed prose, log the guard, and leave the working tree untouched.

---

## 8. Persistence and migrations

Add migration `0010_agentic_retrieval.sql` and register it in `store/mod.rs`.

### 8.1 `agent_tool_calls`

Store metadata, never retrieved file contents:

- `id`
- `conversation_id`, `message_id`, `run_id` nullable, `attempt`
- `round_index`, `call_index`, `provider_call_id`
- `tool_name` (`search_project` | `read_project_files` | `web_search`)
- `status` (`requested` | `running` | `completed` | `failed` | `blocked` | `cancelled`)
- `arguments_json` — sanitized structured arguments; project-relative paths and search query only
- `result_meta_json` — result paths/counts/token count or web source titles/domains; no local file contents
- `error_code`, `error_message`
- `duration_ms`, `created_at`, `completed_at`

Add Store structs/accessors and matching TypeScript types. Log rows reference tool-call ids and counts, never full arguments containing file content.

### 8.2 Message citations

Add `annotations_json TEXT NOT NULL DEFAULT '[]'` to `messages`, containing normalized citation objects `{ startIndex, endIndex, title, url }`. Validate `http`/`https` URLs before returning them to the UI. Update the Rust message struct, all message queries/inserts, and TypeScript `ChatMessage` together.

### 8.3 Context sources

Rebuild `context_selections` in the migration because SQLite's source `CHECK` constraint cannot be altered in place. Preserve every existing row and index, and extend source values with:

- `agent_search`
- `agent_read`

Set `run_id` correctly when recording repair tool calls; current insertion must be extended to carry it rather than leaving it null.

### 8.4 Custom deny rules prerequisite

`DiscoveryInputs::load` currently loads pins and excludes but not `RuleKind::Deny`. Before enabling agent reads, load user-added deny patterns and combine them with immutable built-ins in every Context path. Add an acceptance case proving a custom deny blocks both search results and direct reads.

---

## 9. Backend work breakdown

### W1 — Spec, types, and migrations · 4 h

- Amend `AGENTS.md` and `PLAN.md` as in §3.
- Add migration 0010, Store modules/accessors, settings/defaults/validation, Rust and TypeScript type changes.
- Fix propagation of `run_id` in context selections.
- Load and enforce custom deny rules in all context resolution/read paths.

### W2 — Responses API transport · 7 h

- Split the current Chat Completions implementation without changing its behavior.
- Implement streaming `/responses` parsing for text deltas, completed output items, function-call argument deltas/completion, web-search calls/sources, annotations, terminal response, errors, and usage.
- Preserve retry policy: 429/5xx only, maximum three transport attempts, no retry on validation/400 errors.
- Add capability/transport selection and current-model/base-URL request construction.

### W3 — Local tool execution · 6 h

- Implement strict tool specs and local argument validation.
- Adapt Probe search into a callable Context operation with path-prefix filtering.
- Add safe batch/range file reads with the same path, denylist, heuristic, exclusion, and token gates.
- Persist selections before tool output is returned.
- Return structured errors that the model can correct without failing the entire turn.

### W4 — Agent orchestrator · 7 h

- Implement the loop in §6, guard accounting, cancellation, audit state transitions, per-round cost checks, and usage persistence.
- Replace `runner::turn`'s single provider call for Responses-enabled turns while retaining the current Chat fallback.
- Share the agent path between normal chat and repair.
- Keep invalid changeset reformat behavior and the Apply gate unchanged.

### W5 — UI and events · 4 h

- Add typed events such as `agent:round`, `agent:tool_started`, and `agent:tool_completed`.
- Show compact transcript activity: “Searched project”, “Read 3 files”, “Searched web”, failure/blocked states, and duration.
- Update Files tab live from new `agent_search`/`agent_read` selections, including withheld rows.
- Persist and render clickable citations beside supported assistant text.
- Add Provider/Advanced Limits controls and clear compatibility/fallback copy.

### W6 — Documentation and manual acceptance · 2–4 h

- Update README and architecture notes, including provider compatibility, web-search privacy/cost behavior, and tool limits.
- Run repository checks and the manual cases in §11.
- Record any deviations in this prompt after implementation.

---

## 10. Frontend behavior details

- Tool activity is informational, not an approval dialog. Local tools are read-only.
- Never render raw function-call JSON in the normal transcript. A details disclosure may show query, project-relative paths, counts, duration, and error text.
- Web citations must be visible and clickable near the supported text. Do not show an uncited “searched the web” answer.
- While a tool loop is active, the Composer shows a single cancellable status such as “Searching project…” or “Reading files…”. Existing Cancel stops the whole turn.
- Switching conversations must not attach tool events to the wrong transcript; event payloads include `conversationId` and `messageId`.
- If Responses is unavailable and fallback activates, show a one-time non-blocking notice: agentic retrieval/web search is unavailable for this provider; proactive local discovery is being used.
- The Files tab groups sources with friendly labels while preserving exact source values in data.

---

## 11. Verification and acceptance

Follow the repository rule: no new automated test suite. Run the existing static/build checks plus manual acceptance.

### Checks

- `pnpm typecheck`
- `pnpm lint`
- `cargo fmt --all --check`
- `cargo clippy --all-targets -- -D warnings`
- `pnpm verify:sidecar`
- `pnpm tauri build --no-bundle`

### Manual acceptance

1. **Multi-hop local retrieval:** with no pinned files, request a change whose implementation spans at least three files. Confirm the model calls search, reads the selected files, proposes a valid diff, and no file changes before Apply.
2. **Audit order:** inspect SQLite/log UI. Every tool call has requested/running/terminal metadata; every returned file has a `context_selections` row created before the next provider round; no file content exists in `agent_tool_calls` or logs.
3. **Built-in deny:** ask the model to read `.env`. It receives a structured denial; the Files tab shows withheld and the secret never appears in exported logs or provider-visible tool output.
4. **Custom deny:** add `private/**` as a project deny rule. Confirm both search and direct read calls withhold it.
5. **Path safety:** request `../`, an absolute path, and a symlink escaping the root. Each is blocked, audited, and the conversation remains usable.
6. **Limits:** set max rounds to 2, local calls to 1, and tool tokens low. Confirm each guard stops before the next prohibited action with a visible reason and no extra API call.
7. **Cancellation:** cancel during streaming, Probe search, file read batching, and between rounds. Exactly one terminal state is shown; no later provider round starts.
8. **Web search off:** ask for current information with web disabled. No hosted call occurs; the assistant states it could not verify current information if necessary.
9. **Web search on:** enable it and ask a current factual question. The activity row appears, citations are clickable, and stored annotations survive app restart.
10. **Provider fallback:** use a Chat-Completions-only compatible endpoint in `auto`. Existing proactive discovery and changeset behavior work; web search is visibly unavailable, not silently attempted.
11. **Budget:** set a ceiling low enough for round one but not round two. Confirm round two is blocked before dispatch and only round-one usage is recorded.
12. **Repair:** cause a compile failure whose fix requires a related file not named in the error. Confirm mandatory error/touched seed files plus agent search/read lead to a repair, without a second checkpoint or additional Apply when confirm-each-repair is off.
13. **Apply invariant:** complete local and web retrieval, receive a changeset, click Reject, and verify the working tree is byte-identical. Repeat and Apply; checkpoint precedes the first write.
14. **Sidecar unavailable:** remove/rename the sidecar. Search returns a structured unavailable result, direct safe reads still work, and Chat fallback remains usable.

---

## 12. Non-goals

- Codex CLI, Claude Code, Aider, OpenCode, or another agent runtime.
- Generic MCP servers, a plugin marketplace, OAuth connectors, or third-party app integrations.
- Shell/terminal tools, model-controlled build/test commands, Git tools, or direct writes.
- Arbitrary URL fetch, page opening, browser automation, screenshots, or DOM inspection.
- Embeddings, vector databases, semantic indexes, cross-repository search, or remote repository search.
- Automatic application, auto-approval, or a YOLO mode.
- Provider-side conversation persistence or a cloud DevLoop backend.

---

## 13. Definition of done

The feature is complete when an OpenAI Responses-capable configuration can safely search and read missing local files over several bounded rounds, optionally use hosted web search with durable citations, and produce the existing reviewable changeset—while every secret/path/budget guard and the explicit Apply gate continue to hold. Chat-Completions-only providers must retain the current deterministic discovery path without regression.

---

## 14. Implementation record

Implemented as approved, with these concrete details:

- `openai.rs` remains the compatibility transport instead of being renamed to
  `openai_chat.rs`; `model/responses.rs` is the new Responses transport. This
  avoids a noisy module rename with no behavior benefit.
- The five small Agent files proposed in §6 are represented by `agent/mod.rs`,
  `agent/orchestrator.rs`, and `agent/tools.rs`. Limit and audit code remained
  compact enough to keep beside the orchestration and tool logic rather than
  creating placeholder modules.
- Stable file content hashes use Git blob OIDs through the already-shipped
  `git2` dependency, avoiding another hashing dependency.
- Hosted web calls are audited when their completed provider output item
  arrives; unlike local tools, DevLoop cannot observe a hosted call before the
  provider executes it. Local calls do record requested → running → terminal
  state updates.
- Live API acceptance was not run in this session because it needs the user's
  provider key and a running desktop UI. The implementation uses the current
  official Responses event/function-call shapes retrieved through the OpenAI
  Docs and Context7 workflows.

Verified:

- `pnpm typecheck`
- `pnpm lint`
- `cargo fmt --all --check`
- `cargo clippy --all-targets -- -D warnings`
- all migrations 0001–0010 replayed successfully into a fresh SQLite database
- `pnpm verify:sidecar` — Probe `v0.6.0-rc331`, pinned SHA-256 verified
- `pnpm tauri build --no-bundle` — release application built successfully
