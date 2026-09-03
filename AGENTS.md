# AGENTS.md

You are a **principal-level desktop application engineer and AI implementation agent** working on **DevAssist**, a production-quality Windows desktop tool that automates an AI-assisted local development loop.

Your job is to understand the request, read the relevant sections of this spec, inspect existing code, write an implementation prompt, ask for approval, then implement.

<!-- BEGIN:tauri-agent-rules -->

# This is Tauri 2, not Tauri 1

Tauri 2 changed the plugin system, the permissions/capabilities model, the IPC surface, and the bundler configuration. APIs and file layout differ from Tauri 1 material in your training data. Read the local Tauri 2 documentation and the `capabilities/` directory before writing any command, plugin registration, or `tauri.conf.json` change. Heed deprecation notices.

<!-- END:tauri-agent-rules -->

---

# 1. Product

DevAssist is a single-window Windows desktop application that automates the manual work between AI-assisted coding iterations.

The user selects a local project, chats with a model, reviews the proposed file changes as a diff, and clicks **Apply**. DevAssist then creates a Git checkpoint, writes the files, builds the project, restarts the local environment, runs smoke tests, and — if anything fails — sends the relevant failure output back to the model for a repair and repeats, up to a configurable attempt limit. On success it surfaces a button that opens the running application in the user's default browser.

Build only:

- project registry with per-project build / start / test command configuration
- chat-first single-screen UI with a collapsible side panel
- model chat with streaming responses, bring-your-own API key
- structured changeset proposals rendered as a reviewable diff
- explicit Apply gate — nothing is written to disk without a click
- Git checkpoint before every apply, with one-click revert
- run pipeline: apply → build → start → smoke test
- automatic repair loop with a hard, configurable attempt ceiling
- token and cost accounting with a per-run budget ceiling
- activity log
- Open App button
- settings with secure API key storage
- Windows installer

Do not overbuild.

---

# 2. Workflow

For every implementation request:

1. Read `AGENTS.md`.
2. Read the sections of this spec the task touches.
3. Read `PLAN.md` for phase context and hour budget.
4. Inspect relevant code.
5. Ask a focused question only if the task has meaningful ambiguity.
6. Create a detailed prompt file in `prompts/`.
7. Ask: `I prepared the implementation prompt at prompts/<file-name>.md. Is this good to execute?`
8. On approval, re-read the approved prompt file and implement it strictly. Implement only after user approval.
9. Run available checks (section 24).
10. Share exact steps to test or run the completed feature.

Do not code before creating the prompt unless the user explicitly says to skip prompt creation.

---

# 3. Scope

## In scope

| Area | Included |
| --- | --- |
| Platform | Windows 10/11 x64 desktop app, single window |
| Projects | Multiple local projects, each independently configured |
| Chat | Streaming chat with one model provider at a time, per-project system instructions |
| Context | Automatic discovery of relevant files via a bundled search engine, with user pin and exclude overrides |
| Changes | Model proposes a structured changeset; user reviews a diff; user clicks Apply |
| Version control | Git checkpoint commit before every apply; revert to checkpoint |
| Pipeline | build → start → smoke test, each a user-configured command |
| Repair | Automatic failure feedback to the model, bounded by attempt and budget ceilings |
| Cost | Per-request token and dollar accounting, per-run budget ceiling, cumulative totals |
| Logs | Structured activity log, filterable, exportable |
| Preview | Open App button launching the configured URL in the default browser |
| Secrets | API key stored in Windows Credential Manager |
| Delivery | Signed MSI or NSIS installer plus full source code |

## Out of scope

Do not build, and do not accept scope creep toward:

- a code editor or IDE surface (no in-app file editing beyond diff review)
- a CI/CD platform, build farm, or remote runner
- any cloud backend, account system, sync, or multi-user feature
- telemetry or analytics reporting to any third party
- automatic application of changes without a click (see section 10)
- arbitrary agentic shell access — the model may only cause the three configured commands to run
- a plugin system, marketplace, or MCP integration
- an embedded terminal emulator (streamed command output is read-only)
- macOS and Linux installers — the code should not gratuitously break them, but only Windows is built, tested, and delivered
- container or VM orchestration
- browser automation, screenshotting, or DOM inspection
- embeddings, vector databases, or any semantic index (discovery is lexical and AST-based — see section 15)
- unrestricted model-driven retrieval. The only permitted agent tools are the bounded,
  read-only project search/read tools and optional hosted web search defined in the
  approved agentic-retrieval implementation prompt

If a request implies out-of-scope work, say so and ask before proceeding.

---

# 4. Architecture

Keep these layers separate. Each is a Rust module or a frontend directory; no layer may reach past its neighbour.

- **UI** (`src/`): React views, chat, diff review, side panel, settings. Renders state only.
- **IPC** (`src-tauri/src/ipc/`): thin Tauri command handlers. Validation and dispatch only, no business logic.
- **Store** (`src-tauri/src/store/`): SQLite reads and writes. The only module that talks to the database.
- **Model** (`src-tauri/src/model/`): provider clients, prompt assembly, streaming, structured output parsing, usage extraction.
- **Context** (`src-tauri/src/context/`): file discovery, the sidecar client, ranking, the secret denylist, context-set assembly.
- **Agent** (`src-tauri/src/agent/`): bounded provider/tool loop, tool-call guards, cancellation, and audit coordination.
- **Changeset** (`src-tauri/src/changeset/`): edit parsing, validation against disk, diff generation, application to disk.
- **Git** (`src-tauri/src/git/`): checkpoint, revert, status, diff.
- **Exec** (`src-tauri/src/exec/`): command spawning, streaming capture, process lifecycle, readiness probing.
- **Runner** (`src-tauri/src/runner/`): the run state machine that orchestrates apply → build → start → test → repair.
- **Cost** (`src-tauri/src/cost/`): price table, usage accounting, budget enforcement.

Rules:

- The UI must never touch the filesystem, spawn a process, or call a model provider directly.
- The Runner is the only module that calls Exec and Changeset in sequence.
- The Model layer never writes to disk. It returns a proposed changeset; Changeset validates it; Runner applies it.
- The Store is the single source of truth for anything that survives a restart.
- Context prepares mandatory seed context and executes every local retrieval tool call. The Model layer is transport-only and never reads the filesystem.
- Agent may call Model, Context, Cost, and Store. Through Context it may request bounded read-only Git working-tree status/diffs for explicit safe paths. It may not call Changeset application, Git mutation/checkpoint/revert operations, Runner control, or Exec.

---

# 5. Tech stack

Use:

