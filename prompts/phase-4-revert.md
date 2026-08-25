# Phase 4 — Revert to checkpoint

**Status:** implemented
**Spec:** `AGENTS.md` §4 (Git layer), §6 (`runs`), §8 (termination: "offer a prominent Revert to checkpoint action. Never revert automatically"), §11 (revert rules), §19 (`revert_run`, `get_run`), §20 (Runs tab), §22 · `PLAN.md` §7 Phase 4, decision 6, milestone M3, §11 step 12
**Budget:** 5.5 h (Phase 4's 8 h less the 2.5 h of checkpoint creation delivered in Phase 3, decision C3 there)
**Exit (PLAN §7):** apply then revert restores the working tree exactly, in both a Git and a non-Git project.
**Depends on:** Phase 3 (done — checkpoint creation, `runs`, the card)

---

## 1. Decisions made here

| # | Decision | Why |
| --- | --- | --- |
| D1 | Git revert is `git2` `reset(HEAD→checkpoint, Hard)` **plus** deletion of the files the run's changeset *created*. | §11 names `reset --hard`. A hard reset leaves untracked files alone, and every `create` edit produces an untracked file, so reset alone would not restore the tree "exactly" — the phase's exit. The checkpoint commit staged *everything* (including untracked) so nothing that existed before Apply is untracked afterwards; the only untracked files the run can have introduced are its own creates. Nothing else is cleaned — a `git clean` would also take files the user made by hand after the checkpoint, which the §11 warning covers but which there is no reason to touch. |
| D2 | The snapshot checkpoint gains a **`manifest.json`** (`{ "files": [...], "missing": [...] }`) written at checkpoint time; restore copies `files` back and deletes `missing`. | Phase 3's `Checkpoint::Snapshot { missing }` existed only in memory. A restore after a restart needs the list of paths that did *not* exist at checkpoint time (a `create`) to know what to delete. Written by the same function that writes the snapshot, so they cannot disagree. |
| D3 | `runs` gains **`reverted_at TEXT NULL`** (migration `0007`). A changeset stays `applied` after a revert; the run says it was reverted. | §6's `runs.status` list has no `reverted` value and §11 wants the revert logged, not re-statused. Without a column the UI could not tell after a restart whether Revert was already used, and would offer it again — harmless to the tree, misleading to the user. Recorded as a §6 deviation in section 6. |
| D4 | Revert is offered on the card for any **terminal, non-`succeeded`-or-`succeeded`** run that has a checkpoint and has not been reverted — i.e. on `succeeded` runs (the applied changeset) and on `failed` runs whose checkpoint step passed. A run that failed *at* checkpoint has nothing to revert to and shows no button. | §8: "on any terminal state other than `succeeded`, offer a prominent Revert." §11 step 5 fails the run before writing when the checkpoint fails — nothing to undo. PLAN §11 step 12 clicks Revert after a *successful* apply, so `succeeded` runs offer it too. |
| D5 | One **confirmation dialog**, destructive styling, naming the checkpoint (short SHA or "snapshot") and stating that work done after the checkpoint will be lost. Confirm is the only path to `revert_run`. | §11: "warn clearly … require a confirmation click." Apply is one click (Phase 3 C10) precisely so this one can carry the weight. |
| D6 | **Process kill is a documented hook, not built.** `runner::revert` has the comment-marked insertion point where Phase 5's Exec kill goes, before the reset. | §11 "kill any process started by the run first" — no process can have been started by a run until Exec exists (Phase 5). Building a stub kill against a module that does not exist is over-building (§1). |
| D7 | **Runs tab ships now**, as a list: status word, started time, changeset summary, checkpoint, attempts used/limit, and a Revert / Reverted cell. No cost column (Phase 7), no live tracker (Phase 5). | §20 lists the tab; no phase owns it. Revert needs a home that does not depend on scrolling to a card in some conversation, and PLAN §11 step 12 reads more naturally from a run list. One command beyond §19, `list_runs(project_id)`, recorded in section 6. |
| D8 | Revert is refused (`invalid_state`) while a run is `running`, after a revert, or when the run has no checkpoint; refused (`run_in_progress`) while *another* run is active for the project. | Reverting under a live run is exactly the race §11's "kill first" exists to prevent. `ActiveRuns` already serialises runs per project; revert claims the same slot. |
| D9 | `cancel_run` stays in Phase 5. | Nothing in a Phase 3/4 run is long enough to cancel; the command exists for BUILD/START/TEST. |

---

## 2. Backend

### W1 — Schema and snapshot manifest · 0.5 h

`migrations/0007_runs_reverted.sql`: `ALTER TABLE runs ADD COLUMN reverted_at TEXT;` (D3). `store::runs::Run` gains `reverted_at: Option<String>`; `runs::mark_reverted(conn, id)`; `runs::list_for_project(conn, project_id) -> Vec<RunListItem { run, changeset_summary }>` (join on `changesets.summary`, newest first, capped at `MAX_LOG_ROWS`-style ceiling — add `MAX_RUN_ROWS: u32 = 200` to both constants modules).

`git/checkpoint.rs::snapshot_checkpoint` writes `manifest.json` beside the copied files (D2), serialised with `serde_json`. `Checkpoint::Snapshot` is unchanged.

### W2 — Revert · 1.5 h

`git/revert.rs`:

- `revert_to_commit(root, sha, created: &[String]) -> Result<(), RevertError>` — `Repository::open`, `find_object(sha)`, `reset(&obj, ResetType::Hard, None)`; then for each `created` path that resolves inside the root (reuse `changeset::paths::resolve`) and exists, `remove_file`. Never touches remotes, branches, or refs other than `HEAD` (§11). Any error surfaces with libgit2's message.
- `restore_snapshot(root, dir) -> Result<(), RevertError>` — reads `manifest.json`; for each `files` entry copies `dir/<path>` over `root/<path>` (creating parents); for each `missing` entry removes `root/<path>` if present. Paths re-validated through `changeset::paths::resolve` before any write (§22: never write outside the root, never trust a stored path blindly).
- `RevertError::{Git, Io { path, source }, Manifest(String), PathEscape(String)}`.

The `created` list for D1 comes from `store::changesets::list_edits` filtered to `op = create`.

### W3 — Runner and IPC · 1 h

`runner::revert_run(app, run_id) -> Result<Run, RunnerError>`:

1. Load run; refuse per D8. Load its project and changeset edits.
2. `active.try_claim(project_id)` or `run_in_progress`.
3. **Phase 5 insertion point** (D6): `// exec::kill_run_processes(run_id)` — comment only.
4. Git project → `revert_to_commit(root, checkpoint_sha, created)`; non-Git → `restore_snapshot(root, snapshot_dir(runs_dir, run_id))`. Non-Git with no snapshot dir → `RevertError::Manifest`, surfaced.
5. `runs::mark_reverted`; audit `info` "run reverted" with `runId`, `projectId`, `sha` (or `"snapshot"`); emit `run:state { runId, changesetId, state: "reverted" }`.
6. Release the slot in every path.

`ipc/changesets.rs`: `revert_run(id) -> Run` (§19) and `list_runs(project_id) -> Vec<RunListItem>` (D7). `RunnerError` gains `NoCheckpoint(i64)` (`invalid_state`) and `AlreadyReverted(i64)` (`invalid_state`); `IpcError` gains `Revert(#[from] RevertError)` with code `revert_failed`.

`get_changeset`'s `ChangesetView.run` already carries the latest run; with `reverted_at` on it the card needs no new field.

---

## 3. Frontend

### W4 — Card, confirm dialog, run store · 1.5 h

`src/lib/ipc.ts`: `Run.revertedAt: string | null`; `RunListItem`; `revertRun(id)`, `listRuns(projectId)`.

`components/runs/RevertDialog.tsx` (D5): shadcn `Dialog`; title "Revert to checkpoint?"; body names the target — `Git commit <short sha>` or `the file snapshot taken before this run` — and states: "Every change to the project since that checkpoint will be lost, including anything you edited by hand. This cannot be undone." Buttons: **Revert** (`variant="destructive"`), Cancel. Disabled with a spinner while the call is in flight; error text inline on failure.

`useRunStore`: `runs: RunListItem[]`, `loading`, `error`, `reverting: number | null`, `loadRuns(projectId)`, `revert(runId)`. Listens to `run:complete` and `run:state` (`state === "reverted"`) → reload the list for the active project and `useChangesetStore.load(changesetId)` so the card updates. `useChangesetStore.onRunState` ignores `"reverted"` for the stage indicator (it is not a stage).

`ChangesetCard` (D4): when `view.run` is terminal and `view.run.checkpointSha !== null || !project.isGit` and `revertedAt === null`, and the run did not fail at checkpoint (`run.status === "succeeded"` or the run has an `apply` step — the view exposes `run.checkpointPassed: boolean`, computed server-side from `run_steps`), show **Revert to checkpoint** (ghost, destructive text) beside View diff; opens `RevertDialog`. After revert: outcome line "Reverted to checkpoint `<short sha>`" / "Reverted from snapshot". A `succeeded` run whose changeset was reverted keeps the `Applied` badge — the badge is the changeset's status — and the outcome line says it was reverted.

`ChangesetView.run` becomes `run: RunSummary | null` where `RunSummary = Run & { checkpointPassed: boolean }` — one extra boolean, computed in `ipc/changesets.rs::load` from the steps.

### W5 — Runs tab · 0.75 h

`components/runs/RunsTab.tsx` replacing `SidePanel`'s empty state: rows newest first — `#id`, status `Badge` (word + colour: `succeeded` success, `failed` destructive, `running` accent, others default), started time, changeset summary (truncated), checkpoint (`abc1234` mono, or "snapshot"), `attempts 0/3`, and a Revert button (same D4 rule, same `RevertDialog`) or "Reverted <time>". Loading, empty ("No runs yet — apply a changeset and it appears here"), and error states with retry. Reloads when the active project changes and on `run:complete` / reverted.

### W6 — Docs · 0.25 h

`ARCHITECTURE.md`: `git/` row (revert now present), `components/runs/`, `useRunStore`, migration 0007, the `list_runs` addition. `PLAN.md` §7 Phase 4: mark delivered. This file's section 6.

---

## 4. Out of scope

Killing processes (Phase 5 — insertion point marked, D6). `cancel_run` (D9). Repair changesets belonging to a run, and reverting a run with more than one changeset (Phase 5 — `runs.changeset_id` is the only link today). Cost on the Runs tab (Phase 7). Any automatic revert, under any failure — §8 says never.

---

## 5. Verification

1. Checks: typecheck, lint, fmt, clippy, and `pnpm tauri build --no-bundle` (Cargo build changes — new module, no new crates).
2. **Git, dirty tree, apply then revert**: make an uncommitted edit to `a.txt`, ask for a change that patches `b.txt` and creates `c.txt`, Apply. Confirm `c.txt` exists and `b.txt` changed. Click Revert on the card → dialog names the commit → confirm. `git status` is clean *at the checkpoint commit* (your `a.txt` edit is inside that commit, as §11 step 2 says), `b.txt` is back to its pre-apply content, `c.txt` is gone, `git rev-parse HEAD` equals `runs.checkpoint_sha`, `runs.reverted_at` is set, the log has an `info` row with the SHA.
3. **Git, clean tree**: same, starting clean. No checkpoint commit was made (Phase 3 verified this); Revert resets to `HEAD` and deletes the created file; tree identical to before Apply — compare `git status` and `sha256sum` of touched files.
4. **Unborn HEAD**: `git init` a fresh folder with one file, register it, apply a change. Checkpoint is an initial commit; Revert restores it. `git log` shows exactly one commit.
5. **Non-Git**: register a folder and decline `git init`; apply a change that patches one file and creates another. `<data dir>/runs/<id>/snapshot/manifest.json` lists the patched file under `files` and the created one under `missing`. Revert → patched file restored byte for byte (`sha256sum`), created file gone.
6. **Refusals**: Revert twice → the second is refused with `invalid_state` and the button is gone after the first. A run that failed at checkpoint (make the repo unreadable, e.g. `chmod 000 .git/objects` temporarily) shows no Revert.
7. **Runs tab**: shows every run above with the right status word, checkpoint, and Reverted cell; Revert from the tab behaves identically to the card. Restart the app: the tab and the cards reload with `Reverted` intact.
8. **Hand-edits after the checkpoint are lost — and the dialog said so**: after Apply, hand-edit `d.txt`, Revert, confirm `d.txt`'s edit is gone. This is the §11 warning being true, not a bug.

---

## 6. Deviations and what was actually run

Recorded rather than silently absorbed, per `AGENTS.md` §2.

Declared in advance (sections 1–3) and implemented as written:

- `runs.reverted_at` column (D3) — beyond §6. Migration `0007` is a plain `ALTER TABLE ADD COLUMN`, gated by `user_version`; it is not idempotent on re-run, unlike the earlier `CREATE TABLE IF NOT EXISTS` migrations — noted in the file.
- `list_runs` command (D7) and `MAX_RUN_ROWS = 200` in both constants modules — beyond §19 / §14.
- `manifest.json` in the snapshot directory (D2) — §11 names the directory, not its contents. Written by `snapshot_checkpoint` itself, so Phase 3's snapshots made before this change have no manifest and `restore_snapshot` reports "could not be read" rather than guessing.
- Created files deleted after `reset --hard` (D1) — §11 names the reset only.

Found during implementation:

- **`RunListItem` carries `checkpoint_passed`** (an `EXISTS` subquery over `run_steps`), not only `ChangesetView.run` as section 3 W4 described, so the Runs tab applies exactly the D4 rule the card does without a second round trip per row. `canRevert(run, checkpointPassed)` in `useRunStore.ts` is the one shared definition.
- **`RunSummary` is `Run` flattened plus `checkpointPassed`** (`#[serde(flatten)]`), so the TypeScript type is `Run & { checkpointPassed }` and every existing reader of `view.run` kept working.
- **`RunnerError` gained `RunNotFound`, `RunActive`, `NoCheckpoint`, `AlreadyReverted`, `Platform`, `Revert`.** The first four all map to the codes the prompt named (`not_found` / `invalid_state`); `Revert` maps to `revert_failed`. The Runner logs the revert *before* returning the error or marking the row, so a failed revert is in the activity log too (§11 says log the revert; a failed one is at least as worth recording).
- **`revert_run` is synchronous** (the command blocks for the reset/copy) — a hard reset and a handful of file copies are fast, and the dialog needs the answer to close. If Phase 5 finds a reset slow on a large tree, it can move onto `spawn_blocking` like `apply_changeset` without an IPC change.
- **The Phase 5 kill hook is a comment** in `runner::do_revert`, exactly as D6 says — no stub module.
- **`RevertDialog` is mounted once per card and once in the Runs tab**, each with its own `run` target; the dialog is closed when `run` is null. The store's `reverting` id disables only the dialog for the run in flight.
- **Card copy after a revert**: the badge stays `Applied` (the changeset's status, unchanged by D3) and the outcome line says `Reverted to checkpoint <sha>` or `Reverted from the file snapshot.` — the run message from `run:complete` is superseded by the revert line so the card does not still read "Applied 3 files".

Verified this session (Ubuntu, no display, no API key):

- `pnpm typecheck`, `pnpm lint`, `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings` — all pass with zero warnings.
- `pnpm tauri build --no-bundle` — passed: `Finished release profile [optimized] target(s) in 49.47s`, binary at `src-tauri/target/release/devloop`, exit code 0.

Not exercised this session: every step of section 5 that needs the app running — dirty/clean/unborn-HEAD/non-Git revert, the double-revert refusal, the Runs tab, restart persistence, and the hand-edit-lost case. There was no display and no API key here. `git/revert.rs` and `runner::revert_run` are straight-line code checked by clippy; every path in them goes through `changeset::paths::resolve` before a delete or write. The section 5 walkthrough is for the user to run against a real key; steps 2–5 and 8 are the ones that prove the phase's exit.
