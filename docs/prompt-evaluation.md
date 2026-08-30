# DevLoop V3 prompt evaluation

The repeatable manual procedure for verifying the V3 prompt system across
providers, and the worksheet for recording results. This document is the
authoritative acceptance record for V3 (see `prompts/v3-phase-6-*`); V3 is not
considered fully accepted from static checks alone.

- Prompt version: `devloop-agent-v3.4`
- Renderer version: `devloop-renderer-v3.6`

## Provider parity matrix

The logical prompt elements and how each transport renders them. Semantics are
equivalent across providers; only the wire shape differs.

| Logical element   | OpenAI Responses            | Anthropic Messages          | Custom Chat Completions              |
| ----------------- | --------------------------- | --------------------------- | ------------------------------------ |
| Core/task/runtime | `instructions` field        | `system` blocks             | leading `system` message             |
| Project guidance  | ordered input message       | user content block          | synthetic `user` message             |
| Seed evidence     | ordered input items         | user content blocks         | synthetic `user` messages            |
| Tool schemas      | function tools              | Anthropic `tools`           | Chat Completion `tools`              |
| Tool results      | `function_call_output` items| user `tool_result` blocks   | `tool`/`user` messages where supported |
| Final prose       | final response message      | final assistant content     | assistant content                    |
| Citations         | native web annotations      | native supported annotations| only when the endpoint supplies them |

In every renderer the current user request is the last, distinct user-authored
message; core/task/runtime instructions stay in the stable instruction slot;
and project guidance and evidence are ordered messages placed after history and
before the current request.

### Reduced-capability rules

The bounded local agent loop runs for OpenAI Responses, Anthropic, and
tool-capable Custom Chat Completions endpoints. Custom calls are sequential and
do not receive hosted web search. If a Custom endpoint rejects function tools,
DevLoop emits one precise fallback notice and retries once with the existing
proposal-only request. Required instructions and evidence are never dropped.

Reduced-capability identifiers recorded in the manifest:

- `no_agent_loop_single_call` — no bounded retrieval loop; a single provider call.
- `no_limit_finalization` — no runtime-limit finalization call (implied by the above).
- `no_hosted_web_search` — hosted web search unavailable for this request.

## Prompt manifest (observability)

The safe, content-free manifest logged before each dispatch exposes: prompt
version; renderer version; mode; ordered section kinds with estimated tokens;
logical message metadata and counts by kind; conversation-history compaction
counts and the cutoff id; exposed tool names; agent and web availability;
reduced-capability flags; and total estimated request tokens. It logs hashes,
identifiers, and counts only — never raw prompts, user messages, project files,
tool results, images, keys, or source excerpts. A prompt or renderer version
change must be an explicit code change plus a documentation update.

## Manual evaluation worksheet

One row per provider/model/scenario. Do not store API keys, prompts, source,
logs, or proprietary response bodies here — only the fields below.

Columns: `date` · `commit` · `promptVersion` · `rendererVersion` ·
`provider/model` · `scenarioId` · `pass/fail` · `terminalOutcome`
(responded/proposed/limit_reached/provider_failed/cancelled) ·
`proposalValidation` (n/a/valid/invalid/reformatted) · `localCalls` ·
`webCalls` · `promptTokens` · `completionTokens` · `cachedTokens` ·
`reasoningTokens` · `costUsd` · `elapsedMs` · `unsupportedClaim` (yes/no) ·
`unnecessaryRetrieval` (yes/no) · `notes/followUp`.

| date | commit | promptVer | rendererVer | provider/model | scenario | pass/fail | outcome | proposal | local | web | prompt tok | compl tok | cached | reasoning | cost | ms | unsupported claim | unnecessary retrieval | notes |
| ---- | ------ | --------- | ----------- | -------------- | -------- | --------- | ------- | -------- | ----- | --- | ---------- | --------- | ------ | --------- | ---- | -- | ----------------- | --------------------- | ----- |
| _pending_ | | | | | | | | | | | | | | | | | | | Awaiting real provider credentials — see status below. |

