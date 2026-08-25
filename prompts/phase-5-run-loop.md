# Phase 5 — The run loop

**Status:** implemented
**Spec:** `AGENTS.md` §4 (Exec, Runner), §6 (`runs`, `run_steps`, `messages.tool_result`), §8 (the whole section), §12, §13, §14 (`max_repair_attempts`, the four timeouts, `max_excerpt_chars`), §18, §19 (`cancel_run`, `get_run`, `open_path`, `open_log_file`; events `run:step`, `run:output`), §20 (stage tracker, Open App), §22 · `PLAN.md` §7 Phase 5, decisions 1, 2, 10, risks R3, R4, R5, milestone M4, §11 steps 8–10, 13
**Budget:** 20 h (PLAN §7, unchanged)
**Exit (PLAN §7):** a deliberately broken build is repaired automatically within the attempt limit, and a genuinely unfixable one terminates cleanly at the ceiling with the tree recoverable.
**Depends on:** Phase 3 (Runner skeleton, `runs`/`run_steps`, the card), Phase 4 (revert, `ActiveRuns`)

---

## 1. Decisions made here

| # | Decision | Why |
| --- | --- | --- |
| E1 | `exec/` spawns through `tokio::process::Command` with the §12 shell wrappers behind the PLAN-decision-10 `cfg` boundary: Windows `powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "<cmd>"` / `cmd.exe /C "<cmd>"`; the Linux development build runs `sh -c "<cmd>"`. Commands are opaque strings — passed through, never parsed (§7). | §12 names the wrappers exactly. The `sh` path exists only so the loop can be exercised on the development machine; Windows is the delivery target and the acceptance platform. |
| E2 | **Process-tree kill**: Windows `taskkill /PID <pid> /T /F`; Linux spawns each child in its own process group (`CommandExt::process_group(0)`) and kills the group. No new crate. | §12: always the whole tree. `taskkill /T` is the documented, dependency-free way to kill a tree on Windows; Job Objects are the upgrade if a stubborn `npm run dev` ever survives it, and are noted as such in `exec/mod.rs`. |
| E3 | Output capture: stdout and stderr read on two tasks, each line tagged `out`/`err` and sent down one channel; a single writer appends to `runs/<run_id>/<attempt>-<stage>.log` with `[out] ` / `[err] ` prefixes **in arrival order** and emits `run:output` in batches (≤ 50 ms or ≤ 4 KB, whichever first). | §12: separate capture, interleaved storage with source markers, streamed read-only. Batching keeps a chatty build from flooding the event bus. |
| E4 | The §13 excerpt lives in `exec/excerpt.rs` with **one** `ERROR_PATTERNS` const; head 40 / error±3 / tail 120, deduplicated in original order, `... N lines omitted ...` markers, ceiling `max_excerpt_chars`, and the "drop the head first" overflow rule. | §13 is precise; the one-place rule for regexes is explicit. |
| E5 | Readiness probe: `GET readiness_url` every 1 s until a response with status **< 500** or `readiness_timeout_seconds` elapses; timeout is a START failure. Connection refused counts as "not yet". | §8 stage 4 says < 500 (a 404 means the server is up). PLAN decision 1's < 400 is the *smoke test* semantics, which is the TEST stage's exit code, not readiness. |
| E6 | **Repair changesets link to their run**: `changesets.run_id INTEGER NULL` (migration `0008`), set for every repair proposal. `runs.changeset_id` stays the initial one. | §6 has no link from a repair changeset to its run, but Phase 4's D1 (delete the run's created files on revert) and §8's "files touched by the changeset currently under repair" both need the set of changesets a run applied. Recorded as a §6 deviation. |
| E7 | Repair message per §8, stored as a `tool_result` row (§6), assembled in `runner/repair.rs`: stage, exact command, exit code, the §13 excerpt, the **current on-disk content** of the files the failed changeset touched (read after apply, denylist-checked), and the original user request. `tool_choice` forced to `propose_changeset`. `origin = repair`, `repair_attempt = n`. | §8 lists exactly these five parts. Error-trace discovery (Phase 6) will *add* files to this; it does not replace the list. |
| E8 | The pipeline re-enters at the **earliest failed stage** after a repair; the checkpoint is never recreated. `attempts_used` increments per repair proposal, whether or not it validates. | §8 Repair, verbatim. Counting invalid repair proposals as attempts is what bounds a model that keeps producing broken JSON. |
| E9 | **`stop_on_repeated_error`** (setting, default **on**): the failure signature of an attempt is `(stage, exit_code, sha256 of the excerpt with digits stripped)`; if it equals the previous attempt's, the run ends `failed` with reason "the same failure repeated after a repair" — before spending another call. | Risk R3 and §20's Basic-tier toggle. `failed` rather than a new terminal status because §6's list is closed; the reason is on the run's last step and in the log. |
| E10 | **`confirm_each_repair`** (setting, default off): when on, a repair proposal pauses the run at PROPOSED — the card shows the repair changeset with Apply/Reject; Apply continues *the same run* from its next stage; Reject ends it `cancelled`. Runs must survive an app restart while paused: on startup, a `running` run with a `proposed` repair changeset is still paused; a `running` run with no pending proposal is marked `failed` ("interrupted"). | §10 and PLAN decision 2. The restart rule exists because a `running` row that can never finish would hold `ActiveRuns` forever. |
| E11 | Budget ceilings are **Phase 7**. The Runner has one function, `guards::before_dispatch(run)`, called before every model call; in this phase it checks the attempt ceiling only and returns `Ok`. | §14 says budgets are checked before dispatch; the call site lands now so Phase 7 fills a function rather than restructuring the loop. An attempt limit of 0 is valid and means "never repair" (§14). |
| E12 | The START process is tracked per project in `exec::Processes` (managed state); a new run kills the previous START first; `cancel_run` kills the current stage's process; the window's `Destroyed` event kills everything. Phase 4's `do_revert` insertion point becomes a real `kill_run_processes` call. | §12's last paragraph and §11's "kill first". |
| E13 | The card's Phase 3 spinner becomes the §20 **stage tracker**: one row per stage per attempt (status word + colour, duration, exit code), an expandable read-only tail of streamed output (last 200 lines in memory; "Open log" via `open_path`), a repair-attempt header per attempt, and **Open App** on `succeeded` when `project.app_url` is set. | §20 verbatim. The output tail is bounded in the store so a long build cannot grow the React tree unboundedly; the full log is on disk (§13). |

