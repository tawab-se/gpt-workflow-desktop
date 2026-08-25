# Phase 3 — Changesets, diff, and the Apply gate

**Status:** implemented
**Spec:** `AGENTS.md` §4 (Changeset, Git, Runner layers), §6 (`changesets`, `edits`, `runs`, `run_steps`), §8 (CHECKPOINT and APPLY stages only), §9, §10, §11 (checkpoint creation only), §16, §17, §19, §20, §22 · `PLAN.md` §7 Phase 3, decisions 3 and 15, risk R1, milestone M3
**Budget:** 11 h (Phase 3's allocation after 3 h moved to Phase 2's diff viewer) **+ 2.5 h pulled forward from Phase 4** for checkpoint creation (C3 below). Phase 4 drops to 5.5 h. Totals unchanged.
**Exit (PLAN §7):** model proposes a multi-file change; diff is correct; Reject leaves the tree byte-identical; Apply writes exactly what was shown. Plus, from C3: a Git checkpoint commit exists before the first byte is written.
**Depends on:** Phase 2 (done), app shell (done)

---

## 1. Decisions made here

| # | Decision | Why |
| --- | --- | --- |
| C1 | The changeset is returned through **Chat Completions tool calling** — one tool, `propose_changeset`, whose `parameters` is the §9 JSON schema. Prose streams as content deltas; tool-call argument deltas are accumulated silently and parsed **once the stream completes**, then re-validated with `serde`. | §16: "the changeset is parsed from the completed structured output, not from the stream", and prose must still stream. `response_format: json_schema` would force the whole reply into JSON and kill the streamed prose. Tool calling is implemented by every OpenAI-compatible endpoint Phase 2 targets (OpenRouter, Azure, Ollama, LM Studio, vLLM). `tool_choice: "auto"` — the model chooses prose-only or prose + changeset. |
| C2 | The tool carries `strict: true`. | §9: "validated with a JSON schema at the provider level where the provider supports it". OpenAI enforces it; compatible servers ignore the field. Local `serde` re-validation is unconditional either way, so nothing depends on it. If a target endpoint ever rejects the field with a 400, the error surfaces verbatim (§16) and dropping the flag is a one-line change. |
| C3 | **Checkpoint creation is pulled forward from Phase 4**: Git commit (or `HEAD` when clean, initial commit when unborn) for Git projects, file snapshot for non-Git. Revert, process kill, and the confirmation flow stay in Phase 4. | §8 stage 1 and §26 rule 3: "never write to disk without a recoverable checkpoint" — called non-negotiable. Phase 3's exit requires Apply to write. Shipping a write path with no checkpoint, even for one phase, would violate the invariant that PLAN §11 step 7 demonstrates. `git2` is already a dependency; the commit path is ~2 h, the snapshot ~0.5 h. |
| C4 | `apply_changeset` creates a `runs` row and drives a **two-stage Runner** — CHECKPOINT → APPLY — then ends `succeeded`. `run_steps` rows for `build`, `start`, `test` are written as `skipped` with the reason "command execution is not available in this build" and the log says plainly that nothing was built or tested. | §19: `apply_changeset` "creates and starts a run". §4: "the Runner is the only module that calls Exec and Changeset in sequence". §8: "a run where every stage is skipped succeeds after apply, and the log must say so plainly". Phase 5 extends this state machine rather than replacing it, and Phase 4's revert has a `checkpoint_sha` to target from day one. |
| C5 | Assistant turns that carried a tool call are **flattened to text** when replayed as history: the prose, then one line — `[Proposed changeset #<id> (<status>): <summary> — <n> files: a, b, c]`. Tool-call/tool-result message pairs are never replayed. | Chat Completions requires every historical `tool_calls` message to be followed by a matching `tool` message, and rejects the request otherwise. Replaying the pair would force DevLoop to store and resend raw tool-call ids for every provider. The flattened line tells the model what it proposed and what happened to it, which is all the next turn needs. |
| C6 | The §9 **one reformat attempt** runs inside the same `send_message` task, as a second provider call with `tool_choice` forced to `propose_changeset`. The validation failures are stored as a `tool_result` message; the reformat's reply is a **second assistant message**. A new event, `message:created`, announces server-created rows. | §9: "send the specific validation failures back to the model for one reformat attempt" — and the transcript must read truthfully (§6's reason for `tool_result`). The UI cannot receive deltas for a row it does not know exists; `message:created` is the smallest addition, and Phase 5's repair loop needs exactly the same thing. Recorded as a §19 deviation in section 6. |
| C7 | The §9 format guidance lives in **`model/prompts/changeset.md`**, inserted at §16's third position (after project instructions, before context). `base.md` loses its Phase 2 "not enabled yet" paragraph. | §16 orders the "changeset JSON schema and format guidance" as its own piece *after* project instructions, so it cannot live inside `base.md`. Two named prompt files in one directory is not scattering; prompt text inline in Rust would be. |
| C8 | `edits.validation_status` gains **`file_exists`** (for `create` on an existing path) and **`empty`** is refused at the changeset level (zero edits → invalid). Paths with a `.git` component are `path_escape`. | §9 names the `create`-on-existing failure but §6's status list has no value for it; the alternatives are lying (`file_missing`) or silently dropping the edit. Writing inside `.git/` corrupts the repository the checkpoint depends on. Both recorded in section 6. |
| C9 | Per-file **line counts are computed live** (Rust `similar`, `TextDiff::from_lines`) by both `get_changeset` and `get_changeset_diff`; nothing is cached in `edits`. The frontend renders the diff itself from `oldText`/`newText` (W7 contract). | §10: "the diff shown to the user must be generated from the validated changeset against the current working tree" — a stored count could go stale if the user edits a file between proposal and review. §6 has no column for it and does not need one. |
| C10 | **Apply is one click** — no confirmation dialog. The card states, before the click, that a checkpoint commit will be created first. | §10 requires an explicit click, not two. A confirmation on Apply would dilute the one on Revert (Phase 4), which *is* destructive. The checkpoint note is there because Apply commits the user's dirty tree, and that should not be a surprise. |
| C11 | All-or-nothing write: every final file body is computed in memory **before** the first write; if an I/O error still interrupts the sequence, already-written files are restored from the in-memory pre-images (best effort) and the run fails. The checkpoint remains the authoritative recovery — Phase 4's revert. | §9: "if any edit is invalid, do not apply any part". Validation before writing covers the model's failures; the pre-image rollback covers the disk's, at ~20 lines, without borrowing revert from Phase 4. |