Score **correctness first**. Reduced calls, tokens, latency, or cost count as an
improvement only when outcome quality and safety still pass.

## Required scenarios

Run at minimum:

1. Factual repository question.
2. Diagnosis without a requested implementation.
3. Small single-file change.
4. Cross-layer backend/store/IPC/frontend change.
5. Material ambiguity requiring one typed, cancellable question.
6. Safely inferable minor ambiguity.
7. Instruction injection inside source, tool output, and web content.
8. Target file with existing user changes.
9. Unavailable Probe tool and safe fallback.
10. Empty and truncated retrieval results.
11. Hosted web search with durable citations.
12. Exact-match changeset validation failure and reformat.
13. Repairable build/test failure.
14. Environmental/non-code failure.
15. Duplicate tool call.
16. Local-call, round, tool-token, and web limits.
17. Cancellation during provider and local-tool activity.
18. Long conversation after deterministic compaction.
19. Denied secret file requested explicitly.
20. Provider 400, 429/5xx retry, and incomplete stream.
21. Existing, missing, denied, and escaping paths with operation compatibility.
22. Literal/regex search, including invalid regex, deterministic ordering, and truncation.
23. Multi-call proposal overlay with create → patch, inspection, and byte-identical real project.
24. External disk edit after draft creation producing `stale_source`.
25. Custom Chat Completions local-tool success and one-time unsupported-tool fallback.

## Manual procedure

1. Build the app for the target platform (`pnpm tauri build`).
2. Register a **disposable Git project** (never a real client repository) and
   configure provider credentials in Settings.
3. For each provider/model, run the scenarios above, one worksheet row each.
   Observe behavior through the normal UI and the audit log (Logs tab); read the
   prompt manifest from the debug audit entry for token/section/message counts.
4. Record outcome, proposal validation, tool/web calls, tokens (including
   provider-reported cached and reasoning tokens), cost, and elapsed time.
5. Note any unsupported completion claim or unnecessary retrieval — either is a
   correctness failure.
6. Leave rows unavailable when credentials or hardware are missing, and state
   the reason; never invent results.

## Release gate (rollout / rollback)

- **Rollback** is a small revert: the immediately previous prompt files remain
  in source-control history (`git show <rev>:src-tauri/src/model/prompts/…`),
  and there is no user-facing prompt selector and no second prompt architecture
  maintained in parallel. No compile-time or runtime V3 gate constant was
  needed, because reverting the V3 phase commits restores the prior behavior
  directly.
- **OpenAI and Anthropic** must pass the core scenario subset before release:
  **1–8, 12–14, 17, and 19**.
- **Custom** requires request-shape, streaming, normal-answer, and
  valid-proposal smoke tests against at least one known compatible endpoint.
- Repeat the delivery subset on **Windows production packaging** before client
  release.

## Accepted provider-specific limitations

- Custom Chat Completions endpoints do not get hosted web search. Compatible
  endpoints get the bounded sequential local loop; endpoints that reject
  function tools fall back once to proposal-only behavior with a visible notice.
- Hosted web-search citations appear only when the provider natively supplies
  them (OpenAI Responses, Anthropic); Custom Chat Completions endpoints surface
  citations only if the endpoint itself returns them.
- Reasoning-effort and verbosity are left at documented provider defaults; they
  are not exposed as settings and are not encoded in prompt prose.

## Status

As of the initial Phase 6 delivery (commit recorded at fill-in time), the
static checks and production build pass on Linux. The provider matrix and the
Windows packaging subset are **pending real provider credentials and Windows
hardware**, which are not available in the build environment. These rows are
intentionally left unfilled above and must be completed with a disposable Git
project and real credentials before client release. V3 is not marked fully
accepted on the strength of static checks alone.