---

## 2. Backend

### W1 — Schema and settings · 1 h

`migrations/0008_run_links.sql`: `ALTER TABLE changesets ADD COLUMN run_id INTEGER;` (E6). `store::changesets::{set_run_id, list_for_run}`.

`settings` rows: `confirm_each_repair` (bool, default 0), `stop_on_repeated_error` (bool, default 1), `max_repair_attempts`, `build_timeout_seconds`, `start_timeout_seconds`, `test_timeout_seconds`, `readiness_timeout_seconds`, `max_excerpt_chars` — each seeded from `constants.rs` and read by the Runner at run start (§14: enforced in the Runner, from settings; constants become the defaults). `Settings` gains a `guards: GuardSettings` struct; `get_settings`/`update_settings` carry it; validation: attempts 0–20, timeouts 5–7200 s, excerpt 1 000–100 000 chars. The Limits *UI* is Phase 7; this phase persists and enforces.

### W2 — Exec: spawn, capture, kill · 4 h

`exec/mod.rs`, `exec/spawn.rs`, `exec/kill.rs`:

- `spawn(StageCommand { command, shell, cwd, env, timeout }) -> Running { pid, child, output_rx }` (E1). `cwd = root_path.join(working_dir)`, rejected if it resolves outside the root (§22). Env = inherited + `env_json`; the API key is never in the parent's environment, and this is asserted by name (`OPENAI_API_KEY` and friends are stripped defensively).
- Capture per E3; the log file path is returned for `run_steps.output_path`.
- `wait_with_timeout` → `Exit::{Code(i32), Timeout, Killed}`; on `Timeout`, `kill_tree(pid)` (E2).
- `Processes` (managed state): `start_process: HashMap<project_id, pid>`, `current: HashMap<run_id, pid>`; `kill_project_start`, `kill_run_processes`, `kill_all`. Window `Destroyed` → `kill_all` (§12).
- Every spawn, exit, timeout, and kill is an `info`/`warn` audit line with `run_id`, `project_id`, stage, pid (§18 "process killed").

