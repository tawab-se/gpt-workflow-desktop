# Architecture

Layer boundaries are defined in `AGENTS.md` section 4 and are binding. This file
records which module exists today and which phase fills the rest, so an empty
directory is a schedule, not a mystery.

## Rust (`src-tauri/src/`)

| Module | Purpose | Phase |
| --- | --- | --- |
| `constants.rs` | Every section 14 guard, defined once | 0 ✅ |
| `platform/` | OS-specific paths and the default shell | 0 ✅ |
| `store/` | SQLite. The only module that talks to the database | 0 ✅ |
| `secrets.rs` | OS credential store, plus log redaction | 0 ✅ |
| `logging/` | `tracing` sinks and the `logs`-table writer | 0 ✅ |
| `ipc/` | Thin command handlers: validate, dispatch, return | 0 ✅ |
| `projects/` | Path validation, Git detection, command suggestion (business logic, not `store/` or `ipc/`) | 1 ✅ |
| `model/` | Native OpenAI Responses/Chat Completions and Anthropic Messages clients, Custom OpenAI-compatible transport, prompt assembly, streaming, usage | 2 ✅ / Enhancement ✅ |
| `agent/` | One bounded loop over every transport (`transport.rs`: Responses, Anthropic Messages, Chat Completions), parallel read-only tool dispatch with serial draft edits, per-round budgets, context-window pruning, a build rehearsal before a draft becomes a proposal, cancellation, and metadata-only audit | Enhancement ✅ |
| `context/` | `denylist` (globs + the entropy/connection-string heuristic), `pins` (file listing, token estimate), `sidecar` (the Probe client: search/extract/symbols, timeout + tree kill), `query` (deterministic term extraction), `error_trace` (one table of `path:line` shapes), `symbol_map` (outline + file-set fingerprint), `assemble` (section 15 precedence, limits, every candidate recorded), `discover` (store/settings glue shared by chat and the Runner) | 2 ✅ / 6 ✅ |
| `changeset/` | `schema` (the section 9 shape and the provider JSON schema), `paths` (escape/symlink/`.git` rejection), `validate` (against disk, in order, with an overlay), `diff` (`similar` line counts, language), `apply` (all-or-nothing, temp-and-rename, pre-image rollback) | 3 ✅ |
| `git/` | `checkpoint` — commit / `HEAD` / initial commit, the non-Git snapshot with its `manifest.json`, and the pre-image readers the Diff tab uses for an applied changeset (Phase 3); `revert` — hard reset to the checkpoint plus removal of the run's created files, or snapshot restore from the manifest (Phase 4). Status and diff are not needed yet | 3–4 ✅ |
| `exec/` | `spawn` (section 12 shell wrappers behind the `cfg` boundary, API-key env strip), `capture` (interleaved `[out]`/`[err]` log file, batched `run:output`, timeout, cancel, readiness), `kill` (`taskkill /T` / process group), `excerpt` (section 13, one `ERROR_PATTERNS` list), `Processes` (per-project START tracking, kill-all on close), `orphans` (dev servers a crashed launch left running, swept at the next start against pid + start time) | 5 ✅ |
| `runner/` | The section 8 machine: `pipeline` (CHECKPOINT → APPLY → BUILD → START → TEST → repair loop, pause/resume, cancel), `stages`, `repair` (the section 8 message as a `tool_result` row), `guards` (attempt ceiling, repeated-failure signature; Phase 7 adds budgets), `turn` (one model turn with section 9's reformat — shared with the chat command). `ActiveRuns` keeps live tasks sequential per project; `RunControl` holds cancel tokens | 3–5 ✅ |
| `cost/` | `PriceTable` (bundled `resources/model-prices.json`, user override in the data dir; exact-id lookup with date-suffix and alias fallbacks; unpriced is `None`, never zero), `cost_usd` / `estimate_usd`, and `budget` (run and daily ceilings checked **before** dispatch, the once-a-day 80 % warning) | 7 ✅ |

Modules are created by the phase that populates them. Ten empty directories
would be over-building against section 1.

## Frontend (`src/`)

| Path | Purpose |
| --- | --- |
| `lib/ipc.ts` | The only bridge to the backend. No SQL, no filesystem, no provider calls |
| `lib/constants.ts` | Mirror of `constants.rs`, for display only |
| `store/` | Zustand client state (section 5, PLAN decision D5) |
| `store/useLayoutStore.ts` | Chrome state — rail, panel, tab, widths. Persisted to the `settings` table's `ui` group, debounced |
| `components/ui/` | shadcn primitives |
| `components/layout/` | The section 20 frame: `AppShell`, `TopBar`, `Rail`, `CentreColumn`, `SidePanel`, and their parts |
| `components/projects/` | `AddProjectDialog`, `ProjectSettingsSheet` (Phase 1) |
| `store/useProjectStore.ts` | The project registry: list, active project, its commands (Phase 1) |
| `components/chat/` | `Transcript`, `MessageBubble`, `StreamingMessage`, `ToolResultMessage`, `Composer`, and `ContextFilesDialog` for per-message project context (Phase 2); `ChangesetCard` — summary, file list, Apply / Reject / View diff, run progress (Phase 3) |
| `store/useChatStore.ts` | Conversations, messages, streaming state; registers the `message:*`/`context:resolved` event listeners once, at module scope (Phase 2). Phase 3 adds `message:created` and attaches `changesetId` from the `changeset:*` events |
| `store/useChangesetStore.ts` | Changeset views per card, the active diff, run stage/outcome; the only caller of `applyChangeset` and `rejectChangeset` (Phase 3) |
| `store/useRunStore.ts` | Runs, steps, the bounded output tail per step (`run:step` / `run:output`), `revert` and `cancel` — the only callers of `revertRun` / `cancelRun`; exports the `canRevert` rule the card and the tab share (Phases 4–5) |
| `components/runs/` | `RunsTab` (status, stage strip, checkpoint, attempts, Revert/Reverted per run), `RevertDialog` (the section 11 confirmation), `StageTracker` (the section 20 live tracker: per-attempt stage rows, output tail, Cancel, Open App) (Phases 4–5) |
| `components/context/FilesTab.tsx` | The Files side-panel tab: the resolved set for the draft (source, rank, tokens, selected/excluded), dropped candidates, withheld files, exclusions and deny patterns, and the last-sent selection (Phases 2, 6) |
| `store/useContextStore.ts` | The draft's context preview, per-message selected context files, and discovery-unavailable notice (Phase 6) |
| `lib/cost.ts` | Cost formatting: a total that includes an unpriced call is labelled, never summed silently (Phase 7) |
| `components/logs/LogsTab.tsx` | The Logs tab: level/project/run filters, keyset "Load older", live tail on `log:appended`, `.jsonl` export (Phase 7) |
| `components/SettingsDialog.tsx` | Provider (Phase 0/2) and the tiered Limits tab — Basic and Advanced, defaults and per-field reset, validation mirrored from the backend (Phase 7) |
| `components/diff/` | `DiffPanel`, `FileDiffView`, the Shiki singleton, and the `?diffPreview` sample — built in Phase 2 (decision C5), fed by `useChangesetStore` from Phase 3 |
| `hooks/useShortcuts.ts` | The one keyboard table. No component binds a shortcut of its own |
| `index.css` | Theme tokens (PLAN decisions 14 and 17). Colours, fonts, and radii are defined here, never inline |

## Rules worth restating

- The UI never touches the filesystem, spawns a process, or calls a provider.
- The Store is the single source of truth for anything surviving a restart.
- Agent may call Model, Context, Cost, and Store. It cannot call Changeset
  application, Git, or Exec. Its only local tools are `search_project` and
  `read_project_files`; every result passes the Context safety gates.
- Nothing is written to a user's project without a checkpoint, and nothing is
  applied without a click. Sections 10 and 11.
- The API key lives only in the OS credential store. There is no `get_api_key`
  IPC command. `secrets::read_api_key` is a Rust-internal exception the model
  layer uses to build a request; it is never exported from `ipc/`.
- The secret denylist (section 15) applies unconditionally, including to
  pinned files — `context::pins::resolve_pinned` re-checks it even though
  `add_context_rule` already refused a denylisted pin at write time.

## Schema

Migrations are in `src-tauri/migrations/`, applied in order and tracked in
SQLite's `user_version`. Phase 0 creates `settings` (not in section 6's list)
and `logs`; Phase 1 adds `projects` and `project_commands`; Phase 2 adds
`conversations`, `messages`, `context_rules`, `usage_events` (one migration)
and `context_selections` (its own migration, per
`prompts/phase-2-chat-and-diff.md` W3); Phase 3 adds `changesets` and `edits`
(one migration) and `runs` and `run_steps` (another — created now so Phase 5
extends rows rather than altering tables). That completes section 6's list.
Phase 4 adds one column beyond it, `runs.reverted_at` (migration 0007,
`prompts/phase-4-revert.md` D3); Phase 5 adds `changesets.run_id` (migration
0008, `prompts/phase-5-run-loop.md` E6) so repair proposals link to their run.
Phase 6 adds `conversations.symbol_map_hash` (migration 0009,
`prompts/phase-6-discovery.md` F5) — the file-set fingerprint the symbol map
was last sent against. The section 14 guards live as `guard_*` rows in
`settings` from Phase 5 on (all thirteen from Phase 6); the constants are
their defaults. When the schema changes, the migration, the Rust structs, and
the TypeScript types change together.

