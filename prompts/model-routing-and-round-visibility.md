# Model routing and round visibility

Status: proposed — requires explicit approval before implementation.

Two independent workstreams, handed over together because they were found in the
same investigation. **A** reduces token cost. **B** stops the UI reporting an
internal loop counter as if it were a quota. They touch different files and can
be done in either order, by different people.

## Objective

**A.** Stop paying the top model's price for work that does not need it. The
measured gap between the models already in use is **29× per call**, and 91% of
tool calls are retrieval or edit-staging, not reasoning.

**B.** Remove the `round N of 16` label from the activity pane, and make the
message shown when a limit is hit tell the truth about what was kept.

## Measurements this plan rests on

Taken from the live database (`~/.local/share/DevLoop/devloop.db`,
`usage_events` and `agent_tool_calls`) at the time of writing. **Re-run these
before and after any change in workstream A** — the queries are in
[Manual verification](#manual-verification).

```
model                   calls   prompt    cached   hit %    $/call
gpt-5.4                    16   598,642  523,520   87.5%   $0.0547
gpt-5.5-2026-04-23         20   316,476  267,264   84.5%   $0.0482
gpt-4.1-mini               85   501,920  220,416   43.9%   $0.0019
magistral-medium-latest    19    66,114        0    0.0%   (unpriced)
```

Four facts follow, and every step below depends on one of them:

1. **Input dominates output 19:1** (1,612,174 prompt vs 86,439 completion
   tokens). Nothing on the completion side is worth optimising.
2. **Prompt caching already works** — 87.5% on the main model. The cache-stable
   prompt bundle is earning its keep and must not be broken. See
   [Binding boundaries](#binding-boundaries).
3. **Cost is concentrated, not spread.** Two conversations (39 and 44) account
   for **81% of all spend**. Turns that finish in 1–3 rounds are free; the deep
   ones are everything. Optimising the average turn is wasted effort.
4. **The round ceiling is nearly never reached.** Tool calls by round:
   `1: 31, 2: 18, 3: 9, 8: 4, 12: 3, 16: 2`. `MAX_AGENT_ROUNDS = 16` is a crash
   barrier that almost never fires, not a budget being consumed.

## Binding boundaries

- **The prompt cache is per-model.** Switching models *within* one agent loop
  invalidates the cached prefix and costs more than it saves. Every routing
  decision in workstream A is made **between** provider calls or **between**
  phases, never round to round inside a loop.
- No change to the Apply gate, checkpoints, revert, or the run loop.
- No change to what the model is allowed to do. Routing selects a model; it
  never grants authority. `ToolRegistry` gating is untouched.
- No new provider. This works within `openai` and `anthropic` as they exist —
  see [Deliberate non-goals](#deliberate-non-goals).
- The system prompt bundle stays byte-stable. Nothing volatile (timestamps,
  round numbers, counters) may enter a `cache_stable: true` section.
- No migration for workstream B. Workstream A adds `settings` rows only, which
  is what that key/value table is for.

## Preconditions

**`MAX_AGENT_ROUNDS` stays at 16.** Fact 4 says the ceiling is not the problem.
Lowering it would truncate the small number of legitimately deep turns; raising
it changes nothing. Leave it alone.

**The round-limit auto-seal is already done.** `limit_reached()` and
`limit_fallback()` (`src-tauri/src/agent/orchestrator.rs:618` and `:641`) both
call `seal_unsubmitted_draft`, wired into all three transport loops, with tests
`a_failed_finalization_still_returns_the_draft` and
`a_failed_finalization_with_no_draft_is_still_an_error`. A turn that exhausts
its rounds with a draft staged **does** deliver that draft today. Step B3 fixes
the *message*, not the behaviour. Do not re-implement the sealing.

---

# Workstream A — Model routing

## Step A0 — Fix cost attribution first

**This step is not optional and must land before A1.** The instrument is
currently broken in two ways, so no later step can be shown to have worked.

```
run_id IS NULL     156 / 156   (100%)
cost_usd IS NULL    19 / 156   (every magistral call)
```

### A0.1 Populate `run_id` on usage events

`usage_events.run_id` is nullable and never written. Every token consumed is
unattributable to the run that caused it. Find the write site for
`usage_events` and thread the active `run_id` through from the turn context;
`RunContext` already carries `run_id` (`src-tauri/src/runner/mod.rs:196`).

Where no run exists — a plain chat turn outside a run — `NULL` is correct and
should stay `NULL`. The bug is that it is *always* null.

### A0.2 Make an unpriced model report unknown, not free

A model absent from the price table records `cost_usd = NULL`, and the
reporting surface renders that as `$0`. The 66,114 prompt tokens spent on
`magistral-medium-latest` are reported as costing nothing.

Distinguish the two cases in the UI: **not yet priced** must read differently
from **free**. A client-facing cost figure that silently under-reports is worse
than one that says "unknown for 1 model".

**Acceptance:** after a fresh agent run inside a run, `select count(*) from
usage_events where run_id is null` does not grow, and the cost surface labels an
unpriced model as unknown.

## Step A1 — A second configured model

Add a **utility model** setting beside the existing one. This is infrastructure
only; nothing routes to it yet.

- `src-tauri/src/store/settings.rs` — new `KEY_UTILITY_MODEL` row and a
  `utility_model: String` field on `Settings`. Default: empty string, meaning
  *"use the main model"*, so an untouched install behaves exactly as today.
- `src-tauri/src/ipc/settings.rs` — accept and validate it like `model`.
- `src/lib/ipc.ts` — mirror the field on the settings interface.
- Settings UI — one field, labelled so its purpose is obvious, e.g.
  *"Utility model — used for mechanical steps like reformatting and repair.
  Leave blank to use the main model."*

Note that `provider_base_url` and `provider_transport` are **derived from the
provider and never read back from the table** (`settings.rs:232`). The utility
model must use the *same provider* as the main model. Do not add a second
provider here; see [Deliberate non-goals](#deliberate-non-goals).

**Acceptance:** the setting round-trips and survives a restart. Blank means the
main model. No behaviour change yet.

## Step A2 — Route the mechanical calls to it

These are already **separate provider calls with their own prompts**, made
outside the agent loop. Routing them costs nothing in cache terms because they
never shared a cached prefix with the main loop in the first place. This is the
safe win — do it before considering A3.

| Call | Where | Why it is mechanical |
|---|---|---|
| Reformat | `src-tauri/src/runner/turn.rs:157` builds `reformat_agent` from a clone of the main agent | `reformat.md` says: return every `valid` edit unchanged, drop the inapplicable ones. No judgement. |
| Repair | the repair turn, driven by `repair.md` | A numbered diagnosis procedure over a build log. |
| Finalization | `finalization_system()` in `src-tauri/src/model/prompt.rs`, called on the limit path | Turns a structured ceiling into readable prose. |

For each, select the model with something like:

```rust
/// The mechanical steps — reformat, repair, finalization — do not reason about
/// the project, they transform something already decided. Routing them to the
/// utility model keeps the top model for the work that needs it. Blank means
/// the user has not configured one, so the main model stands.
fn utility_model(settings: &Settings) -> &str {
    let configured = settings.utility_model.trim();
    if configured.is_empty() { &settings.model } else { configured }
}
```

**Acceptance:** with a utility model set, a reformat attempt records a
`usage_events` row naming the utility model, and the main turn's row still names
the main model. With it blank, both name the main model and behaviour is
byte-identical to today.

## Step A3 — Two-phase turn *(gated: do not start without measuring A2 first)*

This is the large win — roughly **10× on deep turns** — and the large risk. It
is written down so the shape is agreed, not so it is done immediately.

**Shape.** Split an agent turn into a retrieval phase and a proposal phase:

1. **Retrieval phase, utility model.** Run the agent loop with
   `propose_changeset` withheld from the roster, so the phase can only gather.
   The `ToolRegistry` already gates tools by `proposal_enabled`
   (`ToolRegistry::from_parts`), so the mechanism exists.
2. **Proposal phase, main model.** One call, carrying the evidence the first
   phase gathered, with the full roster.

**Why phases and not per-round routing.** Fact 2. The cache is per-model; the
retrieval phase keeps one cached prefix on the cheap model and the proposal
phase pays one cache miss on the strong model. Alternating models round to round
would miss on every round and cost more than it saves.

**Estimated effect**, using conversation 39 (19 calls, 638k prompt, $0.894): 18
retrieval calls at utility price plus one strong call over the accumulated
transcript lands near **$0.08**.

**The risk, stated plainly.** The proposal is written by a model that did not
gather its own evidence. If the utility model retrieves badly, the strong model
proposes from a bad picture and the failure is harder to diagnose than today's.
Gate this behind the A2 measurement and the eval harness — a scoreboard
regression here must block the change.

---

# Workstream B — Round visibility

## Step B1 — Remove the round counter from the label

`src/components/chat/AgentActivity.tsx:93`:

```tsx
return round && round.round > 1 ? `${doing} · round ${round.round} of ${round.maxRounds}` : doing;
```

Delete the round clause; return `doing`.

Three reasons, in order of weight:

1. **It is a denominator that is not a quota.** `round 7 of 16` reads as *nine
   left*. 16 is a crash barrier (fact 4), so the label shows progress toward a
   failure the user is not actually approaching, and makes ordinary deep work
   look like it is about to break.
2. **Rounds are not work.** One round may be a single file read or ten. The
   narration beside it already says what is happening, and says it better.
3. **It is not actionable.** No setting the user can reach responds to
   `round 12 of 16`. That number is for the developer, in the audit trail, where
   it already is.

## Step B2 — Keep the event, show elapsed time instead

**Do not remove `agent:round_started`.** It feeds the audit trail and it is what
`RoundSink` uses to clear per-round narration
(`useAgentActivityStore.ts:47` — each round narrates afresh). Removing it would
leave the previous round's text on screen.

Keep `roundByMessage` in the store; stop rendering the number. If a progress
signal is wanted in its place, show **elapsed time since the turn started** —
that is the thing a waiting user actually wants to know, and it does not imply a
ceiling.

**Acceptance:** the activity pane never shows a round number. Narration still
clears between rounds. The audit trail still records `round_index`.

## Step B3 — Make the limit message match what happened

`src-tauri/src/agent/orchestrator.rs:1373`:

```rust
fn limit_message(kind: AgentLimitKind) -> String {
    format!(
        "Reached {} before a final answer, and a summary could not be generated.",
        kind.description()
    )
}
```

Two defects:

- **It contradicts the outcome.** Per [Preconditions](#preconditions), a limit
  with a staged draft *does* seal and deliver it — but the message says a
  summary could not be generated and mentions nothing about the files. The user
  is told the turn failed while a reviewable changeset sits attached to it. This
  is the actual cause of the "why does it stop like this" reaction, not the
  round number.
- **It is internal vocabulary with no next step.** `kind.description()` yields
  strings like `"the agent round limit"` (`src-tauri/src/agent/mod.rs:40`),
  which name an implementation detail and suggest no action.

Make the message conditional on whether a draft was sealed. `limit_reached()`
already knows — `seal_unsubmitted_draft` returns `Option<ToolCall>`. Sketch:

- **Sealed:** say the work was kept and point at the diff. *"This turn ran long
  and stopped before writing a summary. The files it staged are in the diff —
  review them, or send a follow-up to continue."*
- **Nothing sealed:** say so, and give the next step. *"This turn ran long and
  stopped before proposing any changes. Try narrowing the request."*

Keep `kind` in the audit record either way; it belongs in the log, not the
sentence.

**Acceptance:** a turn that exhausts its rounds with a staged draft shows a
message naming the kept work; one with no draft shows a message naming a next
step. Neither uses the phrase "round limit". `audit_limit_reached` still records
the kind.

---

## Acceptance criteria

- `cargo test`, `cargo clippy --all-targets`, `cargo fmt --check`,
  `npx tsc --noEmit`, `npx eslint src --max-warnings=0` all clean.
- `cargo test --test agent_eval` — the replay scoreboard does not regress. This
  is the gate for anything in workstream A; it needs no API key and costs
  nothing.
- A2: with a utility model configured, `usage_events` shows two distinct models
  for a turn that reformats; with it blank, one.
- A0: `run_id` is populated for usage inside a run.
- B: no round number is rendered anywhere in the activity pane.
- The prompt cache hit rate on the main model **does not fall** below the
  measured 87.5% baseline. A drop means a routing change broke prefix stability
  and must be reverted.

## Manual verification

Baseline before, and again after:

```sql
-- Cache health per model. Must not regress on the main model.
select model, count(*) calls, sum(prompt_tokens) prompt,
       round(100.0*sum(cached_tokens)/nullif(sum(prompt_tokens),0),1) cached_pct,
       round(sum(cost_usd),3) usd
from usage_events group by model order by sum(prompt_tokens) desc;

-- Where the money actually is: concentration by conversation.
select conversation_id, count(*) calls,
       sum(prompt_tokens-cached_tokens) uncached, round(sum(cost_usd),3) usd
from usage_events group by conversation_id order by uncached desc limit 8;

-- A0's two gaps. Both should stop growing.
select sum(run_id is null) null_run, sum(cost_usd is null) null_cost, count(*) total
from usage_events;
```

Then by hand: run one agent turn that takes several rounds and confirm the
activity pane shows narration and tool rows with no round number; force a
round-limit turn and confirm the message names the kept draft and the diff
contains it.

## Deliberate non-goals

- **Adding a third provider.** `PROVIDERS` is deliberately two
  (`src-tauri/src/constants.rs:46`), and a saved `custom` provider is read back
  as the default on purpose (`settings.rs:224`). The utility model uses the
  configured provider. Adding a provider is separate work with its own approval.
- **Lowering `MAX_AGENT_ROUNDS`.** See [Preconditions](#preconditions).
- **Reducing the context budgets.** `MAX_CONTEXT_TOKENS = 200_000`,
  `MAX_MAP_TOKENS = 60_000` and `MAX_CONTEXT_FILES = 400` are ceilings, not
  actuals — measured average prompt is 5.9k–37k. They are headroom and cost
  nothing. Lowering them would re-break retrieval and save no money.
- **Per-round model switching.** Ruled out by fact 2; see
  [Binding boundaries](#binding-boundaries).
- **Removing `agent:round_started`.** Ruled out by step B2.
- **Re-implementing the round-limit auto-seal.** Already done and tested; see
  [Preconditions](#preconditions).

## Open question for whoever picks this up

Per-result caps on tool output were identified as a third lever and are **not**
specced here. The reasoning: in an agent loop a tool result's cost is its size
multiplied by the number of rounds that follow it, because every later round
re-sends it. `MAX_AGENT_TOOL_TOKENS` (150k) is a per-*turn* ceiling; there is no
per-result cap, and `MAX_FILES_PER_TOOL_CALL` is 25. Head/tail elision on large
results would cut deep-turn cost directly. Worth measuring after A2, and
speccing separately if the numbers justify it.