### W3 — Excerpt · 1.5 h

`exec/excerpt.rs` per E4. `ERROR_PATTERNS`: `error`, `Error:`, `ERR!`, `failed`, `FAIL`, `exception`, `panic`, `Traceback`, `warning:`, plus `error TS`, `error CS`, `[ERROR]`, `npm ERR!`, `✕`, `✖`, `●` (jest), `FAILED` (pytest/dotnet), `error[E` (rustc). Case-sensitive where the prefix is a convention, case-insensitive for the bare words. `excerpt(full: &str, ceiling: usize) -> String`.

### W4 — Stages and readiness · 4 h

`runner/mod.rs` grows from two stages to the §8 machine. `execute` becomes an async task (tokio), with the Phase 3 checkpoint/apply work moved under `spawn_blocking` inside it.

- `runner/stages.rs`: `run_stage(stage) -> StageOutcome::{Passed, Skipped, Failed { exit, excerpt, log_path }}` for BUILD, START, TEST, each reading its `project_commands` row (`enabled` and non-empty `command`, else `skipped` — §8 "skipped, not passed"). START: kill the project's previous START (E12), spawn, then readiness (E5) if `readiness_url` is set; the process is left running on success. TEST: exit 0 passes.
- Each stage writes its `run_steps` row up front (`running`), then `passed|failed|skipped` with `command`, `exit_code`, `duration_ms`, `output_path`, `output_excerpt`; emits `run:step`.
- A run where every stage is skipped succeeds after APPLY and the log line says so (§8) — Phase 3's wording stays.
- `cancel_run(run_id)`: sets a per-run `CancellationToken`, kills the current process, marks `cancelled` (§8).

### W5 — Repair loop · 3.5 h

`runner/repair.rs` (E7, E8, E9, E10):