---

## 2. Backend

### W1 — Schema · 0.5 h

`migrations/0005_changesets.sql`: `changesets` and `edits` per §6, exactly — `status` CHECK in `proposed|applied|rejected|superseded|invalid`, `origin` CHECK in `user_request|repair`, `op` CHECK in `create|replace|patch|delete`, `validation_status` CHECK in `valid|ambiguous_match|no_match|path_escape|file_missing|file_exists` (C8). `edits.content` and `blocks_json` nullable. Index `changesets(conversation_id)`, `edits(changeset_id, order_index)`.

`migrations/0006_runs.sql`: `runs` and `run_steps` per §6 — both tables now, so Phase 5 never ALTERs. `runs.status` CHECK per §6; `run_steps.stage` and `.status` CHECKs per §6. `runs.cost_usd_total REAL NOT NULL DEFAULT 0`, `attempts_limit` seeded from `MAX_REPAIR_ATTEMPTS` at run creation (a later settings tier may override).

`store/changesets.rs` (`create` in one transaction with its edits via `Db::with_mut`, `get`, `list_edits`, `set_status`, `supersede_proposed(conversation_id)`, `set_applied_at`), `store/runs.rs` (`create`, `set_status`, `set_checkpoint`, `add_step`, `finish_step`, `get`). `messages::set_changeset_id`.

### W2 — Changeset module · 3 h

`changeset/mod.rs` — the §4 layer: parse, validate against disk, diff, apply. Never called by Model; called by IPC (validate/diff) and Runner (apply).

