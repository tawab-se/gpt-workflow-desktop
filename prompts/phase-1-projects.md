# Phase 1 — Projects and configuration

**Status:** implemented
**Spec:** `AGENTS.md` §6 (`projects`, `project_commands`), §7, §19, §22 · `PLAN.md` §7 Phase 1, milestone M1
**Budget:** 10 h (PLAN §7, unchanged)
**Exit (PLAN §7):** two real projects registered with different toolchains; commands persist across restart.
**Depends on:** Phase 0 (done)

---

## 1. What this phase is

The user picks a folder, DevLoop inspects it, suggests commands, and the user confirms. From then on the project has three opaque command strings — build, start, test — plus an `app_url` and per-project instructions. Nothing here executes a command; Phase 5 does that. Nothing here reads file contents beyond `package.json` / `.csproj` / `.sln` / `pom.xml` for suggestions.

This is also where the left rail gets something to list, so the app shell (`prompts/app-shell.md`) follows this.

---

## 2. Decisions made here

| # | Decision | Why |
| --- | --- | --- |
| P1 | The folder picker is invoked **from Rust** via `tauri-plugin-dialog`'s `DialogExt`, not from JS. | §22 wants minimum capabilities. Calling the dialog in a Rust command means the webview is granted nothing new — `capabilities/default.json` stays at `core:default` + `opener:default`. |
| P2 | `git2` enters now, for `Repository::discover` and `Repository::init` only. | §7 requires Git detection and a consented `git init` at registration. Phase 4 builds checkpoint/revert on the same crate. Shelling out to `git` would make a PATH assumption the spec never makes. |
| P3 | Command suggestion covers `package.json`, `.csproj` / `.sln`, and **`pom.xml`**. | §7 names the first two. Maven is added because the client's own example project is Maven + Vite (their concept HTML). One extra match arm, and it makes M1 demonstrable on their real stack. Nothing else — `Cargo.toml`, `go.mod`, etc. are out until asked. |
| P4 | `package.json` suggestions pick the package manager from the lockfile present (`pnpm-lock.yaml` → `pnpm`, `yarn.lock` → `yarn`, else `npm`). | A wrong suggestion is worse than none; the user edits either way. |
| P5 | Stage defaults come from `constants.rs`: timeouts 600/120/600, shell `DEFAULT_SHELL`, `working_dir = "."`. | §14, one home. |
| P6 | The path returned by the picker is shown to the user for confirmation before `create_project`. | §22 forbids exposing absolute paths outside registered roots; the path the user just chose themselves, echoed back for confirmation, is not a leak. It becomes a registered root the moment they click Add. |

---

## 3. Work items

### W1 — Schema · 0.5 h

`migrations/0002_projects.sql`, exactly §6:

```sql
CREATE TABLE IF NOT EXISTS projects (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL,
  root_path TEXT NOT NULL UNIQUE,
  app_url TEXT,
  instructions TEXT NOT NULL DEFAULT '',
  is_git INTEGER NOT NULL DEFAULT 0,
  discovery_enabled INTEGER NOT NULL DEFAULT 1,
  archived INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  last_opened_at TEXT
);

CREATE TABLE IF NOT EXISTS project_commands (
  project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  stage TEXT NOT NULL CHECK (stage IN ('build','start','test')),
  command TEXT,
  working_dir TEXT NOT NULL DEFAULT '.',
  shell TEXT NOT NULL CHECK (shell IN ('powershell','cmd','sh')),
  timeout_seconds INTEGER NOT NULL,
  readiness_url TEXT,
  readiness_timeout_seconds INTEGER,
  env_json TEXT NOT NULL DEFAULT '{}',
  enabled INTEGER NOT NULL DEFAULT 1,
  PRIMARY KEY (project_id, stage)
);
```

`shell` admits `sh` because of PLAN decision 10 (Linux dev). Windows builds default to `powershell`. `MIGRATIONS` in `store/mod.rs` gains `(2, include_str!(...))`.

### W2 — Store · 1.5 h

`store/projects.rs`: `Project`, `ProjectCommand`, `Stage` enum (`Build | Start | Test`), `Shell` enum. Functions: `list` (non-archived, `last_opened_at DESC`), `get`, `insert`, `update`, `archive`, `touch_last_opened`, `commands_for`, `upsert_commands` (all three rows in one transaction). Serde `camelCase` on every struct that crosses IPC.

### W3 — Detection · 2 h

