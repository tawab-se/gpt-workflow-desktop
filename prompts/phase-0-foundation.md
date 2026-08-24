# Phase 0 — Foundation

**Status:** awaiting approval
**Spec:** `AGENTS.md` (authoritative) · `PLAN.md` §7 Phase 0, §9 M1
**Budget:** 12 h (PLAN §7, revised from 8 h — see §1 below)
**Exit (PLAN §7):** app launches, writes and reads the database, stores and retrieves a key from the OS credential store.

---

## 1. Starting state and why this is 12 h, not 8 h

Commit `1509bbd`. A Tauri 2 + React 19 + Vite + Tailwind v4 + shadcn scaffold, ~636 LOC.

Present and correct: Tauri 2, React 19, Vite 7, Tailwind v4, shadcn `new-york`, the `get_app_info` typed round-trip, the set/has/clear secrets shape with no getter.

The rework is the storage layer. The scaffold uses `tauri-plugin-sql` with the **webview issuing SQL directly** (`src/lib/settings.ts`), and `capabilities/default.json` grants `sql:allow-execute`. That violates AGENTS §4 (Store is "the only module that talks to the database"), §20 (UI "renders state only"), and §22 (minimum-scoped capabilities). Replacing it with `rusqlite` behind typed commands is ~4 h that was not in the original 8. PLAN decision 11 frees exactly 4 h from Phase 8, so the 158 h core total is unchanged.

Also absent: product identity, the toolchain, structured logging, CI, tests, state library.

---

## 2. Decisions of record

All confirmed 24 Aug 2026 and now recorded in `PLAN.md` §2. Cited here by their PLAN decision number so this file does not become a second source of truth.

| PLAN # | Decision | Effect on this phase |
| --- | --- | --- |
| 8 | Product name is **DevLoop**; identifier `com.tawab.devloop`. Repo directory stays `gpt-workflow-desktop`. | W2 |
| 9 | API key in the OS credential store via `keyring`, never SQLite. User-editable through the Settings Provider tab. | W5, W8 |
| 10 | OS-touching layers behind a `cfg` boundary — Linux for dev, Windows for delivery. | W7 |
| 11 | **Accessibility descoped.** AGENTS §25 removed; no `eslint-plugin-jsx-a11y`. Empty/loading/error states survive as UI completeness. | W1, W8 |
| 12 | Settings tiered Basic/Advanced. All 13 §14 guards enforced in the Runner regardless of tier. | W4, W8 |
| 13 | Cost visible in three places: log, composer, stage tracker. | W4 only (constants); the readouts are Phase 7 |
| 14 | Dark theme only, from the client's concept: `#0d0f12` ground, `#7c5cff` accent, as Tailwind v4 tokens. | W8 |

Two further calls, mine unless corrected:

- **Zustand** for client state. AGENTS §5 requires one of Zustand or Jotai and forbids mixing.
- **pnpm**, per AGENTS §24.

AGENTS.md has been amended for decisions 9–14, so this phase carries **no deviations from spec**. The pre-amendment text is archived at `../devloop/AGENTS.md.bak` and `../devloop/PLAN.md.bak`.

---

## 3. Work items

### W1 — Toolchain and checks · ~2 h

AGENTS §24 names eight checks. Six become real here; `tauri build` is conditional and `verify:sidecar` is Phase 6.

- Migrate npm → **pnpm**. Delete `package-lock.json`, generate `pnpm-lock.yaml`, add `packageManager`.
- Scripts: `typecheck` (`tsc --noEmit`), `lint` (`eslint .`), `test` (`vitest run`), plus existing `dev`, `build`, `preview`, `tauri`.
- ESLint 9 flat config with `typescript-eslint` and `eslint-plugin-react-hooks`. **No `jsx-a11y`** (decision 11).
- Vitest + `@testing-library/react` + `jsdom`.
- `rustfmt.toml` (defaults); clippy gated at `-D warnings`.
- `.github/workflows/ci.yml`, two jobs:
  - **linux** — install the GTK/WebKit dev packages, then `pnpm typecheck`, `pnpm lint`, `pnpm test`, `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`
  - **windows** — `cargo clippy --all-targets -- -D warnings`, `cargo test`. This is what keeps the delivery target honest while development happens on Linux.