Phase 7 adds no columns: `usage_events.cost_usd` is now filled at write time
(NULL for an unpriced model), `runs.cost_usd_total` is reconciled per call,
and the budgets, the 80 %-warning day, and the log retention are `settings`
rows. The price table is a bundled resource (`bundle.resources`), never
compiled in. Events beyond section 19: `budget:warning` (once per local day);
`log:appended` now fires from every audit row. `get_logs` takes a filter
object; `export_logs` writes the current filter to a `.jsonl` through the
save dialog with the redaction pass applied.

Migration 0010 adds `agent_tool_calls` (metadata only), durable citation
annotations on messages, and the `agent_search` / `agent_read` context sources.
The official OpenAI endpoint uses `/responses` in automatic transport mode;
custom compatible endpoints retain `/chat/completions` unless Responses is
explicitly selected. Hosted web search is opt-in.

Migration 0011 adds `messages.delivery_status`. Assistant placeholders begin
as `streaming`; terminal paths persist `completed`, `failed`, or `cancelled`.
Only completed assistant rows are replayed into provider history. Provider
streams must emit their protocol terminal event, and usage/cost persistence is
committed before another paid agent round can begin.

The Probe sidecar is declared in `tauri.conf.json` (`bundle.externalBin`),
pinned in `scripts/sidecar.json`, fetched by `pnpm fetch:sidecar`, and checked
by `pnpm verify:sidecar` before every build. It is never linked and never
fetched at runtime (section 15). `preview_context` takes the draft message
and the conversation (Phase 6 F11); `context:unavailable` reports a failed
discovery (section 15 failure behaviour).

Beyond section 19's lists, each recorded in its phase file's section 6:
`message:created` (a row the backend made on its own — reformat feedback and
its reply, and Phase 5's repair feedback) and `get_message` (Phase 3);
`list_runs` (Phase 4, the Runs tab). `run:state` carries stage names plus
`paused` and `reverted`; `run:step` carries the updated `run_steps` row and
`run:output` a batch of `{ source, text }` lines (Phase 5).
