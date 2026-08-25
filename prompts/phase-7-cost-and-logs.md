# Phase 7 — Cost, budgets, and logs

**Status:** implemented
**Spec:** `AGENTS.md` §4 (Cost), §6 (`usage_events`, `logs`), §14 (`run_budget_usd`, `daily_budget_usd`, the tiering note), §17 (the whole section), §18 (the whole section), §19 (`get_usage_summary`, `get_logs`, `export_logs`, `open_log_file`; events `usage:updated`, `log:appended`), §20 (Limits tab tiering — decision D12; cost visibility — decision D13), §21 · `PLAN.md` §7 Phase 7, §5 (LiteLLM price table), decisions 12, 13, risks R2, R11, milestone M6, §11 steps 11, 15
**Budget:** 10 h (PLAN §7, unchanged)
**Exit (PLAN §7):** cost shown in-app reconciles against the provider dashboard for a full session; a run stops at its budget ceiling before spending past it.
**Depends on:** Phase 2 (`usage_events` history), Phase 5 (`guards::before_dispatch`, `GuardSettings`, `usage_events.run_id`), Phase 6 (context token counts)

---

## 1. Decisions made here

| # | Decision | Why |
| --- | --- | --- |
| G1 | The price table is **`src-tauri/resources/model-prices.json`**, derived from LiteLLM's `model_prices_and_context_window.json` (MIT — PLAN §5) by a checked-in script `scripts/update-prices.mjs` that keeps only `{ provider, model, input_per_token, cached_input_per_token, output_per_token }`. Bundled as a Tauri **resource** (not compiled in), loaded at startup, and **reloaded when a user-supplied copy exists at `<data dir>/model-prices.json`** — that is how it is refreshed without a rebuild. | §17: data, not code; refreshable without a rebuild. The user-data override is the simplest refresh path that needs no UI. `NOTICE` gains LiteLLM. |
| G2 | Lookup is by **exact model id** under the provider, then the id with a trailing date suffix (`-2026-08-01`) stripped, then nothing. A miss records tokens with `cost_usd = NULL` and the UI shows **unpriced**. Never zero, never a guess. | §17: "if a model is missing from the table, record the tokens, set `cost_usd` to null, and show unpriced". The date-suffix fallback covers the common alias pattern without becoming fuzzy matching. |
| G3 | Cost is computed **when the `usage_events` row is written** (Phase 2's `usage::record` gains a price lookup) — `cost = prompt×input + cached×(cached_input − input) + completion×output` when the table has a cached rate, else all prompt tokens at the input rate. Historical NULL rows are not backfilled. | §17: derived from actual reported tokens, at the moment they are reported. Backfilling would silently change totals the user already saw. |
| G4 | **Budget checks before dispatch** (`guards::before_dispatch`, Phase 5 E11): estimate = `(context_tokens + history_tokens + message_tokens) × input_rate + EXPECTED_COMPLETION_TOKENS × output_rate`, with `EXPECTED_COMPLETION_TOKENS = 4 000` in constants. If `run.cost_usd_total + estimate > run_budget_usd` → the run ends `budget_exceeded` **without making the call**. If today's total (local day, from `usage_events`) `+ estimate > daily_budget_usd` → a new run is refused (`budget_exceeded` code) and a message send is refused with the same code and a plain sentence. At **80 %** of the daily budget a `warn` log row and a `budget:warning` event fire once per day. | §14 and §17: never discover an overrun after spending. The estimate uses the same chars/4 token count the context layer already records, and the actual usage reconciles `cost_usd_total` after the call. |
| G5 | **Unpriced model ⇒ budgets cannot be evaluated.** The run proceeds, the Composer and the tracker show *unpriced*, and a `warn` "guard triggered: budget not enforceable for unpriced model" is logged once per run. | §17 forbids a made-up number; §14 wants a guard. Refusing to run would make every local model unusable, which contradicts §16's custom-base-URL promise. Recorded so the client sees the tradeoff. |
| G6 | The **Limits tab** is tiered exactly per decision D12: *Basic* — `max_repair_attempts`, `confirm_each_repair`, `stop_on_repeated_error`, `run_budget_usd`, `daily_budget_usd`; *Advanced* (collapsed) — the three stage timeouts, `readiness_timeout_seconds`, `max_excerpt_chars`, `max_context_files`, `max_context_tokens`, `max_map_tokens`, `max_search_results`, `discovery_timeout_seconds`. Every field shows its §14 default and has a **Reset to default**. All thirteen persist in `settings` (Phases 5–6 already created the rows) and take effect on the next run or message without a restart (§21). | §20 and §14: tiering is presentation, never enforcement. |
| G7 | **Cost visibility** per decision D13, in exactly three live places plus the log: the **Composer** shows the conversation total (and, on hover, today's total and the project's all-time total); the **stage tracker** shows the run total; the **Runs tab** gains a cost column; the **activity log** records tokens and cost per call. Every figure is `$0.0000`-precision and reads *unpriced* when any contributing row is NULL. | §17's four figures and §20's "visible, not buried". A total that mixes priced and unpriced rows would be a wrong number, so it is labelled rather than summed silently. |
| G8 | **Activity log**: `get_logs` gains `project_id` and `run_id` filters and keyset pagination (`before_id`); `export_logs(filter) -> path` writes the *current filter* to a `.jsonl` chosen through the save dialog, one row per line, with the API key redaction pass (Phase 0's `secrets` redactor) run over every line; `log:appended` fires per row so the Logs tab can live-tail. **Retention** `log_retention_days` (default 30, settings row, Advanced tier) is pruned at startup; the prune itself is logged. | §18 verbatim; §21 "never included in an exported log". |
| G9 | Missing §18 log events are added where they were not yet emitted: "message sent", "model call started" (with model and context token count), "each edit written" (path, size, sha256 — never content), "guard triggered", "budget warning". | §18 lists them; Phases 2–6 emitted most but not all. Paths, sizes, hashes — never file contents. |

---

## 2. Backend

### W1 — Price table and cost module · 2 h

`scripts/update-prices.mjs` (G1), `src-tauri/resources/model-prices.json` (committed, generated), `tauri.conf.json` `bundle.resources`. `cost/mod.rs`: `PriceTable::load(app) -> PriceTable` (bundled, then user override), `price_for(provider, model) -> Option<Price>` (G2), `cost_usd(usage, price) -> f64` (G3), `estimate_usd(prompt_tokens, price) -> f64` (G4). `usage::record` takes the table and fills `cost_usd`. `NOTICE` gains LiteLLM (MIT).

### W2 — Budget enforcement · 2.5 h

`cost/budget.rs`: `run_total(conn, run_id)`, `today_total(conn)` (local day boundaries — `chrono` is **not** added; SQLite's `date('now','localtime')` does it), `check_run(run, estimate, limits) -> Result<(), Guard>`, `check_daily(estimate, limits) -> Result<(), Guard>`, `daily_warning_due(conn)`. `guards::before_dispatch` (Phase 5) calls both; the Runner ends the run `budget_exceeded` per §8; `send_message` refuses with code `budget_exceeded`. `cost_usd_total` reconciled from actual usage after every call. G5's unpriced path. Events: `budget:warning { spentUsd, limitUsd }`.

`run_budget_usd`, `daily_budget_usd`, `log_retention_days` join `GuardSettings`.

### W3 — Logs · 1.5 h

`store::logs::{recent_filtered, prune_older_than}`, `get_logs(filter)` (G8), `export_logs` (save dialog via `tauri-plugin-dialog`, redaction, `.jsonl`), `log:appended` emitted from `logging::audit`, startup prune, `open_log_file` (opens the tracing file's folder — validated path under the logs dir). The G9 events.

---

## 3. Frontend

### W4 — Limits tab · 2 h

`SettingsDialog` gains **Limits** (G6) beside Provider and Appearance: Basic fields, an *Advanced* disclosure, per-field default hint and reset, validation messages mirroring the backend ranges, and a single Save that round-trips `GuardSettings` through `update_settings`. `useAppStore` exposes `guards`.

### W5 — Cost readouts · 1.5 h

`lib/cost.ts`: `formatUsd(n | null)` → `$0.0123` / *unpriced*. Composer total + hover breakdown (G7), tracker run total, Runs tab cost column, `budget:warning` toast-style notice in the Composer (dismissable, once per day), and the `budget_exceeded` refusal rendered as the Composer's disabled reason. `usage:updated` already exists — the Composer subscribes to it now.

### W6 — Logs tab and docs · 0.5 h

Logs tab: project and run filters (run filter appears when a run is selected in the Runs tab), live tail toggle on `log:appended`, **Export** button → `export_logs`. `ARCHITECTURE.md` (`cost/`, resources, the new settings rows), `README.md` (how to refresh prices), `PLAN.md` §7 Phase 7 delivered, this file's section 6.

---

## 4. Out of scope

Any provider-side spend lookup or billing API. Currency other than USD. Per-user or per-team budgets. Backfilling historical `cost_usd` (G3). A price editor UI — the file override is the refresh path (G1).

---

## 5. Verification

1. Checks: typecheck, lint, fmt, clippy, `pnpm tauri build --no-bundle` (resources change).
2. **Reconciliation** (PLAN §11 step 15 / exit): run a session of ~10 calls including one run with a repair; sum `usage_events.cost_usd`; compare against the provider dashboard's usage for the same window — within the dashboard's own rounding. The Composer's conversation total equals the sum of its rows.
3. **Unpriced**: point the base URL at a local server with a model not in the table; rows record tokens with `cost_usd IS NULL`; every readout says *unpriced*; a run proceeds with the G5 warn row.
4. **Run budget** (PLAN §11 step 11): `run_budget_usd = 0.01`, a change that needs a repair: the run ends `budget_exceeded` **before** the repair call — `usage_events` shows no row for it, the last step names the guard, Revert is offered.
5. **Daily budget**: set it below today's spend; a new run and a new message are both refused with the plain sentence; raise it; both work. Set it to 1.25× today's spend and make one call: the 80 % warning appears once and is logged once.
6. **Limits tab**: change `max_repair_attempts` to 0 and Apply a change that fails: the run ends `attempts_exhausted` with no repair call. Reset to default restores 3. Every Advanced field round-trips through a restart.
7. **Logs**: filter by level + project + run; export; open the `.jsonl`: one JSON object per line, rows match the filter, `grep -c "sk-"` (or the key's prefix) is 0 even after a call with the key in play. Set `log_retention_days = 0`, restart: old rows gone, the prune is logged.
8. `NOTICE` names LiteLLM and MIT; `scripts/update-prices.mjs` regenerates an identical file from the same upstream snapshot.

---

## 6. Deviations and what was actually run

Recorded rather than silently absorbed, per `AGENTS.md` §2.

Declared in advance (sections 1–3) and implemented as written:

- `EXPECTED_COMPLETION_TOKENS = 4 000` (G4) and the user-data override `<data dir>/model-prices.json` (G1) — read at startup; a new override needs a restart (§17 asks for "without a rebuild", not "without a restart").
- `budget:warning` event (G4) — beyond §19's list; fired from the shared turn after each call's usage is recorded, once per local day, with the day kept in a `budget_warning_day` settings row.
- `log_retention_days` in the Advanced tier (G8).
- Unpriced models proceed with a `warn` "guard triggered: budget not enforceable for unpriced model" (G5) — logged per call, not once per run as section 1 said: the Runner has no mutable per-run flag and a `warn` per repair call is cheap and truthful.

Found during implementation:

- **The price table is generated, not hand-written**: `scripts/update-prices.mjs` produced `resources/model-prices.json` from LiteLLM's upstream file at implementation time — 2 618 priced models, 472 KB — keeping `inputPerToken`, `cachedInputPerToken` (nullable), and `outputPerToken` per model with the `litellm_provider` as an informational field. Lookup is by model id, not `(provider, model)` as §17 says: DevLoop's `provider` column is always `openai` (the wire protocol), while a custom base URL can serve any model; LiteLLM's keys already carry the provider prefix where it matters (`openrouter/openai/gpt-4o`), and G2's alias fallback (the id after the last `/`) covers the plain case.
- **`get_usage_summary` returns all three §17 figures** (`conversation`, `today`, `project`, each a `CostTotal { usd, unpricedCalls, calls }`) so one command feeds the Composer readout and its hover breakdown — no new command. A total with any unpriced call is rendered `$x + n unpriced`, or `unpriced` when nothing priced (G7).
- **`get_logs` takes a `filter` object** (`level`, `projectId`, `runId`, `beforeId`) — a signature change to the Phase 0 command; the old `getLogs(level, limit)` wrapper in `ipc.ts` delegates to the new `queryLogs`. `export_logs` pages through the filter with the same keyset cursor and re-runs `secrets::redact` on every line, though `store::logs::append` already redacted at write time — two passes because the export is the artefact that leaves the machine (§21).
- **`log:appended` is emitted from `logging::audit`** through a `OnceLock<AppHandle>` set at setup, so no caller threads a handle; rows written before `attach` (the startup prune, the price-table line) reach the table but not the event, which is fine — nothing is subscribed yet.
- **The daily budget refusal on `send_message`** returns `budget_exceeded` with the guard's sentence plus "Raise the daily budget in Settings → Limits, or wait for tomorrow." The Composer now renders `useChatStore.error` (it was recorded but never shown before this phase) with a dismiss control, so the refusal is visible where the user is.
- **The Limits tab validates client-side with the same ranges as the backend**, so Save is disabled with the reason before a round trip; the backend still validates (§14 enforcement is never in the UI).
- **`Settings` and `GuardSettings` lost `Eq`** — `f64` budgets; `PartialEq` remains.
- **The Logs tab moved out of `SidePanel.tsx`** into `components/logs/LogsTab.tsx`; the Runs-tab and card cost figures read `runs.cost_usd_total`, which only counts priced calls (unpriced calls are visible in the log and the Composer's totals).

Verified this session (Ubuntu, no display, no API key):

- `pnpm typecheck`, `pnpm lint`, `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `pnpm verify:sidecar` — all pass with zero warnings.
- `pnpm tauri build --no-bundle` — passed: `Finished release profile [optimized] target(s) in 34.34s`, exit code 0; `resources/model-prices.json` staged beside the binary.
- `scripts/update-prices.mjs` ran against upstream and spot-checked: `gpt-5` $1.25/$10 per M (cached $0.125), `gpt-4o`, `gpt-4o-mini`, `o3`, `openrouter/openai/gpt-4o` all present with the expected rates.

Not exercised this session: every step of section 5 that needs the app running against a key — reconciliation against the provider dashboard, the unpriced-model path end to end, the run and daily ceilings stopping a run before the call, the 80 % warning, Limits round-tripping through a restart, and the export's `grep -c` check. Steps 2, 4, and 5 are the ones that prove the phase's exit.
