# V3 Phase 5 — Conversation context lifecycle

Status: implemented on 2026-08-29 after explicit approval, on the completed
Phases 1–4 foundation.

## Objective

Bound long-conversation context deterministically while preserving the user
request, current decisions, proposal/run facts, and recent working context.
Avoid a new summarization model call, hidden spend, or user-facing complexity.

## Binding boundaries

- Do not add model-generated memory, embeddings, vector storage, background
  summarization, or a new context database.
- Do not silently omit the current request, active repair feedback, current
  proposal state, or recent user corrections.
- Do not persist raw tool outputs beyond existing Store behavior.
- Use existing context/token guards where possible; no new user setting.
- Compaction is deterministic and local.

## History policy

Introduce a typed `HistoryPolicy` applied before provider rendering:

```rust
pub struct HistoryPolicy {
    pub max_history_tokens: i64,
    pub recent_message_floor: usize,
    pub max_ledger_items: usize,
    pub max_item_chars: usize,
}
```

Derive `max_history_tokens` from the existing context ceiling and a conservative
internal allocation. Keep enough capacity for core/runtime instructions,
retrieved context, current input, tool schemas, and expected completion. Do not
pretend the configured model context window is known for Custom providers.

## Context layers

Construct history in this order:

1. a compact deterministic conversation ledger for older state;
2. the newest complete messages that fit the history budget;
3. active repair/reformat feedback that must not be compacted;
4. current structured evidence;
5. the current user/tool-result message.

### Conversation ledger

Build from authoritative Store facts, not model inference:

- project and conversation identity;
- older user request excerpts in chronological order;
- changeset id, summary, status, origin, attempt, and touched paths;
- run id, terminal status, failed stage, attempts, and cost where relevant;
- explicit user decisions visible in recent user messages only when they fit a
  bounded excerpt;
- omitted message counts and cutoff id.

The ledger must say that excerpts are incomplete historical records and cannot
override the current request. Do not include assistant prose, full file bodies,
full logs, raw tool output, images, or rejected invalid edit bodies.

## Selection algorithm

- Estimate tokens with the same local method used elsewhere.
- Start from newest eligible messages and fill backward to the budget while
  respecting `recent_message_floor` when possible.
- Never split a message without marking it as an excerpt.
- Keep user/assistant conversational order valid.
- Exclude incomplete/failed assistant rows using the existing rule.
- Flatten changesets once; do not include both an old full proposal narrative
  and a duplicate ledger record.
- Replace older `tool_result` repair/reformat rows with ledger facts after their
  associated turn is terminal.
- Tie-break deterministically by message id.

## Freshness and active state

- Current seed/tool evidence always carries revision hashes from Phase 3.
- A historical statement about a file never substitutes for current content.
- Current repair keeps the original request, latest failure data, touched paths,
  and resolved current file bodies outside the compacted ledger.
- Current reformat keeps the original request, invalid proposal marker, exact
  validation reasons, and latest supplied targets.
- If mandatory current material alone exceeds the request budget, fail before
  dispatch with a specific `context_budget_exceeded` error and disclose which
  category bound the request—not its sensitive content.

## Prompt manifest and user disclosure

Add to the safe manifest:

- total stored history messages;
- full recent messages included;
- older messages represented in ledger;
- messages omitted;
- estimated ledger/history tokens;
- cutoff message id.

The normal user UI does not need a compaction control. Existing context/token
visibility may show a small “Earlier conversation compressed” note only if a
natural location already exists; otherwise keep this developer/audit-only.

## Expected files

- `src-tauri/src/model/prompt.rs`
- a focused new module such as `src-tauri/src/model/history.rs`
- `src-tauri/src/runner/turn.rs`
- Store query helpers for changeset/run facts if missing
- provider renderers only where message ordering requires adjustment
- frontend only for an optional small existing-context disclosure
- `AGENTS.md`, `PLAN.md`

No migration is expected. If implementation discovers that authoritative facts
cannot be reconstructed from existing tables, stop and revise the plan rather
than introducing a summary table implicitly.

## Failure behavior

- History compaction failure blocks dispatch; it does not send an unbounded
  fallback request.
- Missing optional old records are represented as unavailable, never invented.
- A ledger over budget drops oldest ledger items and records counts.
- Mandatory active context over budget produces a specific error and no spend.
- Existing budget checks still run against the fully rendered request.

## Manual acceptance

1. Short conversations render identically except for the new typed structure.
2. Create a long conversation and confirm request size stays under policy.
3. Confirm recent user corrections and message order remain intact.
4. Confirm older changeset/run facts survive through the ledger.
5. Confirm old file bodies, logs, tool output, and images do not enter the ledger.
6. Confirm active repair and reformat data are never compacted away.
7. Change a previously discussed file and confirm current revision/content wins.
8. Confirm the same database state produces the same ledger and cutoff.
9. Confirm prompt manifest counts match the rendered history.
10. Force mandatory context over budget and confirm no provider call occurs.

Run all required static checks and `pnpm tauri build`.

## Estimate

6–9 hours.

## Definition of done

- Long conversations have a deterministic bounded history.
- Critical active state and recent corrections are preserved.
- No extra model call, memory store, setting, or hidden spend is introduced.
- Compaction is observable without exposing content.
- Required checks and production build pass.

## Implementation result