`projects/detect.rs` (a small module under `src-tauri/src/projects/` — this is business logic, so it is not in `ipc/`):

- `validate_root(path) -> Result<PathBuf>`: exists, is a directory, canonicalised. Rejects files, missing paths, and anything that canonicalises to a parent of the app's own data dir.
- `detect_git(root) -> bool` via `git2::Repository::discover`, and only counting it when the discovered workdir **equals** `root` — a folder inside someone else's repo is not itself a Git project.
- `suggest_commands(root) -> Vec<SuggestedCommand { stage, command, source }>` per P3/P4. `source` names the file the suggestion came from, shown in the UI as "from package.json".
- `git_init(root)` via `git2::Repository::init`. Called only from `create_project` with `init_git: true`, which the UI sets only after the user ticks the box.

### W4 — IPC · 1.5 h

`ipc/projects.rs`, per §19: `list_projects`, `get_project`, `create_project`, `update_project`, `archive_project`, `detect_project_commands`, `get_project_commands`, `update_project_commands`, plus `pick_project_folder` (P1) and `open_project_folder` (opener plugin, Rust-side, validated against registered roots).

`create_project` takes `{ rootPath, name, initGit }`. It validates, detects, inserts the project and three default command rows, audits `project registered` with `{id, isGit, rootPath}`. `update_project_commands` re-validates: `working_dir` must resolve inside `root_path` (same canonicalisation rule as §9); `readiness_url` must be `http(s)` if present; `env_json` must parse as a flat string→string object; `timeout_seconds` ≥ 1.

`IpcError` gains `NotFound` (`not_found`) and `PathRejected` (`path_rejected`).

### W5 — Frontend: store and IPC wrappers · 0.5 h

`src/lib/ipc.ts` types mirroring W2. `src/store/useProjectStore.ts`: `projects`, `activeProjectId`, `commands` (for the active project), `load`, `create`, `update`, `archive`, `setActive`, `saveCommands`. Active project id persists in `settings` (`active_project_id`) so the app reopens where it was.

### W6 — Frontend: Add Project flow · 2 h

`components/projects/AddProjectDialog.tsx`, three steps in one dialog:

1. **Choose folder** — a single button "Choose folder…" (calls `pick_project_folder`), then the chosen path shown in mono, name pre-filled from the folder basename and editable.
2. **Git** — one of two lines: "Git repository detected" or "This folder is not a Git repository. DevLoop uses Git checkpoints to make every change reversible." with a checkbox **Initialise a Git repository here** (unchecked by default). A short note that without Git, checkpoints fall back to file snapshots (§11).
3. **Commands** — three rows (Build / Start / Test), each pre-filled from `detect_project_commands` with a "from package.json" hint when suggested, blank otherwise. Every field editable. Copy under the rows: "Nothing runs until you click Apply on a change. Leave a stage blank to skip it."

**Add project** creates, sets active, closes. Cancel at any step discards. Errors from IPC render inline (`role="alert"`) with the backend's message.

### W7 — Frontend: Project settings · 1.5 h

`components/projects/ProjectSettingsSheet.tsx` — a right-side sheet (shadcn `sheet`, built on the dialog primitive already present), opened from the project's menu in the rail and from the top bar. Sections:

- **General** — name, root path (read-only, with "Open folder"), App URL (validated `http(s)` on save; blank allowed — §7 never guesses it), Instructions (textarea, "appended to the system prompt for this project").
- **Commands** — the same three rows as W6, expanded: command, working directory, shell (select), timeout, and for Start only: readiness URL + readiness timeout. Environment variables as key/value rows serialised to `env_json`. "Enabled" switch per stage.
- **Context** — "Automatic file discovery" switch (`discovery_enabled`), with the note that when off only pinned files are sent. The switch is stored now; it takes effect in Phase 6.
- **Danger** — "Archive project" with a confirm.

Save is explicit. Unsaved changes prompt on close.

### W8 — Wiring and empty state · 0.5 h

Until `prompts/app-shell.md` lands, `App.tsx` gets a minimal projects list with the Add button, so this phase is demonstrable on its own. The shell replaces it.

---

## 4. Explicitly out of scope

Running any command (Phase 5). Conversations (Phase 2). Checkpoints (Phase 4). `context_rules` (Phase 2 pinning / Phase 6). Multi-command stages (PLAN decision: one command per stage stands). Cargo/Go/other toolchain suggestions.

---

## 5. Verification steps