**Acceptance:** six checks green locally and in CI from a clean clone.

### W2 — Product identity · ~0.5 h

- `tauri.conf.json`: `productName` → `DevLoop`, `identifier` → `com.tawab.devloop`, window title → `DevLoop`.
- `Cargo.toml`: package `devloop`, lib `devloop_lib`, real `description` and `authors` (currently `"A Tauri App"` / `"you"`).
- `main.rs` updated for the new lib name.
- Keyring service `DevLoop`, account `openai` — an account name identifying the *provider* per §21, not today's hardcoded `openai_api_key`.
- README rewritten: DevLoop, Linux dev prerequisites (the nine `-dev` packages), Windows delivery prerequisites, pnpm commands, the §24 check list.

**Acceptance:** no `gpt-workflow-desktop` / `gptworkflowdesktop` string survives outside the directory name and git history.

### W3 — Storage rework · ~3 h ⭐

- Remove `tauri-plugin-sql` from `Cargo.toml`, `lib.rs`, `package.json`; delete `src/lib/settings.ts`.
- Strip `sql:default`, `sql:allow-load`, `sql:allow-execute`, `sql:allow-select` from `capabilities/default.json`.
- Add `rusqlite` with `bundled` (§5); connection in Tauri managed state.
- `src-tauri/migrations/0001_initial.sql`. **Only `settings` and `logs`** — the other ten §6 tables arrive with the phases that use them. Creating twelve now is over-building against §1.
- `store/mod.rs`: connection setup, migration runner tracked in `user_version`, WAL mode, `foreign_keys=ON`.
- `store/settings.rs`: typed get/set over a `Settings` struct, not stringly-typed key/value at the API boundary.
- Database at `app_data_dir()/devloop.db`, directory created on first run.

**Acceptance:** zero SQL in the frontend. Settings survive a restart. `capabilities/default.json` grants nothing beyond `core:default` and `opener:default`.

### W4 — Module skeleton and constants · ~1 h

§4 names ten layers; creating ten empty modules now is over-engineering (§26). Create what Phase 0 populates: `store/`, `ipc/`, `secrets.rs`, `logging/`, `platform/`, `constants.rs`.

`src-tauri/src/constants.rs` and `src/lib/constants.ts` hold **all thirteen** §14 guards — including the ones the Basic settings tier will not surface (decision 12), because §26 requires one constants module per side and enforcement is independent of presentation.

`ARCHITECTURE.md` records the §4 boundaries and which phase fills each module.

**Acceptance:** a Rust test asserts every constant matches its §14 documented default, so spec drift fails CI.

### W5 — IPC surface · ~1.5 h

- `ipc/mod.rs` with submodules per domain. Handlers validate, dispatch, return typed results (§19) — no business logic.
- Phase 0 commands: `get_app_info` (retained), `get_settings`, `update_settings`, `set_api_key`, `has_api_key`, `clear_api_key`.
- One `IpcError` carrying a **machine-readable code** and a **human-readable message** (§19). Today's `SecretError` serialises to a bare string and loses the code — replace it.
- `src/lib/ipc.ts` gains typed wrappers, keeping the existing hand-maintained snake_case → camelCase mapping.

**Acceptance:** every command returns a typed `Result`; every error carries a code.

### W6 — Structured logging · ~1.5 h

- `tracing` + `tracing-subscriber` initialised at startup; stdout sink for `tauri dev`, rolling file under `app_data_dir()/logs/`.
- `store::logs::append` writing the §6 `logs` columns. Filtering, `.jsonl` export, and retention pruning are Phase 7.
- Phase 0 events: app start, app shutdown, migration applied, settings updated, API key set/cleared **(the event, never the value)**, every error with its cause chain.
- **Redaction is built now, not later.** §18 and §22 both forbid logging the key. Add `secrets::redact` plus a test proving a known key value cannot survive a round-trip into the `logs` table.