- `schema.rs` — `Changeset { summary, edits: Vec<Edit> }`, `Edit` as a `#[serde(tag = "op")]` enum matching §9's shape, `#[serde(deny_unknown_fields)]`. `pub fn json_schema() -> serde_json::Value` — the §9 schema handed to the provider (C1), written once here, not in `model/`. `parse(json: &str) -> Result<Changeset, ChangesetError>`.
- `paths.rs` — `resolve(root, path) -> Result<PathBuf, PathEscape>`: reject empty, absolute, any `..` component, any `.git` component (C8); normalise `\` to `/`; canonicalise the deepest **existing** ancestor and require it to start with the canonicalised `root` (so a symlinked directory inside the project that points outside is caught — §22 "follow symlinks out of the project root"). The final path is `canonical_ancestor.join(remaining)`.
- `validate.rs` — `validate(root, &Changeset) -> Validation { edits: Vec<EditOutcome>, all_valid: bool }`. Per §9: `create` → `file_exists` if present; `replace|patch|delete` → `file_missing` if absent; `patch` → each block's `search` counted in the **running** text (blocks applied in order, each against the previous result), `no_match` on zero, `ambiguous_match` on ≥ 2. Empty `edits` → the whole changeset invalid (C8). The outcome carries the computed `new_text` for valid edits so `diff` and `apply` never recompute a patch differently from what was validated. Human-readable reasons per failure (`"src/x.ts: patch block 2 matched 3 times"`) — these go back to the model and to the UI verbatim.
- `diff.rs` — `file_diffs(root, &Validation) -> Vec<FileDiff>` using `similar::TextDiff::from_lines` for `additions`/`deletions`; `language` from the extension mapped onto the pinned Shiki set (`DIFF_HIGHLIGHT_LANGS`), else `"text"`. `oldText` is the current on-disk content (empty for `create`), `newText` the validated result (empty for `delete`).
- `apply.rs` — `apply(root, &Validation) -> Result<Applied, ApplyError>` per C11: refuses unless `all_valid`; computes all writes first; then per edit: `create`/`replace`/`patch` write via temp file + rename in the same directory, creating parent directories for `create`; `delete` removes the file. On error, restore written files from pre-images, then return the error naming the file.

New dependency: `similar`.

### W3 — Model layer · 3 h

- `model/prompts/changeset.md` (C7): the §9 guidance, verbatim in spirit — prefer `patch`; `replace` only for files under ~100 lines or mostly rewritten; whole-file rewrites of large files are the primary way this product wastes the user's money; `search` must be copied exactly and be unique in the file; paths are project-relative with `/`; one `summary` line; do not describe a change in prose that is not also in the changeset. `base.md` rewritten: role, respond in prose *and* call `propose_changeset` when the user asks for a change, be brief.
- `prompt::system_prompt` gains the guidance at §16's third position. `ChatRequest` gains `tools: Vec<ToolSpec>` and `tool_choice: ToolChoice { Auto, Required(name) }`; `prompt::changeset_tool()` builds the spec from `changeset::schema::json_schema()` with `strict: true` (C2).
- `openai.rs`: `build_request_body` serialises `tools` and `tool_choice`. `consume_stream` accumulates `choices[0].delta.tool_calls[*].function.arguments` by index into a `Vec<ToolCallAccumulator>` alongside the content deltas; `finish_reason` is read but not relied on. `stream_chat` returns `Completion { usage, tool_calls: Vec<ToolCall { name, arguments }> }` instead of bare `Usage`. Content deltas still go to the `Sink`; tool-call deltas never do.
- `prompt::history_from_messages` flattens per C5: for an assistant row with `changeset_id`, append the one-line summary (the store passes a `HashMap<changeset_id, ChangesetSummary>` so Model never touches the database). `tool_result` rows are forwarded as `user` turns, as today.

### W4 — Git checkpoint · 2 h (Phase 4 work, pulled forward — C3)

`git/mod.rs` with `checkpoint.rs`: `create_checkpoint(project, run_id, touched: &[PathBuf], runs_dir) -> Result<Checkpoint, CheckpointError>` where `Checkpoint::{Git { sha }, Snapshot { dir }}`.

Git path (§11 steps 2–4): open with `git2::Repository::open`; if statuses (including untracked, excluding ignored) are empty → `HEAD` sha; else `index.add_all(["*"])`, write tree, commit with message `devloop: checkpoint before run <run_id>` on the current branch; unborn HEAD → the same commit with no parent. Signature: `DevLoop <devloop@local>`, falling back to it when `repo.signature()` has no user config. Never touches remotes, branches, or refs other than `HEAD` (§11).

Snapshot path (§11 step 1): copy each touched file that exists into `<runs_dir>/<run_id>/snapshot/<relative path>`; record which touched paths did not exist (a `create`), so Phase 4's restore knows to delete them. `platform::runs_dir` already exists.

Any failure → `CheckpointError` with the libgit2 message, and the Runner fails the run **before** any write (§11 step 5).

### W5 — Runner and IPC · 1.5 h

`runner/mod.rs` — `start_apply_run(app, db, changeset_id) -> Result<i64, RunnerError>`: creates the `runs` row (`running`), emits `run:state`; CHECKPOINT step → W4 → `runs.checkpoint_sha` (null for snapshot); re-validates the changeset against disk (§9 "again immediately before writing"); APPLY step → W2 `apply`; marks `build`/`start`/`test` steps `skipped` (C4); sets changeset `applied` + `applied_at`, run `succeeded`; emits `run:complete`. On checkpoint failure → run `failed`, changeset stays `proposed`, nothing written. On re-validation failure → run `failed`, changeset `invalid`, nothing written. On write failure → C11 rollback, run `failed`, changeset `invalid`. Every transition is an `info`/`error` audit log line with `run_id` and `project_id`; the success line names the file count and states that build, start, and test did not run.

Runs are sequential per project: a second `apply_changeset` while one is `running` is refused with code `run_in_progress`. Held in a `Mutex<HashSet<i64>>` in managed state alongside `InflightMessages`.

`ipc/changesets.rs` (§19): `get_changeset(id) -> ChangesetView { changeset, files: [{ path, op, additions, deletions, validationStatus }] }` (C9, validates live); `get_changeset_diff(id) -> ChangesetDiff` (W7's contract, mirrored in Rust now); `reject_changeset(id)` — `proposed` → `rejected`, anything else is `invalid_state`; `apply_changeset(id)` — `proposed` only, calls the Runner, returns the run id. `get_run(id)` (§19; Phase 5 grows it) returns the row and its steps.

`ipc/chat.rs` `run_stream` becomes the §9 flow: on completion, if a `propose_changeset` call exists → `changeset::parse` → `validate` → on success `store::changesets::create` (status `proposed`, `origin = user_request`, `repair_attempt = 0`), `supersede_proposed` for the conversation first (§10), `messages.changeset_id` set, emit `changeset:proposed { changesetId, messageId, summary, fileCount }`. On failure → row with status `invalid`, then C6: `tool_result` row with the reasons, `message:created`, second assistant row, `message:created`, second call with `tool_choice` forced; success → `proposed`, failure → second `invalid` row and `changeset:invalid { changesetId, messageId, reasons }`. Both calls write `usage_events` (§17). Cancellation during the reformat behaves exactly as during the first call.

Events added: `changeset:proposed`, `changeset:invalid`, `run:state { runId, changesetId, state }`, `run:complete { runId, status, message }`, and `message:created { message }` (C6).

Error codes added: `invalid_state`, `run_in_progress`, `checkpoint_failed`, `apply_failed`, `changeset_invalid`.

---

## 3. Frontend

### W6 — Changeset card, store, Apply/Reject · 3 h

`src/lib/ipc.ts`: `Changeset`, `ChangesetStatus`, `ChangesetFile`, `ChangesetView`, `Run`, `RunStep` types; `getChangeset`, `getChangesetDiff`, `rejectChangeset`, `applyChangeset`, `getRun`; listeners `onChangesetProposed`, `onChangesetInvalid`, `onRunState`, `onRunComplete`, `onMessageCreated`.

`useChangesetStore`: `views: Record<changesetId, ChangesetView>`, `activeDiffId`, `diff: ChangesetDiff | null`, `runByChangeset: Record<changesetId, Run>`, `load(id)`, `viewDiff(id)` (loads the diff, sets `activeDiffId`, calls `useLayoutStore.setPanelTab("diff")` and opens the panel), `apply(id)`, `reject(id)`. Listeners registered once at module load, as in `useChatStore`. `changeset:proposed` loads the view and makes it the active diff; `run:complete` reloads the view and the diff; `changeset:invalid` loads the view so the card can show the reasons.

`useChatStore`: `message:created` appends the row if it belongs to the active conversation; `message:complete` re-reads that one message via a new lightweight `getMessage(id)` command so `changesetId` lands on the row without refetching the transcript. (`get_message` is a one-line store read — recorded in section 6 as the one command beyond §19.)

`components/chat/ChangesetCard.tsx`, rendered by `MessageBubble` under any assistant message with a `changesetId` (§20 "a proposed changeset renders as a card inside the transcript"):

- Header: summary; status badge (`Proposed` accent, `Applied` success, `Rejected`/`Superseded` muted, `Invalid` destructive) — text and colour, never colour alone.
- File list: the same `A/M/D` letter badge and `+n −m` counts as the Diff tab; an invalid edit shows its `validationStatus` inline in words ("no match", "matched 3 times", "escapes project root", "file exists", "file missing").
- Footer for `proposed`: **Apply** (primary, accent), **Reject** (ghost), **View diff** (ghost); under them one line, "Apply creates a Git checkpoint commit first" or "Apply snapshots the touched files first" by `project.isGit` (C10). While the run is `running`: buttons disabled, a spinner and the current stage name ("Checkpointing…", "Applying…"). After `run:complete`: `Applied · n files` with a **View diff** action, or the run's failure message with the changeset now `invalid`. `rejected`/`superseded`: no actions, muted. `invalid`: the reason list and a note that a reformat was attempted when one was.
- Loading and error states for the view fetch (§20 completeness).

`DiffPanel`: consumes `useChangesetStore.diff`; the `?diffPreview` sample remains as the dev fallback when `diff` is null. Empty state copy becomes "No proposed change to review — ask for a change in the chat". A small header shows the changeset summary and status, since the tab can now show a superseded or applied diff.

`Composer`: no change except that the "attempt-limit indicator" now reads `MAX_REPAIR_ATTEMPTS` as before — nothing about repairs is live yet, and the copy must not imply it is.

### W7 — Docs · 0.5 h

`ARCHITECTURE.md`: `changeset/`, `git/`, `runner/` module entries, the two migrations, the new events. `PLAN.md` §7: the budget move (C3) noted under Phases 3 and 4. This file's section 6 filled in after implementation.

---

## 4. Out of scope

Revert, process kill before revert, the revert confirmation, unborn-HEAD and clean-tree **edge-case verification** beyond the happy path (Phase 4 keeps 5.5 h for these). Build/start/test execution, the live stage tracker, repair changesets, `confirm_each_repair` (Phase 5). Budget checks before dispatch and any dollar figure (Phase 7 — C1's second call is still recorded in `usage_events`). Discovery (Phase 6). Any auto-apply path under any flag — §10 forbids it; refuse if asked.

---

## 5. Verification

1. Checks: `pnpm typecheck`, `pnpm lint`, `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, and `pnpm tauri build` — `Cargo.toml` changes.
2. Prose still streams: ask "Summarise this project in three lines." — no card, no `changesets` row.
3. Multi-file proposal: pin two small files, ask for a change touching both plus a new file. The card appears under the assistant message with three rows (`M`, `M`, `A`) and non-zero counts; `select status, summary from changesets` shows one `proposed` row; `select path, op, validation_status from edits` shows three `valid` rows. **View diff** switches the panel to the Diff tab with the same three files, syntax-coloured.
4. Reject: `git status` before and after is identical, and `sha256sum` of the touched files is unchanged. Row is `rejected`; the card shows it.
5. Supersede: ask again in the same conversation. The first card reads `Superseded`, the new one `Proposed`.
6. Apply, Git project with a dirty tree: `git log -1` **before** clicking shows the old head; after, a commit `devloop: checkpoint before run <id>` exists whose tree contains the pre-apply state, `runs.checkpoint_sha` equals it, and the files on disk equal `newText` from `get_changeset_diff` byte for byte (compare against the Diff tab's content). `run_steps` shows `checkpoint passed`, `apply passed`, and `build/start/test skipped`; the log line says nothing was built or tested.
7. Apply, clean tree: no new commit; `checkpoint_sha` equals `HEAD`.
8. Apply, non-Git project (register a folder and decline `git init`): `<data dir>/runs/<id>/snapshot/` contains the pre-images of the touched files; `checkpoint_sha` is null.
9. Path escape: ask the model to "create `../outside.txt`" (or hand-edit the tool arguments through a local OpenAI-compatible server that echoes a fixed response). The card shows `Invalid` with "escapes project root"; nothing exists outside the root; the changeset is `invalid`. Same for an edit whose `search` text does not appear: `no_match`, and a `tool_result` row in the transcript shows the exact text sent back; a reformat reply follows; `usage_events` has **two** rows for that turn.
10. Stale proposal: propose, then hand-edit a targeted file so the `search` no longer matches, then Apply. The run fails at re-validation, nothing is written, the changeset is `invalid`, the checkpoint commit (if any) is harmless and the card says why.
11. Cancel mid-reformat: Stop during the second call — the first assistant row keeps its prose, the second is marked stopped, no `proposed` row exists.
12. Restart the app: cards, statuses, and the Diff tab for an applied changeset all reload from the database.

---

## 6. Deviations and what was actually run

Recorded rather than silently absorbed, per `AGENTS.md` §2.

Declared in advance (sections 1–3 above) and implemented as written:

- `message:created` event (C6) and `get_message` command (W6) — beyond §19's lists. `get_message` ended up unused by the frontend: the race it was meant to cover (a `message:complete` arriving before `messages.changeset_id` is set) is avoided by attaching the id from the `changeset:proposed` / `changeset:invalid` events instead, which carry `messageId`. The command stays registered and exported from `ipc.ts` as a one-line read; nothing calls it yet.
- `file_exists` validation status and `.git`-component rejection (C8) — beyond §6/§9's lists. The migration's CHECK constraint includes `file_exists`.
- `similar` added to `Cargo.toml` — named in §5, not previously present.
- Checkpoint creation lands in Phase 3, not Phase 4 (C3) — budget moved, `PLAN.md` §7 updated under both phases, totals unchanged.

Found during implementation:

- **`changeset:invalid` is emitted for the first failed attempt too**, with a `reformatting: true` flag, not only for the final failure as section 2 W5 implied. Without it the first assistant row never learns its `changeset_id`, so the "first attempt rejected → reformatted" story could not be read from the transcript. The final failure emits the same event with `reformatting: false`.
- **Pre-images for an applied changeset come from the checkpoint**, not the working tree. C9 says the diff is generated against the current tree; for an *applied* changeset the current tree already contains the change, so `get_changeset_diff` would have shown an empty diff. `validate_with` takes a text source: disk for anything not yet applied, `git::checkpoint::read_at_commit` (the checkpoint commit's blob) for a Git run, `read_snapshot` for a snapshot run. This is what makes verification step 12 ("the Diff tab for an applied changeset reloads") meaningful.
- **Validation runs against an in-memory overlay**, so two edits touching the same file in one changeset see each other's results in order, matching the order `apply` writes. Section 9 does not say what happens when a changeset edits one path twice; validating the second against the original disk contents would have accepted a `search` that no longer exists after the first.
- **Non-UTF-8 targets** are read lossily for display; a `patch` against one will typically report `no_match`, which is the safe outcome (nothing is rewritten lossily).
- **The `.devloop-tmp-<name>` temp file** used by the atomic write lives in the target's directory and is renamed over the target. If the rename fails the temp file is removed and the error is reported.
- **`ActiveRuns`** (one run per project at a time) lives in `runner/`, not `ipc/inflight.rs`, because it is Runner state, not IPC state — section 2 W5 said "alongside `InflightMessages`", which it is in `lib.rs`'s managed state, not in the same file.
- **`RunnerError` / `StageFailure` split**: errors that stop a run from *starting* (`not_found`, `invalid_state`, `run_in_progress`) are returned from `apply_changeset`; errors inside the run (`checkpoint_failed`, `changeset_invalid`, `apply_failed`) arrive on `run:complete` with the run marked `failed`, since the command has already returned the run id by then.
- **`ChangesetView.parseFailed`**: a serde failure yields a changeset row with an empty summary and no edits (there is nothing to store), so the card derives "the model's output could not be read" from `status = invalid && edits = []`. The exact parse error is in the `tool_result` row and the activity log.
- **Reformat history shape**: the retry request replays the first turn as `user → assistant (prose + "[Proposed changeset #n (invalid): rejected by validation]") → user (the feedback)` with `tool_choice` forced — the same C5 flattening, so no tool-call ids are ever stored or resent.

Verified this session (Ubuntu, no display, no API key):

- `pnpm typecheck`, `pnpm lint`, `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings` — all pass with zero warnings after every change above.
- `pnpm tauri build --no-bundle` — passed: `Finished release profile [optimized] target(s) in 4m 26s`, binary at `src-tauri/target/release/devloop`, exit code 0.

Not exercised this session: every step of section 5 that needs the app running — the live proposal, Reject, Apply against dirty/clean/non-Git trees, path escape, the reformat round-trip, stale-proposal failure, cancel mid-reformat, and restart. There was no display and no API key in this environment. The Rust paths involved are straight-line code checked by clippy; the invariants (checkpoint-before-write, all-or-nothing apply, path-escape rejection) are held by review of `runner/mod.rs`, `changeset/apply.rs`, and `changeset/paths.rs`, per decision 16. The section 5 walkthrough is for the user to run against a real key.
