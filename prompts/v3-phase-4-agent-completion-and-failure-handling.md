# V3 Phase 4 — Agent completion and failure handling

Status: proposed — requires Phases 1–3 and explicit approval.

## Objective

Make every agent turn end in a truthful, explicit runtime outcome. Separate
intermediate retrieval narration from the durable assistant response, and turn
tool/round/token limits into useful final explanations instead of abrupt generic
errors.

## Binding boundaries

- Do not add direct execution, direct edits, background autonomy, or new repair
  authority.
- Do not expose hidden reasoning or retain chain-of-thought.
- Agent Activity remains the user-visible source for retrieval progress.
- The durable transcript contains final user-facing prose, proposals, and
  truthful tool-result feedback—not every intermediate model utterance.
- Existing provider retries, budgets, cancellation, Apply, changeset validation,
  and repair ceilings remain enforced.

## Runtime outcomes

Introduce a provider-neutral outcome enum:

```rust
pub enum AgentTurnOutcome {
    Responded,
    Proposed { changeset_call: ToolCall },
    LimitReached { kind: AgentLimitKind, final_message: String },
    ProviderFailed(ModelError),
    Cancelled,
}
```

Do not attempt to classify prose semantically as “answer,” “clarification,” or
“blocker.” Those are response behaviors in the task contract. Runtime outcomes
represent facts the harness can know reliably.

## Round output handling

- Maintain separate buffers for intermediate round text and terminal text.
- A round containing retrieval calls is intermediate. Do not append its prose to
  the durable assistant message.
- A round with no tool calls is terminal prose and streams/persists normally.
- A round containing exactly one `propose_changeset` call is terminal. Preserve
  any concise prose emitted in that round and the proposal call.
- A mixed proposal/retrieval round keeps the existing one-time structured
  protocol correction and does not persist the invalid round's prose.
- Continue emitting deterministic `agent:round` and tool activity events; do not
  add a second user-visible logs panel.

If transports currently stream all text directly into the message sink, add a
round-scoped sink that can commit or discard text only after the round's output
type is known. It may show an ephemeral status in Agent Activity, but must never
pretend intermediate narration is the final answer.

## Limit finalization

When a safe runtime ceiling is reached:

- local tool-call limit;
- tool-result token limit;
- agent round limit;
- hosted web-search limit;
- repeated protocol correction;

perform at most one finalization provider call when budget and cancellation
permit.

Finalization request rules:

- use `PromptMode::LimitFinalization` and `finalize.md`;
- expose no local, web, proposal, or execution tools;
- include compact structured limit data and the evidence already retained in
  the current provider conversation;
- ask for a concise statement of established findings, the exact blocker, and
  the smallest next action;
- record usage and enforce budgets before dispatch;
- never finalise after cancellation, missing credentials, provider transport
  failure, or budget rejection.

If finalization cannot run, return a deterministic local error containing the
specific limit rather than a generic model failure.

## Tool failure recovery

- Keep stable structured codes for invalid arguments, unavailable tool,
  timeout, denied path, excluded path, not found, partial/truncated result,
  duplicate call, and internal failure.
- Tool results include a short recovery hint where a different safe call could
  succeed.
- Allow one or two meaningfully different fallbacks within the existing global
  call/round limits; do not create per-tool retry loops.
- Unchanged failed calls remain blocked.
- A failure in one independent retrieval must not erase already gathered
  evidence.

## Provider parity

- Apply identical outcome and finalization rules to Responses and Anthropic
  loops.
- Custom Chat Completions continues its current single-call behavior when the
  bounded agent loop is unavailable; do not claim finalization capabilities it
  does not have.
- Preserve citations only from completed hosted web-search results.

## Persistence and events

- Complete or fail each assistant row exactly once.
- Never leave a discarded intermediate round as a completed transcript message.
- Usage events remain one per provider call, including finalization.
- Agent-tool audit rows retain their real terminal status.
- Add outcome and limit kind to existing structured audit data.
- Do not store intermediate round prose in SQLite or logs.

## Expected files

- `src-tauri/src/agent/orchestrator.rs`
- `src-tauri/src/agent/mod.rs`
- `src-tauri/src/model/mod.rs`
- `src-tauri/src/model/responses.rs`
- `src-tauri/src/model/anthropic.rs`
- `src-tauri/src/runner/turn.rs`
- `src-tauri/src/model/prompts/finalize.md`
- `src/components/chat/AgentActivity.tsx` only if an existing status mapping
  needs a minimal label adjustment
- TypeScript IPC/event types only when an event shape changes
- `AGENTS.md`, `PLAN.md`

No migration or new setting is expected.

## Manual acceptance

1. A two-round retrieval task persists only the terminal answer/proposal prose.
2. Agent Activity still shows every round and tool call.
3. A mixed retrieval/proposal call is corrected once and leaves no duplicate
   prose in the transcript.
4. Exhaust each limit independently and confirm one concise finalization answer
   when budget permits.
5. Confirm finalization has no tools and cannot propose a changeset.
6. Confirm budget-blocked and cancelled turns perform no finalization call.
7. Confirm missing credentials/provider errors remain accurate provider errors.
8. Confirm usage and cost include a finalization call.
9. Confirm no intermediate model narration is stored in messages or logs.
10. Confirm repair and reformat flows still produce exactly one terminal
    changeset call when successful.

Run all required static checks and `pnpm tauri build`.

## Estimate

5–7 hours.

## Definition of done

- Every Agent turn has a factual runtime outcome.
- Intermediate narration and terminal response are separated.
- Safe limits yield a useful final explanation when possible.
- Cancellation, budgets, provider errors, and protocol failures remain truthful.
- Required checks and production build pass.