**Acceptance:** the redaction test passes.

### W7 — Platform abstraction · ~1 h

Deliberately minimal — Phase 0 does not build Exec (§12 is Phase 5).

- `platform/mod.rs` exposing `data_dir()`, `logs_dir()`, `runs_dir()`.
- The default shell constant is `cfg`-gated now (`powershell` on Windows, `sh` on Linux) so Phase 5 has a boundary to build against rather than a hardcode to unpick.
- No exec trait, no process handling, no stubs for later phases.

**Acceptance:** `cargo check` green on both Linux and Windows in CI.

### W8 — UI shell and Settings · ~1.5 h

The full §20 three-column layout is Phase 2/8. Phase 0 builds the frame, the theme, and the Settings Provider tab.

- Zustand store for settings and key status.
- **Theme tokens first** (decision 14): `#0d0f12` ground, `#12151a` panels, `#2a3039` lines, `#7c5cff` accent, defined once as Tailwind v4 theme variables. Never scattered literals. This is what makes the M1 demo look like the client's concept instead of default shadcn.
- **Settings modal** (shadcn `dialog`, already a dependency), **Provider tab**:
  - Base URL — text, defaulting to the OpenAI endpoint, editable per §16
  - Model — free text; the fetched model list is Phase 2
  - API key — password input, **Save key** / **Clear key**, status as stored/not-stored, never as a value
  - Provider and model persist to `settings`; the key goes to the keyring
  - Tier scaffolding (Basic/Advanced) is laid in but the Limits tab itself is Phase 7
- Replace the three demo cards with a diagnostics panel proving the exit criteria: app info from the typed command, and a launch counter read/written through the **Rust** settings command.
- **Fix the StrictMode double-increment.** `App.tsx:26` currently increments the launch counter in a `useEffect`, which fires twice in dev and races two read-modify-writes against one row. Move the increment to Rust at startup, where it happens once and is not a React concern.
- Empty, loading, and error states for every view added here (§20 — survives decision 11).

**Acceptance:** settings round-trip through the UI; the counter increments by exactly one per launch.

---

## 4. Tests required

| Test | Asserts |
| --- | --- |
| Migration runner | Applies to an empty DB, idempotent on re-run, sets `user_version` |
| Settings round-trip | Write then read across a fresh connection |
| Constants vs spec | Every §14 default matches its documented value |
| Log redaction | A known key value cannot appear in a stored log row |
| Secrets round-trip | set → has(true) → clear → has(false); `NoEntry` maps to `false`, not an error |
| IPC error shape | Every error carries a code and a message |
| Frontend smoke | Settings modal renders and round-trips through mocked IPC |

---

## 5. Explicitly out of scope

Projects and command configuration (Phase 1); provider trait and streaming (Phase 2); changesets, diff, Apply gate (Phase 3); `git2` (Phase 4); exec and the run loop (Phase 5); Probe sidecar and discovery (Phase 6); price table, budgets, and the cost readouts from decision 13 (Phase 7); installer (Phase 8). The ten remaining §6 tables. The Limits settings tab. `verify:sidecar`.

---

## 6. Verification steps to hand back

1. `pnpm install`
2. `pnpm typecheck && pnpm lint && pnpm test`
3. From `src-tauri/`: `cargo fmt --all --check && cargo clippy --all-targets -- -D warnings && cargo test`
4. `pnpm tauri dev` — needs the nine GTK/WebKit `-dev` packages; README lists them
5. Settings → Provider. Enter a key, save. Status reads "key stored".
6. Confirm it landed in the credential store under service `DevLoop`, account `openai`. Linux: `secret-tool search service DevLoop`.
7. `grep` the database and every file under the data directory for the key value. It must not appear.
8. Note the launch counter, fully quit, relaunch. It incremented by exactly one.
9. Clear key. Status reads "no key stored"; the credential is gone.