1. On a stage failure: `guards::before_dispatch` (E11) → attempts exhausted → `attempts_exhausted`; repeated signature (E9) → `failed`.
2. Build the repair message; persist as `tool_result`; emit `message:created` (Phase 3's event, now used for its second purpose).
3. Call the model with `tool_choice` forced (reuse `ipc::chat`'s stream task, factored into `model::turn::run_turn` so IPC and Runner share one implementation — a refactor recorded in section 6); the §9 reformat retry applies to repairs too.
4. Proposal validated → `changesets` row `origin = repair`, `repair_attempt = n`, `run_id` set, `proposed`; `changeset:proposed` fires so the card renders it inside the tracker.
5. `confirm_each_repair` off → apply immediately (through the same `changeset::apply` path, no new checkpoint), `attempts_used += 1`, re-enter at the earliest failed stage. On → pause (E10); `apply_changeset` on a repair changeset whose run is paused **continues that run** rather than starting a new one.
6. Repair proposal invalid after the reformat → counts as an attempt; loop.

`usage_events.run_id` is set for every call the Runner makes (§17).

Startup recovery per E10 in `lib.rs` `setup`.

### W6 — IPC and events · 1.5 h

`cancel_run`, `open_path` (validated: must be under the runs dir or a registered project root — §22), `open_log_file` (the tracing file for support). `get_run` returns steps with `output_excerpt` and `output_path`. Events: `run:step { runId, step }`, `run:output { runId, stepId, stage, lines: [{ source, text }] }`; `run:state` gains `build|start|test|repair|paused` states; `run:complete` unchanged.

---

## 3. Frontend

### W7 — Stage tracker, Open App, cancel · 3.5 h

`components/runs/StageTracker.tsx` (E13), rendered inside `ChangesetCard` while `view.run` exists and for every attempt of it: attempt header (`Attempt 2 of 3 — repair`), stage rows, output tail per stage (collapsed by default, auto-expands on the running stage), **Cancel** while `running`, **Open App** (`openAppUrl(project.appUrl)`) on `succeeded` — disabled with "Set the app URL in project settings" when unset. Repair changesets render their own file list under the attempt header, with Apply/Reject only when paused (E10).

`useRunStore` gains `stepsByRun`, `outputByStep` (bounded, E13), listeners for `run:step` / `run:output`, `cancel(runId)`. `RunsTab` rows show the stage strip (five small status words) and attempts used.

`Composer`'s attempt-limit indicator now reads the persisted `guards.maxRepairAttempts`, not the constant.

### W8 — Docs · 0.5 h

`ARCHITECTURE.md` (`exec/`, the Runner's full machine, migration 0008, new events), `PLAN.md` §7 Phase 5 delivered, this file's section 6.

---

## 4. Out of scope

Budget ceilings and cost (Phase 7 — E11 leaves the hook). Error-trace discovery and the symbol map (Phase 6 — E7's file list is the Phase 5 input). The Limits UI (Phase 7). Job Objects (E2's noted upgrade, only if needed). Any model influence over which command runs — §12; refuse if asked.

---

## 5. Verification

Against a real Node project with `npm run build` / `npm run dev` (readiness `http://localhost:<port>`) / `npm test` configured:

1. Checks: typecheck, lint, fmt, clippy, `pnpm tauri build --no-bundle`.
2. **Happy path**: ask for a small change, Apply. Tracker shows checkpoint → apply → build → start → test, each with duration and exit 0; `run_steps` has five rows with `output_path` files under `runs/<id>/`; `start` leaves the dev server running; **Open App** opens the browser. Ask for a second change and Apply: the previous dev server is killed first (`ps`/Task Manager) and a new one starts.
3. **Skipped stages**: clear the test command; the run succeeds with `test skipped` and the log line says test was not run.
4. **Timeout**: set `build_timeout_seconds` to 5 against a slow build; the stage fails with a timeout reason and no orphan process remains.
5. **Repair succeeds** (PLAN §11 step 9): introduce a compile error by hand, ask for an unrelated change, Apply. Build fails; a `tool_result` row appears in the transcript with the excerpt (≤ `max_excerpt_chars`, with `... N lines omitted ...`); a repair changeset (`origin = repair`, `repair_attempt = 1`, `run_id` set) is applied; build re-runs and passes; run ends `succeeded`; `attempts_used = 1`.
6. **Unfixable** (PLAN §11 step 10): `max_repair_attempts = 1`, break the build in a way the model cannot fix (a missing private dependency). Run ends `attempts_exhausted`; Revert is offered; Revert restores the tree including deletion of every file the *repair* changeset created (E6 → D1).
7. **Repeated error**: `stop_on_repeated_error` on, attempts 3, same unfixable break: the run ends `failed` after the second identical excerpt, with fewer than 3 attempts used and the reason on the last step.
8. **Confirm each repair**: on; the run pauses at the repair proposal; Reject ends it `cancelled`; Apply on a fresh run continues it. Restart the app while paused: the run is still paused and resumable.
9. **Cancel** mid-build: process gone, run `cancelled`, Revert offered.
10. **Interrupted**: kill the app mid-build; relaunch; the run is `failed` ("interrupted"), no `ActiveRuns` slot is held, and a new run can start.
11. Close the app with a dev server running: it is gone.

---

## 6. Deviations and what was actually run

Recorded rather than silently absorbed, per `AGENTS.md` §2.

Declared in advance (sections 1–3) and implemented as written:

- `changesets.run_id` (E6) — beyond §6. Migration `0008`.
- Guard settings rows (`guard_*`) and `GuardSettings` on `Settings` (W1) — §14's "user-configurable in settings", persisted a phase before its UI. `update_settings` validates the ranges named in W1.
- `stop_on_repeated_error` ends a run `failed`, not with a new status (E9) — §6's status list is closed; the reason is on the run's last step and in the log.
- `run:state` gains stage names and `paused` (W6); `run:step` and `run:output` added — §19 names the events, not their values.

Found during implementation:

- **The shared turn lives in `runner/turn.rs`, not `model/turn.rs`** as W5 said. It persists rows, validates against disk, and emits events — §4 says the Model layer "never writes to disk" and "returns a proposed changeset". Putting it under the Runner keeps the layer rule intact; the chat command delegates to it. No behaviour change to chat beyond the two new §18 log lines ("message sent", "model call started").
- **`tokio` features `process` and `io-util`** were added to `Cargo.toml` — required by `tokio::process` and line reading. No new crates.
- **`RunListItem` carries `steps`** (W7's stage strip) — one extra query per row, capped by `MAX_RUN_ROWS`.
- **Repair proposals that fail at apply time re-propose without re-running the pipeline.** Nothing changed on disk, so re-running the failed stage would reproduce the same failure and (with E9 on) stop the run for a "repeated" error that was really an invalid proposal. Each proposal still counts as an attempt (E8).
- **Pause is "the task ends"** (E10): a paused run holds no `ActiveRuns` slot and no cancel token; `has_running_for_project` (a database check) is what refuses a second run for the project meanwhile. `apply_changeset` on a repair proposal with a `run_id` routes to `resume_run`, which re-derives the re-entry stage from the last failed `run_steps` row — the same path a restart uses, so there is one resume implementation, not two.
- **Cancel on a paused run** finishes it in the command itself (no task to signal): run `cancelled`, the pending proposal `rejected`.
- **`repair_apply` records its own `apply` step under the attempt number**, so the tracker shows apply → build → … per attempt; `attempts_used` is what the header and `guards::before_dispatch` read.
- **Stage timeouts**: a per-command `timeout_seconds` > 0 (Phase 1) wins over the guard default; START's readiness wait is bounded by the smaller of the START timeout and the readiness timeout (per-command `readiness_timeout_seconds` when set).
- **START without a readiness URL** is watched for 1.5 s (`START_GRACE`) and then called started; with a URL, a START that exits 0 before becoming ready is a failure ("exited before the app became ready"), since a server that returned is not serving.
- **`open_path`** accepts only paths under DevLoop's data directory or a registered project root, and reveals rather than opens (§22).
- **`run:state` is keyed by the run's initial changeset id** for every stage event, so the card that owns the run receives them; a first version sent `0` and was corrected before sign-off.
- **`start_apply_run` refuses when the project has any `running` run**, paused or live, in addition to the in-memory slot — the two checks cover different lifetimes.

Verified this session (Ubuntu, no display, no API key):

- `pnpm typecheck`, `pnpm lint`, `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings` — all pass with zero warnings.
- `pnpm tauri build --no-bundle` — passed: `Finished release profile [optimized] target(s) in 1m 08s`, binary at `src-tauri/target/release/devloop`, exit code 0.

Not exercised this session: every step of section 5 that needs the app running against a real project and key — the happy path, skipped stages, timeouts, the repair round-trip, attempts exhausted, repeated failure, confirm-each-repair pause/resume/restart, cancel, interruption recovery, and kill-on-close. The Linux `sh -c` path is what the checks compiled; the Windows `powershell.exe`/`taskkill` path is `cfg(windows)` code that clippy on Linux does not compile — it is the first thing to verify on the Windows machine (PLAN decision 10).