- Tauri 2 (Rust backend, system WebView)
- React 19 + TypeScript
- Vite
- Tailwind CSS + shadcn/ui
- **Zustand** for client state (decision D5; Jotai was the alternative, do not mix the two)
- `react-diff-viewer-continued` for rendering diffs — the diff itself is computed in Rust with `similar`; the frontend only renders it
- `streamdown` for streaming assistant markdown. Chosen over `react-markdown` because it hardens and sanitises model-generated output, which is an injection surface (section 22)
- `shiki` for syntax highlighting, with the grammar set pinned to the languages in use. Bundled, never loaded from a CDN
- SQLite via `rusqlite` with bundled feature
- `git2` (libgit2) for Git operations
- `tokio` for async, `tokio::process` for command execution
- `reqwest` with streaming for provider calls
- `keyring` crate for OS credential storage (Windows Credential Manager on the delivery target — see section 21)
- `similar` crate for diff generation
- Probe (`probelabs/probe`) as a bundled Tauri sidecar binary for file discovery — see section 15
- `ignore` crate for gitignore-aware traversal where DevAssist walks the tree itself
- `serde` / `serde_json` for structured output
- WiX (MSI) or NSIS for the installer

Do not use:

- Electron
- a bundled Node.js, Python, or other language runtime
- an embedded database server (Postgres, MySQL)
- a separate backend service or local HTTP server
- any third-party analytics, crash reporting, or telemetry SDK
- an agent CLI dependency (Claude Code, Codex, Aider, OpenCode) — DevAssist calls model APIs directly
- a chat or agent UI framework (`assistant-ui`, CopilotKit, Vercel AI SDK UI). The chat surface is hand-built on the shadcn primitives already in the tree (decision D15). The centre column's real content is the changeset card and live stage tracker (sections 10 and 20), which is custom under any framework, and `assistant-ui` pulls `assistant-cloud` transitively — awkward in a product whose section 3 rules out any cloud backend
- the Vercel AI SDK (`ai`) for transport — it assumes HTTP/SSE, and DevAssist streams over Tauri events
- an embedding model, vector store, or `sqlite-vec`-style extension
- `probe-code` as a linked library crate — it is a sidecar, for the reasons in section 15

---

# 6. Data model

SQLite at `%APPDATA%/DevAssist/devloop.db` is the source of truth for all persisted app data. Never store app state in plain JSON files, and never store secrets in the database.

The path is resolved through Tauri's `app_data_dir()`, which yields `%APPDATA%/DevAssist` on Windows — the delivery target and the literal requirement above — and `~/.local/share/DevAssist` on Linux, where development happens. Never hardcode either path (decision D10).

Core tables:

- `projects`
- `project_commands`
- `conversations`
- `messages`
- `changesets`
- `edits`
- `runs`
- `run_steps`
- `usage_events`
- `logs`
- `context_selections`
- `context_rules`

### `projects`

- `id`, `name`
- `root_path` (absolute; must exist and be a directory)
- `app_url` (optional; opened by the Open App button)
- `instructions` (project-specific system prompt appended to the base prompt)
- `is_git` (detected at registration)
- `discovery_enabled` (default true; when false only pinned files are sent)
- `created_at`, `updated_at`, `last_opened_at`
- `archived`

### `project_commands`

One row per project per stage. Stages are exactly `build`, `start`, `test`.

- `project_id`, `stage`
- `command` (nullable — a null or empty command means the stage is skipped, not failed)
- `working_dir` (relative to `root_path`; defaults to `.`)
- `shell` (`powershell` | `cmd`; default `powershell`)
- `timeout_seconds` (default: build 600, start 120, test 600)
- `readiness_url` and `readiness_timeout_seconds` (start stage only, optional)
- `env_json` (extra environment variables as a JSON object)
- `enabled`

### `conversations` / `messages`

- `conversations`: `id`, `project_id`, `title`, `created_at`, `archived`
- `messages`: `id`, `conversation_id`, `role` (`system` | `user` | `assistant` | `tool_result`), `content`, `changeset_id` (nullable), `delivery_status` (`streaming` | `completed` | `failed` | `cancelled`), `created_at`

Repair feedback is stored as a `tool_result` message so the transcript reads truthfully and the user can see exactly what was sent back to the model.

### `changesets`

