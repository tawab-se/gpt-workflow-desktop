# V3 Phase 4 — Agent completion and failure handling

Status: implemented on 2026-08-29 after explicit approval, on the completed
Phases 1–3 foundation.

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

## Implementation result

Implemented the approved Phase 4 boundary with no migration and no new setting.
No direct execution, direct edits, background autonomy, or new repair authority
was added; hidden reasoning is never exposed or retained; Agent Activity remains
the user-visible retrieval source; and existing provider retries, budgets,
cancellation, Apply, changeset validation, and repair ceilings stay enforced.

### Runtime outcomes

- Added `AgentTurnOutcome` (`Responded`, `Proposed { changeset_call }`,
  `LimitReached { kind, final_message }`, `ProviderFailed`, `Cancelled`) and
  `AgentLimitKind` (the five safe ceilings) in `agent/mod.rs`. Outcomes are
  facts the harness knows; prose is never classified. `AgentCompletion` now
  carries the outcome plus web-search citations.

### Round output handling

- Added a round-scoped `RoundSink` in the orchestrator. Each provider round
  streams into it; text is committed to the durable sink only once the round is
  known terminal. A no-tool round commits its prose (`Responded`); a single
  `propose_changeset` round commits any concise prose and returns `Proposed`; a
  retrieval round and the one-time mixed-call correction discard their prose.
  Deterministic `agent:round` and tool activity events are unchanged and no
  second logs panel was added.

### Limit finalization

- `finalize_responses` and `finalize_anthropic` perform at most one finalization
  call per turn on any of the five ceilings. They use
  `prompt::finalization_system()` (the core contract + `finalize.md`, wiring
  `PromptMode::LimitFinalization`), expose no tools (`tools: []`, Responses
  `tool_choice:"none"` / `max_tool_calls: Some(0)`), include the retained
  provider conversation plus compact structured limit data, record one usage
  event, and enforce budgets first. They never run after cancellation, a budget
  rejection, missing credentials, or a provider transport failure; in those
  cases the turn returns a deterministic `AgentLimit` error naming the specific
  ceiling rather than a generic model failure.

### Tool failure recovery

- Tool failures now return a structured `{error:{code,message,hint}}` via
  `tool_failure_output`, keeping the stable codes and adding a short recovery
  hint pointing at a different safe call. The canonical `seen_local_calls`
  duplicate block is preserved, so unchanged failed calls stay blocked; a
  failure in one retrieval pushes its error and continues, never erasing
  evidence already gathered. No per-tool retry loop was added.

### Provider parity, persistence, events

- Identical outcome and finalization logic runs in the Responses and Anthropic
  loops. Custom Chat Completions is unaffected — when the bounded agent loop is
  unavailable (`agent_enabled() == false`) the turn uses the single-call
  `stream_one` path and claims no finalization. Citations still come only from
  completed hosted web-search.
- `turn.rs` maps the outcome to the single completion/failure of the assistant
  row: `Responded`/`LimitReached` persist the committed prose, `Proposed`
  carries the terminal changeset call into the existing evaluate/reformat path.
  Each row is completed or failed exactly once; discarded intermediate rounds
  never become a completed transcript message; usage stays one event per
  provider call including finalization; agent-tool audit rows keep their real
  terminal status; and `audit_limit_reached` adds outcome and limit kind to the
  structured audit data. No intermediate round prose is stored in SQLite or
  logs.
- `finalize.md` already matched the finalization request rules and was left
  unchanged. No `AgentActivity.tsx` or TypeScript event-type change was needed:
  Agent Activity is driven by the existing agent-tool rows, and no event shape
  changed.

## Manual acceptance

Verified structurally and by a temporary harness (removed after use; no test
infrastructure added). Behavior needing a live provider is noted.

1. Two-round retrieval persists only terminal prose: `RoundSink` discards every
   retrieval round and commits only the terminal round. Supported.
2. Agent Activity still shows every round and tool call: `agent:round` and
   `agent:tool_*` emits and audit rows are unchanged. Supported.
3. Mixed retrieval/proposal call corrected once, no duplicate prose: the mixed
   round discards its prose and issues the one-time protocol correction.
   Supported.
4. Each limit yields one finalization when budget permits: all five ceilings
   route to a single finalization call. Supported (live text needs credentials).
5. Finalization has no tools and cannot propose: verified
   `finalization_system()` excludes the proposal contract and the request sends
   no tools with `max_tool_calls: 0` / `tool_choice: "none"`. Supported.
6. Budget-blocked and cancelled turns perform no finalization call: both
   `finalize_*` check cancellation and budget before dispatch and return the
   deterministic limit error. Supported.
7. Missing credentials/provider errors remain accurate provider errors: a
   normal round surfaces the real `ModelError`; only a finalization that cannot
   run degrades to the deterministic limit error, per the spec. Supported.
8. Usage and cost include a finalization call: `record_usage` runs for the
   finalization call. Supported.
9. No intermediate model narration stored in messages or logs: `RoundSink`
   discards it and audits carry metadata only. Supported.
10. Repair and reformat still produce exactly one terminal changeset when
    successful: reformat runs on the agent-disabled `stream_one` path;
    repair-via-agent-loop returns `Proposed`, evaluated once. Supported.

## Verification

Completed on 2026-08-29:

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
`.AppImage` packages on the Linux build host. The live limit-finalization and
provider-parity runs across configured OpenAI, Anthropic, and Custom credentials
are the remaining manual items; they are not compile or packaging blockers.