Implemented the approved Phase 5 boundary with no migration and no new setting.
No model-generated memory, embeddings, vector storage, background
summarization, or new context database was added; the current request, active
repair/reformat feedback, current proposal state, and recent corrections are
never silently omitted; raw tool outputs are not persisted beyond existing
Store behavior; compaction is deterministic and local and uses the existing
context/token guard.

### History policy and module

- Added `src-tauri/src/model/history.rs` with the typed `HistoryPolicy`
  (`max_history_tokens`, `recent_message_floor`, `max_ledger_items`,
  `max_item_chars`). `HistoryPolicy::from_context_ceiling` derives
  `max_history_tokens` from the existing `max_context_tokens` guard with a
  conservative internal allocation (about half, clamped 2,000–12,000), so it
  never assumes a provider context window — unknown for Custom providers. The
  module is pure: it takes already-loaded rows plus pre-queried Store facts and
  returns the same result for the same input.

### Context layers and ledger

- `history::compact` constructs, in order, the conversation ledger for older
  state, then the newest complete messages that fit the budget. Active
  repair/reformat feedback, current structured evidence, and the current
  user/tool-result message are supplied separately by the caller and stay
  outside compaction. The ledger leads the returned history as a single framed
  message.
- The ledger is built only from authoritative Store facts assembled in
  `turn.rs::build_ledger_facts`: project/conversation identity, older
  user-request excerpts in chronological order, changeset id/summary/status/
  origin/attempt/touched-paths, and — where a run exists — run id/status/
  failed-stage/attempts/cost. It states that its excerpts are incomplete
  historical records that cannot override the current request, and never
  includes assistant prose, file bodies, logs, raw tool output, images, or
  rejected invalid edit bodies. All facts are reconstructable from existing
  tables, so no summary table was introduced.

### Selection algorithm

- Tokens are estimated with the existing chars/4 method. The recent window
  fills newest→oldest to a budget (history budget minus a bounded ledger
  reserve), honouring `recent_message_floor` when a message individually fits
  and always keeping the newest message. Messages are never split without a
  `[excerpt]` marker; conversational order is preserved; incomplete/failed
  assistant rows are excluded by the existing rule; a changeset is flattened
  once (a changeset shown verbatim in the recent window is not duplicated as a
  ledger record); older terminal repair/reformat `tool_result` rows are
  represented by ledger facts rather than verbatim; ordering and the cutoff are
  deterministic by message id.

### Freshness, active state, and budget failure

- Current seed/tool evidence still carries its Phase 3 revision hashes; the
  ledger holds only facts and bounded excerpts, so a historical statement about
  a file never substitutes for current content. Active repair keeps the
  original request and latest failure data as the current `user_message` and
  the resolved current file bodies in the current evidence — all excluded from
  `history` and therefore never compacted; active reformat likewise keeps its
  original request, invalid-proposal marker, exact validation reasons, and
  latest targets outside compaction.
- `build_request` now returns `BuildRequestError`. If the mandatory current
  material (system instructions + current evidence + current user message +
  images, with a tool/instruction reserve) exceeds the request budget, it
  returns `ContextBudgetExceeded { category }` before any provider call,
  disclosing the bounding category — project evidence, user request, or system
  instructions — not its content. `ipc/chat.rs` and `runner/repair.rs` map it
  to their existing user-facing error paths with no spend.

### Manifest disclosure

- `PromptManifest` gained a content-free `HistoryManifest`: total stored
  messages, recent messages included, older messages represented in the ledger,
  messages omitted, estimated ledger and history tokens, and the cutoff message
  id. `set_history_manifest` records it after compaction, and the pre-dispatch
  audit logs it. The normal UI gains no compaction control; the disclosure is
  developer/audit-only (no natural existing UI location), per the phase.

## Manual acceptance

Verified structurally and with a temporary pure-function harness (removed after
use; no test infrastructure added).

1. Short conversations render identically except for the typed structure: a
   short transcript produced the same verbatim messages with no ledger.
   Supported.
2. Long conversation stays under policy: a 400-message conversation compacted to
   a bounded history (history tokens ≤ the derived budget) with a leading
   ledger. Supported.
3. Recent corrections and message order intact: the newest messages are kept
   verbatim in ascending id order. Supported.
4. Older changeset/run facts survive through the ledger: the compacted
   changeset and its run facts (status, failed stage, attempts, cost) appeared
   in the ledger. Supported.
5. Old file bodies, logs, tool output, and images do not enter the ledger: the
   ledger holds only facts and bounded `[excerpt]` user-request lines.
   Supported.
6. Active repair and reformat data are never compacted: both are the current
   `user_message`/current evidence and are excluded from `history`. Supported.
7. Current revision/content wins over history: current evidence with Phase 3
   revisions is separate from the fact-only ledger. Supported.
8. Same database state yields the same ledger and cutoff: two runs over the same
   input produced identical messages and cutoff id. Supported.
9. Prompt manifest counts match the rendered history: the manifest fields are
   populated from the same `CompactedHistory` stats used to build the request.
   Supported.
10. Mandatory context over budget produces no provider call: `build_request`
    returns `context_budget_exceeded` before dispatch. Supported.

Live end-to-end confirmation across configured OpenAI, Anthropic, and Custom
credentials is the remaining manual item; it is not a compile or packaging
blocker.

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
`.AppImage` packages on the Linux build host.