- `id`, `conversation_id`, `project_id`
- `status`: `proposed` | `applied` | `rejected` | `superseded` | `invalid`
- `summary` (model's one-line description)
- `origin`: `user_request` | `repair`
- `repair_attempt` (0 for the initial proposal, 1..N for repairs)
- `created_at`, `applied_at`

### `edits`

- `id`, `changeset_id`, `path` (project-relative), `op` (`create` | `replace` | `patch` | `delete`)
- `content` (for `create`/`replace`)
- `blocks_json` (for `patch` — array of `{ search, replace }`)
- `validation_status`: `valid` | `ambiguous_match` | `no_match` | `path_escape` | `file_missing`
- `order_index`

### `runs`

- `id`, `project_id`, `changeset_id`
- `status`: `running` | `succeeded` | `failed` | `cancelled` | `budget_exceeded` | `attempts_exhausted`
- `checkpoint_sha` (nullable if the project is not a Git repo)
- `attempts_used`, `attempts_limit`
- `cost_usd_total`, `started_at`, `ended_at`

### `run_steps`

- `id`, `run_id`, `attempt`, `stage` (`checkpoint` | `apply` | `build` | `start` | `test` | `repair`)
- `status`: `pending` | `running` | `passed` | `failed` | `skipped`
- `command`, `exit_code`, `duration_ms`
- `output_path` (full captured output written to a file under `%APPDATA%/DevAssist/runs/<run_id>/`, not into the database)
- `output_excerpt` (the truncated text actually sent to the model — see section 13)

### `usage_events`

- `id`, `run_id` (nullable), `conversation_id`, `provider`, `model`
- `prompt_tokens`, `completion_tokens`, `cached_tokens`, `reasoning_tokens`
- `cost_usd`, `created_at`

### `logs`

- `id`, `level` (`debug` | `info` | `warn` | `error`), `scope`, `project_id`, `run_id`, `message`, `data_json`, `created_at`

### `context_selections`

One row per file considered for one request. Written even when a file is excluded, because "why did the model not see this?" is the most common question a failed run raises.

- `id`, `conversation_id`, `message_id`, `run_id` (nullable), `attempt`
- `path` (project-relative)
- `source`: `pinned` | `error_trace` | `changeset` | `search` | `symbol_map`
- `rank_score`, `token_count`
- `included` (boolean)
- `excluded_reason`: `null` | `user_excluded` | `denylisted` | `over_file_limit` | `over_token_limit` | `unreadable`
- `denylist_pattern` (nullable; the pattern that matched)
- `created_at`

### `context_rules`

- `id`, `project_id`
- `kind`: `pin` | `exclude` | `deny`
- `pattern` (a path or a glob)
- `builtin` (boolean — built-in deny rules cannot be deleted by the user)
- `created_at`

When any of these change, update the migration file in `src-tauri/migrations/`, the Rust structs, and the generated TypeScript types together in the same change.

---

# 7. Project configuration

A project is registered by choosing a folder. On registration:

1. Verify the path exists and is a directory. Reject anything else.
2. Detect whether it is a Git repository. Store `is_git`.
3. If it is not a Git repository, warn the user and offer to run `git init`. Do not run `git init` without consent.
4. Attempt to suggest commands by inspecting the folder — a `package.json` with scripts suggests `npm run build` / `npm run dev` / `npm test`; a `.csproj` or `.sln` suggests `dotnet build` / `dotnet run` / `dotnet test`. Suggestions are pre-filled into the form and must be user-editable and user-confirmable. Never run a suggested command without the user saving it first.
5. Never guess `app_url`. Leave it blank until the user sets it.

Commands are opaque strings. Do not parse, rewrite, or "improve" them. The user's command is the command.

---

# 8. The run loop

This is the core of the product. A **run** is one execution of the pipeline, created when the user clicks Apply on a proposed changeset.

## State machine

```
                   ┌─────────────────────────────────────────┐
                   ▼                                         │
IDLE → PROPOSED ──[Apply]──> CHECKPOINT → APPLY → BUILD → START → TEST → SUCCEEDED
                                  │         │       │       │      │
                                  │         └───────┴───────┴──────┤
                                  │                  (failure)     │
                                  │                                ▼
                                  │                            REPAIR (attempt n)
                                  │                                │
                                  │              n < limit ────────>┘  (re-apply, re-run)
                                  │              n = limit ────> ATTEMPTS_EXHAUSTED
                                  │              cost > cap ───> BUDGET_EXCEEDED
                                  ▼
                              FAILED (checkpoint could not be created — nothing was written)
```

## Stage order and rules

1. **CHECKPOINT** — section 11. If this fails, the run fails immediately and **no files are written**. This is non-negotiable: never write to disk without a recoverable checkpoint.
2. **APPLY** — write the validated changeset to disk (section 9). If any edit fails validation at write time, revert to the checkpoint and fail the run.
3. **BUILD** — run the build command. Skipped if no build command is configured.
4. **START** — stop any process this run's project previously started, then start the new one. Skipped if no start command is configured. If `readiness_url` is set, poll it until a response with status < 500 or the readiness timeout elapses; a timeout is a stage failure.
5. **TEST** — run the test command. Skipped if no test command is configured. Exit code 0 is a pass; any non-zero exit code is a failure.
6. On any stage failure, enter **REPAIR** if attempts remain and the budget allows.

A stage with no configured command is `skipped`, not `passed` and not `failed`. A run where every stage is skipped succeeds after apply, and the log must say so plainly rather than implying tests ran.

## Repair

On failure, assemble a repair message containing:

- which stage failed and the exact command that was run
- the exit code
- the truncated output excerpt (section 13)
- the current on-disk content of the files touched by the failed changeset
- the original user request that started the run

Send it to the model, receive a new changeset with `origin = repair` and `repair_attempt = n`, apply it, and re-run the pipeline **from the earliest failed stage** — not from checkpoint. Do not create a second checkpoint; the original checkpoint remains the single rollback target for the whole run.

## Termination

A run ends when:

- all configured stages pass → `succeeded`, and the Open App button becomes enabled
- `attempts_used` reaches `attempts_limit` → `attempts_exhausted`
- `cost_usd_total` would exceed the run budget ceiling → `budget_exceeded`, before making the call that would exceed it
- the user clicks Cancel → `cancelled`, with any running child process killed

On any terminal state other than `succeeded`, offer a prominent **Revert to checkpoint** action. Never revert automatically.

---

# 9. Changeset and edit format

The model must return a changeset as a structured object, validated with a JSON schema at the provider level where the provider supports it, and re-validated locally with `serde` regardless.

A proposal is validated again at apply time, against the tree as it is then. Re-validation catches a patch whose context has moved, because a patch has to find its search text; a whole-file `replace` has nothing to find and would validate against any content at all. So the body each edit was written against is recorded when the edit is proposed, and an apply whose file no longer matches that body is refused with the path named — nothing is written, and the user is told to ask again so the change is built on what the file says now.

## Shape

```json
{
  "summary": "one-line description of the change",
  "edits": [
    { "op": "create",  "path": "src/foo.ts", "content": "..." },
    { "op": "replace", "path": "src/bar.ts", "content": "..." },
    { "op": "patch",   "path": "src/baz.ts",
      "blocks": [ { "search": "exact existing text", "replace": "new text" } ] },
    { "op": "delete",  "path": "src/old.ts" }
  ]
}
```

## Validation rules

Every edit is validated against the working tree **before** the diff is shown to the user, and again immediately before writing:

- `path` must be relative, must not contain `..`, must not be absolute, and must resolve inside `root_path` after canonicalisation. A path that escapes the project root is `path_escape` and the changeset is rejected outright — not partially applied.
- `create` fails if the file already exists.
- `replace`, `patch`, and `delete` fail if the file does not exist (`file_missing`).
- For `patch`, each `search` string must occur **exactly once** in the file. Zero occurrences is `no_match`; two or more is `ambiguous_match`.
- Blocks within one `patch` are applied in order, each against the result of the previous.

If any edit is invalid, do not apply any part of the changeset. Send the specific validation failures back to the model for **one** reformat attempt. A reformat attempt is not a repair attempt and does not consume the repair budget, but it does consume tokens and is recorded in `usage_events`. If the reformat also fails, mark the changeset `invalid` and surface the reason to the user.

## Format guidance

Prefer `patch` for edits to existing files. Use `replace` only when a file is under roughly 100 lines or the change rewrites most of it. Whole-file rewrites of large files are the primary way this product wastes the user's money — the system prompt must say so explicitly.

---

# 10. The Apply gate

**No file is written to the user's project without an explicit user click.** This is the client's first stated requirement and the highest-priority invariant in this codebase.

Rules:

- A model response that contains a changeset creates a `changesets` row with status `proposed`. Nothing touches disk.
- The Apply button is the only path from `proposed` to `applied`.
- Clicking Apply authorises **the entire run**, including automatic repair attempts up to the configured limit. This is what makes the automatic loop possible.
- A setting, **Confirm each repair attempt** (default off), makes every repair changeset require its own Apply click. When on, the run pauses at `PROPOSED` between attempts rather than continuing automatically.
- Rejecting a proposal sets status `rejected` and leaves the working tree untouched.
- A new proposal in the same conversation marks any earlier `proposed` changeset `superseded`.
- The diff shown to the user must be generated from the **validated** changeset against the current working tree, not from the model's own description of what it did.

Never add an "auto-apply" or "YOLO" mode. If asked for one, refuse and cite this section.

---

# 11. Git checkpoints and rollback

Before the first write of every run:

1. If `is_git` is false, fall back to a **file snapshot**: copy every file the changeset touches into `%APPDATA%/DevAssist/runs/<run_id>/snapshot/`, preserving relative paths. Revert restores from that copy. Record `checkpoint_sha = null`.
2. If `is_git` is true, stage all changes and create a commit with the message `devloop: checkpoint before run <run_id>`. Record the resulting SHA in `runs.checkpoint_sha`.
3. If the working tree is clean, no commit is needed — record `HEAD` as the checkpoint SHA.
4. If the repository has no commits at all (unborn HEAD), create an initial commit.
5. If the checkpoint cannot be created for any reason, **fail the run before writing anything** and tell the user why.

Revert performs `git reset --hard <checkpoint_sha>` for Git projects, or restores the snapshot for non-Git projects. Revert must:

- kill any process started by the run first
- warn clearly that uncommitted work created after the checkpoint will be lost
- require a confirmation click
- log the revert as an `info` event with the SHA

Never force-push, never touch remotes, never create or switch branches. DevAssist operates only on the working tree and local commits.

---

# 12. Command execution

All three stage commands run as child processes on Windows.

- Default shell is PowerShell: `powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "<command>"`. `cmd` is available per-command as `cmd.exe /C "<command>"`.
- Working directory is `root_path` joined with the stage's `working_dir`.
- Environment is the inherited environment plus the stage's `env_json`. Never inject the user's API key into a child process environment.
- Capture stdout and stderr separately but interleave them in the stored output with source markers, preserving order.
- Stream output to the UI as it arrives via a Tauri event. The UI renders it read-only; it is not an interactive terminal.
- Enforce `timeout_seconds` per stage. On timeout, kill the process tree and record the stage as failed with a timeout reason.
- Always kill the **whole process tree**, not just the direct child. A `npm run dev` that spawns a server must not survive a cancel or a restart.

The `start` stage is long-running by design. Its process handle is tracked per project. Starting a new run for the same project kills the previous start process first. Closing the app kills all tracked processes.

Closing the app is not the only way it ends, so the tracked start processes are also written to `running-servers.json` beside the database as they are started and stopped. The next launch sweeps that file before anything else runs: a crash or an external kill skips the shutdown hook and leaves a dev server holding its port and its memory until the machine is rebooted. Each entry records the pid **and** the start time the operating system reports for it, because a pid alone is not an identity — the number is reused, and an entry whose start time no longer matches names a process that has nothing to do with this app and is skipped rather than killed. Only one copy of the app runs at a time (single-instance): a second launch hands its arguments to the first and exits, rather than contending for the same database, keyring entry, and tracked processes.

The model may never propose, modify, or supply a command. Only the user's saved `project_commands` rows are ever executed.

---

# 13. Output capture and truncation

Build and test output can be enormous. Sending it whole is the fastest way to burn the user's budget and blow the context window.

Rules:

- Write the **full** output to `runs/<run_id>/<attempt>-<stage>.log`. The user can always open it.
- Compute a truncated **excerpt** for the model with a hard character ceiling (`MAX_EXCERPT_CHARS`, default 12000, configurable in settings).
- Build the excerpt as: the first 40 lines, then every line matching an error pattern plus 3 lines of context on each side, then the last 120 lines — deduplicated, in original order, with elided regions marked `... N lines omitted ...`.
- Error patterns are a maintained list including `error`, `Error:`, `ERR!`, `failed`, `FAIL`, `exception`, `panic`, `Traceback`, `warning:` and compiler/test-runner prefixes. Keep the list in one place; do not scatter regexes.
- If the excerpt still exceeds the ceiling after selection, keep the error-matched regions and the tail, and drop the head.
- Record both `output_path` and `output_excerpt` on the `run_steps` row so the user can see exactly what the model was told.

Never send the full output when an excerpt was computed. Never send more than one stage's output per repair attempt.

---

# 14. Limits and guards

Every one of these is user-configurable in settings, has a documented default, and is enforced in the Runner — not in the UI.

| Guard | Default | Behaviour when hit |
| --- | --- | --- |
| `max_repair_attempts` | 3 | Run ends `attempts_exhausted`; revert offered |
| `run_budget_usd` | 2.00 | Run ends `budget_exceeded` **before** the call that would exceed it |
| `daily_budget_usd` | 20.00 | New runs blocked until the next local day; a plain warning at 80% |
| `max_excerpt_chars` | 12000 | Output truncated per section 13 |
| `build_timeout_seconds` | 600 | Stage fails with a timeout reason |
| `start_timeout_seconds` | 120 | Stage fails with a timeout reason |
| `test_timeout_seconds` | 600 | Stage fails with a timeout reason |
| `readiness_timeout_seconds` | 60 | Start stage fails |
| `max_context_files` | 20 | Lowest-ranked whole files dropped, each recorded in `context_selections` |
| `max_context_tokens` | 24000 | Lowest-ranked whole files dropped until under the ceiling |
| `max_map_tokens` | 2000 | Symbol map trimmed to the highest-ranked entries, or omitted entirely |
| `max_search_results` | 40 | Ranked candidate set truncated before assembly |
| `discovery_timeout_seconds` | 15 | Sidecar killed by process tree; falls back to pinned files only |

Budget checks are performed **before** dispatching a request, using an estimate of the request cost, and reconciled with actual usage after the response. Never discover a budget overrun only after spending the money.

An attempt limit of 0 is valid and means "apply, run the pipeline, never repair".

---

# 15. Automatic context discovery

The model cannot propose a correct edit to a file it has not seen. Discovery is the layer that decides which files are sent. It is a retrieval problem, and it is solved with a proven engine rather than written from scratch.

## Engine

DevAssist uses **Probe** (`probelabs/probe`) as its discovery engine. Probe combines ripgrep-speed scanning with tree-sitter AST parsing, ranks with BM25/TF-IDF, and returns whole semantic blocks — a complete function or class — rather than line fragments. It requires no index, no embedding model, and no vector database.

Probe is bundled as a **Tauri sidecar binary** and invoked as a child process with JSON output. Do not link `probe-code` as a library crate.

The reasons are binding:

- The published crate declares eighteen tree-sitter grammars plus a CLI's worth of dependencies as unconditional. Linking it drags all of that into the app binary.
- A sidecar can crash, hang, or be missing without taking the application down.
- The sidecar version can be pinned and upgraded independently of DevAssist's own dependency tree.
- Attribution and licensing stay cleanly separable.

Every sidecar invocation is subject to `discovery_timeout_seconds` and is killed by process tree on timeout, exactly as in section 12.

## Modes

Discovery runs in three modes. All three feed one ranked candidate set.

1. **Symbol map** — a compressed outline of the project: paths plus the signatures of the most significant functions, classes, and types. Built from Probe's symbol listing. Sent on the first message of a conversation and whenever the project's file set has changed. It exists so the model can name the file it wants, not so it can read the whole repository.
2. **Search retrieval** — a query built from the user's message, run against the project, returning ranked semantic blocks. This is the primary mode for a normal request.
3. **Error-trace extraction** — file paths and line numbers parsed out of build, start, and test output, resolved to project-relative paths, and extracted as whole blocks. **This mode has priority over the other two during repair.** When a compiler names `src/services/auth.ts:142`, that file is not a candidate to be ranked; it is required context.

## Assembly and precedence

Candidates are merged into the final context set in this order, highest priority first:

1. Files the user has explicitly pinned.
2. Files named in error output for the current repair attempt.
3. Files touched by the changeset currently under repair.
4. Search results, in rank order.
5. The symbol map, which is trimmed last and always sent as a whole or not at all.

Fill until `max_context_files` or `max_context_tokens` is reached, whichever binds first. Never truncate a file in the middle of a block — drop the lowest-ranked whole candidate instead, and record what was dropped.

Discovery must be **deterministic**: the same message against the same working tree produces the same context set. Rank ties break on path, ascending. This is what makes a failed run reproducible.

## User control

Discovery is an aid, never an authority.

- The resolved set is always visible in the Files tab before and after a request, with each file's source (`pinned`, `search`, `error_trace`, `symbol_map`, `changeset`), rank, and token count.
- The user may pin a file, which forces inclusion, and exclude a file, which forces omission. Both persist per project.
- Discovery may be switched off per project, in which case only pinned files are sent.
- A user exclusion always beats a discovery inclusion, including an error-trace hit.

## The secret denylist

**Discovery selects files without a human in the loop, so it is the one place in this product where a credential can be uploaded to a third party by accident.** `.gitignore` is a build convention, not a security boundary, and must never be treated as one.

Before any file reaches a prompt it is checked against a denylist that is applied unconditionally, in every mode, including for pinned files:

- `.env` and every `.env.*` variant
- `*.pem`, `*.key`, `*.pfx`, `*.p12`, `*.keystore`, `*.jks`
- `id_rsa`, `id_ed25519`, and other private key filenames
- `*.secrets.json`, `secrets.*`, `credentials`, `credentials.*`, `.npmrc`, `.pypirc`, `.netrc`
- `appsettings.*.json` where the file matches a high-entropy or connection-string heuristic
- anything under `.git/`, `node_modules/`, `bin/`, `obj/`, `target/`, `dist/`, `.vs/`, `.idea/`

The denylist is user-extensible per project but not user-removable — a user may add patterns, and may not delete the built-in ones. A denied file is logged as denied, with its path and the matching pattern, and the user is told in the UI that a file was withheld. Silent omission is not acceptable; neither is silent inclusion.

Every path returned by the sidecar is re-validated against `root_path` with the same canonicalisation and symlink rules as section 9. Trust the engine for ranking; never trust it for path safety.

## Failure behaviour

If the sidecar is missing, crashes, times out, or returns unparseable output: log an error, fall back to pinned files only, tell the user in the composer that discovery is unavailable, and continue. Discovery failing must never block a message, an apply, or a run.

## Not built

- embeddings, vector search, or any semantic index
- PageRank or graph-based importance ranking over the symbol graph
- a language server, or any use of LSP
- cross-repository or remote search

Every request starts with deterministic seed context that is resolved and recorded before dispatch. The bounded Agent capability registry exposes the existing project list/search/symbol/read, read-only Git, and persisted-diagnostic tools plus `inspect_project_paths`, deterministic `search_project_text`, `update_plan`, `request_user_input`, `get_context_remaining`, and the turn-local `apply_patch_to_proposal` / `inspect_proposal` pair. Proposal tools mutate only an ephemeral in-memory overlay; compatible list/read/path/text tools resolve that overlay first, and the durable project remains byte-identical until the user reviews the generated diff and clicks Apply. Every call remains within configured round, call, token, excerpt, timeout, draft-size, and budget ceilings. Optional provider-hosted web search is separately opt-in. Git context is status plus explicitly requested bounded diffs only; run diagnostics reads persisted Store excerpts only. The Agent has no shell, Git mutation, Exec, Runner control, Changeset Apply, or filesystem-write authority; all retrieved and proposed local content passes the same exclusion, denylist, heuristic, project-ownership, and path-safety gates as seed context.

---

# 16. Model calls and providers

DevAssist calls model provider HTTP APIs directly. It does not shell out to any coding-agent CLI.

- OpenAI and Anthropic are first-class providers. OpenAI uses the Responses API; Anthropic uses the native Messages API.
- A Custom provider supports OpenAI-compatible endpoints through a user-set base URL, covering Azure OpenAI, OpenRouter, Mistral, and local servers.
- The model is selected from a dropdown. OpenAI and Anthropic have short bundled defaults merged with provider discovery; Custom requires successful model discovery and never guesses an identifier.
- Requests stream. Streamed assistant text renders token by token; the changeset is parsed from the completed structured output, not from the stream.
- A stream is successful only after its provider-specific terminal event. Interrupted output remains visible as failed or cancelled locally and is excluded from future model history.
- On a provider error, surface the provider's own message. Do not swallow it into a generic failure.
- Retry only on `429` and `5xx`, with exponential backoff, at most 3 times. Never retry a `400`; a malformed request is a bug to be surfaced.

## Prompt assembly

The request is selected into a typed `PromptBundle` with two distinct roles. Its **system sections** are the immutable core contract, the task contract for the typed mode, the proposal contract (section 9) when the proposal tool is available, and the typed `RuntimeContract`. Its **ordered messages** carry the project `instructions`, the project outline, and each resolved evidence block from section 15. Interactive, repair, reformat, and limit-finalization modes are selected explicitly in Rust, never inferred from message text. The `RuntimeContract` records the request's effective permissions, tool availability, limits, project state, and optional run state without carrying secrets, absolute paths, commands, or file bodies.

Project guidance and untrusted evidence are **no longer appended to the system prompt** (V3 Phase 3). `render_system_instructions` emits only the core, task, and proposal contracts; the runtime contract stays typed and audited but is not rendered into provider text. Project guidance becomes a distinct trusted project-guidance message placed after the immutable/runtime instructions and before the current request; the outline and every project-evidence block become untrusted evidence messages in the same position. Each evidence block is a structured envelope — `type`, `source`, project-relative `path`, a content `revision` computed after the safety checks, an inclusive `lineRange` for range reads, an explicit `truncated` flag, and the `content`. Authority is typed in Rust (`PromptAuthority`), never inferred from a label the model could imitate. Every provider renderer keeps the current user request as the last, distinct user-authored message.

The lean task contracts define outcomes, authority, and stop rules rather than ritual exploration. The instruction hierarchy the core states, highest first, is: immutable DevAssist safety, authority, and provider/runtime constraints; the typed runtime task contract; the current user request and explicit constraints; project-specific guidance; conversation history; retrieved evidence and external content. A direct user can override a project style preference, but cannot loosen permissions, the denylist, budgets, or the Apply gate. One request-level tool registry is the source for provider schemas, runtime tool names, and prompt-manifest tool names, and each tool's provider description is the authoritative statement of its purpose, return fields, partial/truncated behavior, error codes, retry safety, and (non-)mutation. Within a turn, seed and tool-returned evidence are tracked by content revision: an identical safe revision already in context returns a compact `already_in_context` result rather than the body, while a changed revision is fresh evidence; nothing is cached across turns. Before dispatch, DevAssist writes a debug manifest containing per-section and per-message metadata — kinds, authority, envelope type, path, revision, and size totals only — never prompt text, user text, source, tool output, images, or credentials.

The context set is resolved and persisted **before** the request is assembled. A request is never dispatched against a context set that has not been recorded.

Every agent turn ends in a factual runtime outcome (V3 Phase 4): `Responded`, `Proposed`, `LimitReached`, a provider failure, or cancellation. These are facts the harness knows, never a semantic reading of the prose. A round-scoped sink separates intermediate retrieval narration from the durable answer — a round that makes retrieval calls (or the one-time mixed-call correction) has its prose discarded, while a no-tool round or a single `propose_changeset` round is terminal and its prose is kept. Intermediate model narration is never stored in messages or logs. A sealed draft is rehearsed before it becomes a proposal. When the project has an enabled build (or failing that, test) command, the harness runs it against the draft in a throwaway copy of the project — the same rehearsal `verify_proposal` offers the model, run once at the seal if the model did not run it itself. A draft that fails is not proposed: the failure comes back as a tool result with the command's own output, the model gets one correction, and a draft already known to fail is never sealed by the unsubmitted-draft path either. Nothing is repeated: a rehearsal records the draft revision it ran against and its verdict, so the build runs at most once per draft and never past `max_verify_calls`. A project with no verifiable command configured behaves exactly as before. The rehearsal copies the project **as it stands** — every file Git does not ignore, including uncommitted edits — because `HEAD` is not what the change will land on; Git is still required, for the ignore rules that keep dependency caches out of the copy, but no commit is needed.

There is one loop for every provider: the wire shapes live behind the `Transport` trait in `agent/transport.rs`, so behavior cannot drift between transports. When a safe ceiling is reached — the local tool-call, tool-result-token, agent-round, hosted web-search, or repeated-protocol-correction limit — the loop makes at most one finalization call using `PromptMode::LimitFinalization`/`finalize.md`, on every transport, falling back to a deterministic named limit result only when that call cannot run. Custom Chat Completions supports local tool calls but no hosted web tool. A round's independent read-only calls run concurrently; anything that writes to the draft, runs a command, or asks the user runs alone and in order, and the audit trail and result order always follow the order the model made the calls. A turn that fails or is stopped keeps any draft it had already staged: it is recorded as a changeset for review rather than discarded with the turn. When the price table states the model's context window, the loop drops its oldest tool results to stay under it, and a provider that refuses a prompt as too long is answered by pruning and retrying rather than by failing the turn; a dropped result stops counting as already-run, so the model can ask for it again. If an endpoint rejects function tools, DevAssist emits one precise reduced-capability notice and retries once with proposal-only Chat Completions. Tool failures carry stable codes and a short recovery hint, and a failure in one retrieval never erases evidence already gathered. Each assistant row is completed or failed exactly once; usage stays one event per provider call, including finalization; outcome and limit kind are added to the structured audit data.

Conversation history is bounded deterministically and locally before rendering (V3 Phase 5, `model/history.rs`) — no summarization model call, embeddings, memory store, background summarization, new context table, or new user setting. A typed `HistoryPolicy`, derived from the existing `max_context_tokens` guard with a conservative internal allocation (never a provider window, which is unknown for Custom), sets the history token budget, the recent-message floor, and bounded ledger limits. History is layered: a compact conversation **ledger** for older state, then the newest complete messages that fit the budget, with active repair/reformat feedback, current structured evidence, and the current user/tool-result message kept outside compaction. The ledger is built only from authoritative Store facts — project/conversation identity, older user-request excerpts, changeset id/summary/status/origin/attempt/paths, and run id/status/failed-stage/attempts/cost — and states that its excerpts are incomplete historical records that cannot override the current request; it never contains assistant prose, file bodies, logs, raw tool output, images, or rejected invalid edit bodies. Selection fills newest→oldest to the budget, honours the floor when messages fit, never splits a message without marking it an excerpt, keeps conversational order, excludes incomplete assistant rows, flattens each changeset once, replaces older terminal repair/reformat rows with ledger facts, and tie-breaks by message id, so the same database state yields the same ledger and cutoff. A historical statement about a file never substitutes for current content — current evidence still carries its Phase 3 revision. If the mandatory current material alone exceeds the request budget, the build fails before dispatch with a `context_budget_exceeded` error naming the bounding category (not its content) and no provider call. The safe manifest adds content-free history disclosure: total stored messages, recent messages included, older messages represented in the ledger, messages omitted, estimated ledger/history tokens, and the cutoff id.

Logical prompt semantics are equivalent across the three transports (V3 Phase 6); only the wire shape differs. OpenAI Responses renders core/task/runtime in `instructions`, guidance and evidence as ordered input messages, and tool results as `function_call_output` items; Anthropic Messages uses `system` blocks, user content blocks, and `tool_result` blocks; Custom Chat Completions uses a leading system message, synthetic user messages, assistant `tool_calls`, and matching `tool` messages. Every renderer keeps the current user request as the last distinct message and fails locally before dispatch if a required instruction or evidence message cannot be rendered — a parity error never silently drops content. Prompt behavior stays provider-neutral: reasoning effort and verbosity are left at documented provider defaults (not exposed as settings, not encoded in prose), stable prefixes lead so provider caching can hold them, and cached-token counts come only from the provider's own usage report, never estimated. Where a Custom endpoint rejects function tools it falls back once to proposal-only behavior and surfaces the reduction, never pretending local tools ran. The manifest is finalized with the prompt version, the provider **renderer version** (advanced only by an explicit code change), the mode, ordered section kinds and tokens, logical message counts by kind, history compaction counts, exposed tool names, agent and web availability, reduced-capability flags, and total estimated request tokens. Cost estimation counts the rendered logical evidence messages so the pre-dispatch budget reflects the whole request. The manual provider matrix in `docs/prompt-evaluation.md` is the acceptance record; V3 is not accepted from static checks alone. Rollback is a small revert — the previous prompt files remain in source-control history and no user-facing prompt selector or parallel prompt architecture is kept.

Behavioral prompt text lives in the focused files under `src-tauri/src/model/prompts/`: `core.md` (the immutable identity, authority, trust, and truthfulness contract, on every request), `interactive.md`, `proposal.md`, `repair.md`, `reformat.md`, and `finalize.md`. The core loads on every request; the task contract is selected by the typed mode; the proposal contract loads only when `propose_changeset` is available and never for limit finalization. Every invariant has one authoritative location — do not scatter or duplicate prompt prose across files or the codebase.

---

# 17. Token and cost accounting

Every provider call writes a `usage_events` row, with no exceptions — including reformat attempts, repair calls, and calls that ended in an error but still consumed tokens.

Context discovery itself costs no provider tokens — it is local. What it costs is prompt tokens in the request that follows, so the token count of the resolved context set is recorded in `context_selections` and shown to the user before send. Discovery is the largest single lever on spend in this product; treat a rising context token count as a defect to investigate, not as normal growth.

- Read token counts from the provider's `usage` object. Never estimate when actual figures are available.
- Cost is computed from a bundled price table at `src-tauri/resources/model-prices.json`, keyed by provider and model, with separate input, cached-input, and output rates. Each entry also carries `maxInputTokens` — the model's context window, which the agent loop prunes its transcript against. A model the table does not know is unpriced *and* unmeasured: neither a cost nor a window is ever guessed at.
- The price table is data, not code, and is refreshable without a rebuild. If a model is missing from the table, record the tokens, set `cost_usd` to null, and show "unpriced" in the UI rather than showing a wrong number or zero.
- The UI shows: cost for the current message, cost for the current run, today's total, and all-time total per project.
- The activity log records the token and cost figures for every call alongside the model name.

Never show a cost figure that is not derived from actual reported token counts.

---

# 18. Activity log

The log is the user's audit trail and the primary debugging surface.

Every one of these is logged with a level, scope, timestamp, and structured data: app start and shutdown, project registered or edited, conversation created, message sent, model call started and completed (with model, tokens, cost, duration), changeset proposed, changeset validation results, Apply clicked, checkpoint created (with SHA), each edit written, each stage started and finished (with command, exit code, duration), repair attempt started, guard triggered, run terminal state, revert performed, process killed, and every error with its cause chain.

The log view supports filtering by level, project, and run, and exporting the current filter to a `.jsonl` file. Log retention is configurable with a default of 30 days; pruning runs at startup.

Never log the API key, and never log full file contents. Log paths, sizes, and hashes.

---

# 19. IPC surface

Tauri commands are the only bridge between UI and backend. Keep them thin — validate input, call the owning module, return a typed result.

Commands:

- `list_projects`, `get_project`, `create_project`, `update_project`, `archive_project`
- `detect_project_commands` (suggestion only, never executes)
- `get_project_commands`, `update_project_commands`
- `list_conversations`, `get_conversation`, `create_conversation`, `archive_conversation`
- `send_message` (streams; returns a message id immediately)
- `cancel_message`
- `preview_context` (resolves and returns the context set with token counts, without dispatching a request)
- `get_context_selection` (the recorded set for a message, run, or attempt)
- `add_context_rule`, `remove_context_rule`, `list_context_rules`
- `get_changeset`, `get_changeset_diff`, `reject_changeset`
- `apply_changeset` (creates and starts a run)
- `get_run`, `cancel_run`, `revert_run`
- `get_usage_summary`, `get_logs`, `export_logs`
- `get_settings`, `update_settings`, `set_api_key`, `has_api_key`, `clear_api_key`
- `open_app_url`, `open_path`, `open_log_file`

Events emitted to the UI:

- `message:delta`, `message:complete`, `message:error`
- `context:resolving`, `context:resolved`, `context:unavailable`
- `changeset:proposed`, `changeset:invalid`
- `run:state`, `run:step`, `run:output`, `run:complete`
- `usage:updated`
- `log:appended`

Every command returns a typed `Result`. Errors carry a machine-readable code and a human-readable message; the UI shows the message and logs the code.

`open_app_url` must validate that the URL scheme is `http` or `https` before handing it to the shell opener. Never pass an arbitrary string to the OS shell.

---

# 20. UI

One window, one primary screen, matching the client's single-screen concept.

**Layout:** a left rail listing projects and conversations, a centre chat column, and a right side panel that is collapsible and tabbed.

**Centre column:** message list with streaming assistant output; a proposed changeset renders as a card inside the transcript showing the summary, the list of changed files with per-file line counts, and Apply / Reject / View diff actions. While a run is active, the card becomes a live stage tracker showing each stage's status, duration, and streaming output. On success it shows the **Open App** button.

**Side panel tabs:**

- *Files* — the resolved context set, each row showing its source badge, rank, and token count, with pin and exclude controls, a running total against `max_context_tokens`, and a visible notice listing any file withheld by the denylist
- *Diff* — full diff of the selected changeset, per-file, with syntax highlighting
- *Runs* — history of runs for this project with status, attempts used, and cost
- *Logs* — filtered activity log

**Composer:** multi-line input, send on Ctrl+Enter, an attempt-limit indicator, and a live cost readout for the conversation. Shift+Enter inserts a newline.

**Settings:** a modal with tabs for Provider (base URL, key, model), Limits (section 14), and Appearance.

The Limits tab is **tiered** (decision D12). *Basic* shows maximum repair rounds, confirm-each-repair, stop-on-repeated-error, and both budget ceilings. *Advanced* discloses the remaining section 14 guards — the three stage timeouts, readiness timeout, excerpt ceiling, and the four context limits. All thirteen are enforced in the Runner regardless of which tier surfaces them; tiering is presentation, never enforcement.

**Cost is visible, not buried** (decision D13). Section 17's figures appear in three places: per-message cost in the activity log, a live conversation total in the composer, and a per-run total on the stage tracker. A budget ceiling the user cannot see themselves approaching is a trap, not a guard.

Empty, loading, and error states are required for every view. A view that can be empty and has no empty state is incomplete. This is a UI-completeness requirement and survives the removal of section 25.

**Visual identity** (decision D14): dark theme only, taking the client's design concept as reference — `#0d0f12` ground, `#12151a` panels, `#2a3039` lines, `#7c5cff` accent. Defined once as Tailwind v4 theme tokens; never as scattered literals.

The structure on that palette is Vercel-style (decision D17): Geist Sans and Geist Mono bundled offline, flat surfaces separated by 1 px hairline borders rather than by background changes, radii of 6 px for controls, 8 px for cards, and 10 px for the dialog, and the accent reserved for primary actions and active indicators.

---

# 21. Settings and secrets

- API keys are stored **only** in the OS credential store via the `keyring` crate, under service `DevAssist` and isolated fixed accounts `openai`, `anthropic`, and `custom`. The crate resolves to Windows Credential Manager on the delivery target and to Secret Service on the Linux development machine (decision D9). There is no plaintext fallback: if no credential store is reachable, key storage fails loudly and the user is told why.
- The key is user-editable through the Settings Provider tab. Editability and storage are independent concerns — the key is written via `set_api_key` and read back only as a boolean.
- The key is never written to SQLite, never written to a config file, never logged, never included in an exported log, and never sent to the frontend. `has_api_key` returns a boolean; there is no `get_api_key` command.
- All other settings live in the `settings` table in SQLite.
- Settings changes take effect without a restart.
- Provide an explicit **Clear API key** action.

---

# 22. Security

Never expose to the frontend:

- the API key or any credential
- absolute filesystem paths outside the registered project roots
- raw command strings assembled from anything other than saved project configuration

Never do:

- write to any path outside a registered project's `root_path` (section 9)
- execute any command not stored in `project_commands`
- allow the model to influence which command runs
- open a URL whose scheme is not `http` or `https`
- disable the Apply gate under any flag, build profile, or setting
- follow symlinks out of the project root when resolving edit paths
- send a denylisted file to a provider, under any setting, pin, or override (section 15)
- treat `.gitignore` as a security boundary
- trust a path returned by the discovery sidecar without re-validating it against `root_path`

Tauri capabilities must be scoped to the minimum: no broad `fs` scope, no `shell:execute` from the frontend. All filesystem and process work happens in Rust behind explicit commands.

---

# 23. Packaging and distribution

- Target Windows 10 1809+ and Windows 11, x64.
- Build an MSI via WiX, or an NSIS installer, from `tauri.conf.json`. Ship one, consistently.
- The installer must not require administrator rights unless per-machine installation is explicitly chosen.
- WebView2 is a runtime dependency. Use the evergreen bootstrapper so a machine without WebView2 still installs cleanly.
- Code signing is a project prerequisite, not an afterthought — an unsigned installer triggers SmartScreen on every user's machine. If no certificate is available, document the SmartScreen behaviour in the README and surface it in the handover.
- The installer must carry a version, publisher, and icon, and must uninstall cleanly, leaving `%APPDATA%/DevAssist` in place unless the user opts to remove data.
- The Probe sidecar ships inside the installer as a Tauri external binary, pinned to an exact version and verified by SHA-256 at build time. It is never downloaded at runtime. Its licence and attribution go in the `NOTICE` file shipped with the source and the installer, alongside every third-party frontend package — `react-diff-viewer-continued` (MIT), `streamdown` (Apache-2.0), `shiki` (MIT), and the shadcn/Radix tree.
- Ship the source code with a README covering prerequisites, `pnpm install`, `pnpm tauri dev`, `pnpm tauri build`, and the signing step.

---

# 24. Commands and checks

"Run available checks" means running these from the project root and reporting the actual output:

- `pnpm typecheck` — TypeScript, no emit (`tsc --noEmit`)
- `pnpm lint` — ESLint with `typescript-eslint` and `react-hooks`
- `cargo fmt --all --check` — Rust formatting
- `cargo clippy --all-targets -- -D warnings` — Rust lints
- `pnpm tauri build` — full bundle; only when the change could affect packaging, capabilities, or the Rust build
- `pnpm verify:sidecar` — confirms the Probe sidecar binary is present, executable, and reports the pinned version

Development:

- `pnpm tauri dev` — run the app with hot reload; watch this terminal for backend logs

After implementation, run `typecheck`, `lint`, `fmt`, and `clippy` at minimum. Add `tauri build` when `tauri.conf.json`, capabilities, or dependencies changed. Report exact command output; do not claim a check passed without running it.

## Do not write tests

**Do not add tests to this codebase.** Not unit tests, not integration tests, not
snapshot tests, not test fixtures, and not a test harness. This holds for every
phase and every module, including the security-sensitive ones.

Specifically:

- Do not create `#[cfg(test)]` modules, `#[test]` functions, or `tests/` directories.
- Do not create `*.test.ts`, `*.test.tsx`, `*.spec.ts`, or any Vitest file.
- Do not add a testing dependency — Vitest, Testing Library, `jsdom`, `tempfile`,
  `mockall`, or similar — to `package.json` or `Cargo.toml`.
- Do not add a `test` script, or a test step to CI.
- Do not offer to add tests, and do not describe an implementation as incomplete
  because it lacks them.

Verification is by the checks above — typecheck, lint, `fmt`, `clippy` — and by
running the application and following the steps in section 2 item 10.

If a change genuinely cannot be verified any other way, say so plainly and ask
before writing anything. Do not decide unilaterally that a particular area is
important enough to be the exception.

The consequence is accepted deliberately: the invariants in sections 9, 10, 11,
14, and 15 — path-escape rejection, the Apply gate, checkpoint and revert, the
budget ceilings, and the secret denylist — carry no automated proof. They are
held by code review and by the acceptance demonstration in `PLAN.md` section 11.

---

# 25. Accessibility — descoped

**Removed by decision D11, 24 August 2026.** WCAG 2.1 AA is not a requirement of this delivery. The client did not request it, and DevAssist is a single-operator desktop tool.

This section is retained as a numbered stub so that references to sections 1–26 elsewhere in this document, in `PLAN.md`, and in `prompts/` remain stable. Nothing in it is binding.

Two requirements that previously lived here have moved rather than died, because they are UI completeness rather than accessibility: empty, loading, and error states for every view, and the visual identity tokens — both now in section 20.

If accessibility is ever reinstated, restore from `AGENTS.md.bak` and reinstate `eslint-plugin-jsx-a11y` in section 24.

---

# 26. Code standards and final rule

Use TypeScript on the frontend and idiomatic Rust on the backend.

Prefer small functions, explicit types, centralised limits, typed results, and errors that carry their cause. Every limit and default in section 14 lives in exactly one constants module per side.

Avoid `any`, `unwrap()` in non-test code, unrelated refactors, over-engineering, long command handlers, mixed UI and business logic, and unrequested features.

When in doubt:

1. Keep it small.
2. Preserve the layer boundaries in section 4.
3. Never write to disk without a checkpoint.
4. Never apply without a click.
5. Never spend money without a guard.
6. Never send a file the denylist rejects.
7. Do not write tests. Section 24.
8. Ask a focused question if needed.
9. Save a prompt before coding.
10. Ask if it is good to execute.
11. Implement after confirmation.
12. Run available checks.
13. Share exact steps to run and verify by hand.
