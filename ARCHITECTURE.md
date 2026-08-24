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
| `model/` | Provider clients, prompt assembly, streaming, usage | 2 |
| `changeset/` | Edit parsing, validation, diff generation, application | 3 |
| `git/` | Checkpoint, revert, status, diff | 4 |
| `exec/` | Command spawning, capture, process lifecycle, readiness | 5 |
| `runner/` | The run state machine | 5 |
| `context/` | Discovery, the Probe sidecar, ranking, the denylist | 6 |
| `cost/` | Price table, usage accounting, budget enforcement | 7 |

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
| `hooks/useShortcuts.ts` | The one keyboard table. No component binds a shortcut of its own |
| `index.css` | Theme tokens (PLAN decisions 14 and 17). Colours, fonts, and radii are defined here, never inline |

## Rules worth restating

- The UI never touches the filesystem, spawns a process, or calls a provider.
- The Store is the single source of truth for anything surviving a restart.
- Nothing is written to a user's project without a checkpoint, and nothing is
  applied without a click. Sections 10 and 11.
- The API key lives only in the OS credential store. There is no `get_api_key`.

## Schema

Migrations are in `src-tauri/migrations/`, applied in order and tracked in
SQLite's `user_version`. Phase 0 creates `settings` and `logs`; the other ten
tables in section 6 arrive with their phases. When the schema changes, the
migration, the Rust structs, and the TypeScript types change together.