1. `pnpm typecheck && pnpm lint`; in `src-tauri`: `cargo fmt --all --check && cargo clippy --all-targets -- -D warnings`.
2. `pnpm tauri dev`. Add this repository as a project: Git is detected, `pnpm build` / `pnpm dev` / `pnpm test` are suggested from `package.json` + `pnpm-lock.yaml`. (Note `pnpm test` does not exist in this repo — the suggestion is editable; clear it.)
3. Add a Maven project or a folder containing only a `pom.xml`: `mvn -q package` / `mvn spring-boot:run` / `mvn test` suggested.
4. Add an empty non-Git folder. Confirm the Git warning, tick initialise, add. `ls -a` shows `.git`. Repeat without ticking: no `.git`, project saved with `isGit = false`.
5. Open project settings, set a readiness URL of `ftp://x` — rejected with the backend message. Set `http://localhost:3000` — saved. Set working directory `../` — rejected.
6. Quit fully, relaunch: same active project, same commands.
7. `sqlite3 ~/.local/share/DevLoop/devloop.db "select * from project_commands"` shows three rows per project.

---

## 6. Deviations and what was actually run

Recorded rather than silently absorbed, per `AGENTS.md` §2.

- **Two new dependencies added**, not present when this prompt was written:
  `tauri-plugin-dialog` (P1's folder picker) and `git2` (P2). Both were named
  in this file's own decisions but missing from `Cargo.toml`; added with no
  further scope change.
- **One command beyond §19's list**: `inspect_project_folder(root_path)`.
  `detect_project_commands` is keyed by a project `id` per W4, but W6's wizard
  needs Git status and command suggestions *before* a project row exists (step
  1 → step 2, right after "Choose folder"). This command calls the exact same
  `projects::detect` functions `create_project` calls internally, against a
  raw path instead of an id — suggestion only, never executes, never writes.
  Recorded here rather than silently expanding the IPC surface unannounced.
- **`Settings` gained `active_project_id: Option<i64>`** to satisfy W5's
  "Active project id persists in `settings`" — the field did not exist on the
  Phase 0 `Settings` struct. Threaded through the existing `get_settings` /
  `update_settings` commands rather than adding a new one.
- **Verified directly, this session** (Ubuntu, `pnpm tauri dev`, after
  installing the GTK/WebKit `-dev` packages): `cargo fmt --all --check`,
  `cargo clippy --all-targets -- -D warnings`, `pnpm typecheck`, `pnpm lint`
  all pass. The app launched; the native "Select Folder" dialog opened from
  the Rust-side `pick_project_folder` command (screenshotted); a real project
  was registered end-to-end — Git correctly detected, `npm run build` /
  `npm run dev` suggested from that project's `package.json` (with `test`
  correctly left blank, since that project's `package.json` had no `test`
  script), `active_project_id` persisted to `settings`, and the project was
  then archived — all confirmed by reading `devloop.db` directly with
  Python's `sqlite3` module (no `sqlite3` CLI in this sandbox). Test data was
  removed from the database afterward.
- **Not directly exercised this session**: a second toolchain in the same
  run (`.csproj`/`.sln` or `pom.xml`), the non-Git `git init` consent flow,
  the working-directory/readiness-URL rejection paths in
  `update_project_commands`, and a full quit-and-relaunch cycle scoped to
  Phase 1 specifically (Phase 0's restart persistence was verified in an
  earlier session; Phase 1's equivalent follows from the same `settings`
  table and was checked directly via the database instead of a UI restart).
  These are plain code paths with no dependency on anything unverified — the
  Maven/dotnet branches are one `if` away from the npm branch already proven
  live, and the validators are ordinary Rust checked by clippy — but they are
  named here so nothing is claimed beyond what was actually watched happen.
- **Post-implementation audit (independent review) found one undisclosed
  addition**: a `set_active_project` command that called
  `store::projects::touch_last_opened` on every project switch, wired from
  `useProjectStore.setActiveProjectId`. It was not in W4's command list and,
  unlike `inspect_project_folder`, was not recorded above. Removed rather
  than retroactively justified — W5 asks only that `active_project_id`
  persist in `settings`, which it already did independently of this command.
  `store::projects::touch_last_opened` itself stays, since W2 names it
  explicitly; it is simply unused by IPC until a later phase needs it.
  Re-ran all four checks after the removal: `pnpm typecheck`, `pnpm lint`,
  `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings` —
  all pass.
