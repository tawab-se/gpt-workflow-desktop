# DevAssist — Implementation Plan

Windows desktop tool that automates a GPT-assisted local development loop:
**chat → proposed changeset → review → Apply → checkpoint → build → start → smoke test → bounded auto-repair → Open App.**

`AGENTS.md` is the authoritative specification. Where the two documents disagree, `AGENTS.md` wins. This plan covers sequencing, effort, risk, and acceptance.

Status: **stack approved, open decisions closed, automatic file discovery included in scope.**

---

## 1. Executive summary

| | |
| --- | --- |
| Stack | Tauri 2 · Rust · React 19 + TypeScript · SQLite · Probe sidecar |
| Installer | ~20–27 MB MSI (Tauri ~11–15 MB + Probe sidecar ~9 MB) |
| Comparison | Electron equivalent would be ~120 MB+ |
| Core build | **150 h** |
| With docs, handover, and signing | **166 h** |
| Calendar | ~4 weeks full-time, or 6–7 weeks at 20–25 h/week |
| Milestones | 6, each independently demonstrable |

Automatic file discovery is included and accounts for 41 h of the total. It is built on a proven open-source engine rather than from scratch, which is the subject of section 4.

---

## 2. Confirmed decisions

These were open. They are now closed, and the plan is costed against them. Each is recorded here because the estimate moves if any is reopened.

| # | Decision | Resolution |
| --- | --- | --- |
| 1 | What "smoke test" means | A user-configured command that must exit 0, plus an optional HTTP readiness probe on `readiness_url` that must return < 400. **No browser automation, no DOM assertions, no screenshotting.** |
| 2 | Does every repair need its own Apply click | No. One Apply authorises the whole run — checkpoint, apply, build, start, test, and repairs up to the attempt limit. A per-project **Confirm each repair attempt** setting (default off) provides the stricter mode. |
| 3 | Staging model | Changesets are held in memory and in SQLite as `proposed`. Nothing is written to the working tree until Apply. The Git checkpoint is created immediately before the first write. |
| 4 | Providers at launch | OpenAI and Anthropic are native providers. Custom supports OpenAI-compatible endpoints such as Azure OpenAI, OpenRouter, Mistral, and local servers. Keys are isolated per provider and models are dropdown-only. |
| 5 | Code signing | The client supplies the certificate. 4 h is budgeted to integrate it. Without one, SmartScreen warns on every install and this is documented rather than solved. |
| 6 | Non-Git projects | Supported. `git init` is offered with consent; if declined, a file-snapshot checkpoint is used instead. |
| 7 | Automatic file discovery | **In scope.** Lexical and AST-based, using a bundled engine. No embeddings or vector database. Requests receive deterministic seed context; the V4 registry adds bounded exact path/text inspection, turn-local planning/input, and an ephemeral proposal overlay. The overlay cannot write the project; Review diff → Apply remains the only mutation gate. See section 4 and `prompts/v4-capability-toolset-and-proposal-workspace.md`. |
| 8 | Product name | **DevAssist.** Fixed in the bundle identifier `com.tawab.devloop`, the data directory, the keyring service, and the installer. The client's concept HTML used "DevAssist" and the repository directory remains `gpt-workflow-desktop`; neither is authoritative. |
| 9 | API key storage | The OS credential store via `keyring`, never SQLite. Cross-platform by crate: Credential Manager on Windows, Secret Service on Linux. Made user-editable through the Settings Provider tab — a plaintext settings row was considered and rejected. |
| 10 | Development platform | OS-touching layers (`exec`, paths, secrets) sit behind a `cfg` boundary: Linux for local development, Windows for delivery. Permitted by `AGENTS.md` section 3. A Windows machine is available for build, runtime test, and the section 11 acceptance demonstration. |
| 11 | Accessibility | **Descoped.** `AGENTS.md` section 25 removed; WCAG 2.1 AA is not a requirement. `eslint-plugin-jsx-a11y` dropped from the check list. Empty/loading/error states survive as UI completeness. Frees 4 h from Phase 8. |
| 12 | Settings surface | Tiered Basic/Advanced. All thirteen section 14 guards are enforced in the Runner; the Basic tier surfaces repair rounds, the two repair toggles, and both budget ceilings. |
| 13 | Cost visibility | Beyond the activity log the client asked for: a live conversation total in the composer and a per-run total on the stage tracker. They are moving from a flat subscription to metered API billing, and a ceiling they cannot see themselves approaching is a trap. |
| 16 | Testing | **No tests are written for this project.** No unit, integration, or snapshot tests; no test harness or testing dependency; no test step in CI. `AGENTS.md` section 24 states this as a binding rule. Verification is typecheck, lint, `fmt`, `clippy`, and manual execution against the section 11 acceptance script. The tradeoff is accepted knowingly: the Apply gate, path-escape rejection, checkpoint/revert, the budget ceilings, and the secret denylist carry no automated proof, so risks R1 and R6 rest entirely on code review and manual verification. |
| 15 | UI packages | Diff rendering taken from `react-diff-viewer-continued` (MIT, past 1.0, stable API); `streamdown` (Apache-2.0) for streaming markdown, chosen partly because it sanitises model output; `shiki` (MIT) for highlighting. The chat surface is **hand-built on shadcn** rather than adopting `assistant-ui` — the saving was ~5–8 h against an unfamiliar runtime abstraction and an `assistant-cloud` transitive dependency that sits badly against decision-3 scope. Net ~8 h off Phases 2 and 3. |
| 14 | Visual identity | Dark theme only, from the client's concept HTML — `#0d0f12` ground, `#7c5cff` accent — as Tailwind v4 theme tokens. The concept is a visual reference only; its multi-service status strip and three-tab panel are not functional requirements, per the client's own note. |
| 17 | Visual structure | **Vercel-style**, on the decision-14 palette. Geist Sans and Geist Mono bundled offline via `@fontsource-variable` (OFL-1.1) — no Google Fonts, no CDN. Flat surfaces separated by 1 px hairline borders rather than by background changes; no drop shadows except the dialog. Radii 6 px controls / 8 px cards / 10 px dialog. The accent is used only for primary actions and active indicators — everything else is grayscale. Rail rows 32 px, panel tab strip 36 px, top bar 44 px. Defined once as tokens in `index.css`; no component carries a literal colour. Palette per decision 14. |
| 18 | Manual context language | Project files chosen for one message are **selected context**, not attachments. The composer uses **Add context**, `@` opens the same project-file picker, and selected context clears only after an accepted send. Internally the IPC contract calls these `contextPaths`; stored selection source remains `pinned` to avoid a cosmetic schema migration. |

---

## 3. Why build rather than fork

Every existing open-source tool in this space falls into one of two families, and neither family fits.

**Family A — GUI shells wrapping agent CLIs.** cdesktop, OpenCovibe, Palot, OpenChamber, desktop-cc-gui. The agent owns the loop and writes files directly; the user approves individual tool calls. There is no changeset to review and no build/test/repair cycle. Adapting one means removing its core premise.

**Family B — engines with the right loop, wrong shape.**

| Project | Has | Disqualifier |
| --- | --- | --- |
| Plandex | Sandbox-then-apply, automatic debug retry | Requires PostgreSQL and a client-server deployment |
| Aider | `--test-cmd` / `--auto-test` repair loop, per-message cost tracking | Python runtime, terminal-only, applies edits by default |
| micro-agent | Test-driven retry | Scoped to single functions, not projects |

The client's specific pairing — **an explicit Apply gate on a reviewed changeset, followed by a bounded automated repair loop** — does not exist as a shippable product. The application layer is genuinely new work.

What is *not* new work is retrieval, packaging, edit formats, and price data. Those are solved problems and are harvested rather than rebuilt.

---

## 4. Automatic file discovery — the chosen engine

### The requirement

The model cannot edit a file it has not seen. Discovery decides what gets sent. It is the difference between a tool that works on the client's real repository and one that only works on a toy example.

It is also the largest single lever on API spend and the one place in the product where a credential can leave the machine without a human deciding so. Both are addressed in `AGENTS.md` section 15.

### The engine: Probe

**[probelabs/probe](https://github.com/probelabs/probe)** — an AI-oriented semantic code search engine written in Rust.

| Property | Value |
| --- | --- |
| Language | Rust |
| Licence | Apache-2.0 per `LICENSE` (see risk R7) |
| Approach | ripgrep-speed scanning + tree-sitter AST parsing, ranked with BM25 / TF-IDF |
| Index required | **None.** No embeddings, no vector database, no warm-up |
| Languages | Rust, Python, JS, TS, Go, C, C++, Java, Ruby, PHP, Swift, C#, Solidity, Crystal, Haskell, HTML, Markdown, YAML |
| Maturity | ~692 stars, 948 commits, releases through August 2026 |
| Windows binary | 9.5 MB zipped, official `x86_64-pc-windows-msvc` release asset |
| Library API | Published as `probe-code` on crates.io with a documented `perform_probe(SearchOptions)` entry point |

Probe provides all four primitives discovery needs, already built and already tested against large codebases:

- **`search`** — ranked retrieval returning whole semantic blocks, not line fragments
- **`extract`** — pull a complete function or class by file path and line number
- **`symbols`** — list functions, classes, and constants with line numbers, which is the symbol map
- **`query`** — AST-based structural matching

### Integration: sidecar, not library

Probe is bundled as a **Tauri sidecar binary** and invoked as a child process with JSON output. It is *not* linked as a crate. This is a deliberate and binding decision:

- The published crate declares its eighteen tree-sitter grammars and a CLI's worth of dependencies — `clap`, `arboard`, `turso`, `lsp-daemon`, `tokio`, `env_logger` — as **unconditional, not feature-gated**. Linking it drags all of that into the application binary.
- A sidecar can crash, hang, or be absent without taking DevAssist down. The architecture already degrades to manual file pinning, which is built in Phase 2 and always present.
- The sidecar version is pinned by exact tag and verified by SHA-256 at build time, independent of DevAssist's own dependency tree.
- Licence attribution stays cleanly separable in `NOTICE`.

Cost of the sidecar: **~9 MB on the installer.** That takes the MSI from roughly 11–15 MB to roughly 20–27 MB. Worth stating plainly to the client, because "lightweight" was their word — this is still around a fifth of an Electron build, and the tradeoff buys a retrieval engine that would otherwise be six weeks of work.

### What is built on top

Probe answers "what code matches this query." It does not answer "what should be in this prompt." That remaining layer is DevAssist's, and it is Phase 6:

1. **Query construction** — turn a user message, or a compiler error, into a search query
2. **Error-trace extraction** — parse build/test output for `path:line`, resolve, and extract those blocks; this is the highest-value mode and takes priority during repair
3. **Symbol map assembly** — trim Probe's symbol output to a token budget
4. **Precedence and assembly** — pinned → error-trace → changeset → search → symbol map, filled to `max_context_files` / `max_context_tokens`, dropping whole candidates only
5. **Determinism** — same message, same tree, same context set, so a failed run is reproducible
6. **The secret denylist** — unconditional, un-removable, applied even to pinned files, with visible reporting of what was withheld
7. **Path re-validation** — every path the sidecar returns is re-canonicalised against `root_path`; the engine is trusted for ranking and never for path safety
8. **Disclosure UI** — the Files tab shows every file, its source, its rank, and its token count, before and after each request

### What was rejected

| Option | Why not |
| --- | --- |
| Embeddings + `sqlite-vec` | Adds a recurring embedding cost, a cold-start index, and ships chunks of the client's proprietary code to a third party. Lexical + AST is sufficient at single-project scale. |
| Aider's PageRank repo map | Excellent algorithm, but it is Python and the port is the expensive part. Probe's BM25 ranking plus error-trace priority covers the same need for this product. |
| Unbounded model-driven retrieval | Request cost is unpredictable without controls. DevAssist permits only the post-Phase-8 bounded read-only tool loop, with per-round budget checks and hard round/call/token ceilings. |
| Linking `probe-code` as a crate | Unconditional dependency bloat, and a panic in the engine becomes a panic in the app. |
| `code2prompt_core` | MIT, Rust, good gitignore-aware traversal and token counting — but it packs a whole codebase into a prompt rather than ranking within it. Kept as a fallback reference, not a dependency. |

---

## 5. Harvest list

Beyond Probe, three components are taken rather than written:

| Component | Source | Licence | Saves |
| --- | --- | --- | --- |
| Search/replace-block edit format and validation prompts | Aider | Apache-2.0 | ~15 h |
| Tauri 2 WiX/MSI configuration for Windows | OpenCovibe | Apache-2.0 | ~8 h |
| Model price table | LiteLLM `model_prices_and_context_window.json` | MIT | ~6 h, and stays current |
| Diff rendering | `react-diff-viewer-continued` | MIT | ~6 h |
| Streaming markdown, with output sanitising | `streamdown` | Apache-2.0 | ~2 h |
| Syntax highlighting | `shiki` | MIT | counted above |

The edit-format work is a **port of the approach**, not the code — Aider is Python, DevAssist is Rust. All attributions go in `NOTICE`, shipped with both the source and the installer.

---

## 6. Architecture at a glance

```
┌──────────────────────────────────────────────────────┐
│  WebView (React 19 + TS + Tailwind + shadcn/ui)      │
│  chat · diff review · Files/Diff/Runs/Logs · settings│
└────────────────────────┬─────────────────────────────┘
                    Tauri IPC (typed commands + events)
┌────────────────────────┴─────────────────────────────┐
│  Rust backend                                        │
│                                                      │
│    Runner ── the run state machine                   │
│      ├── Context  ─── denylist, precedence, ranking  │
│      │      └── Probe sidecar (child process)        │
│      ├── Model    ─── provider HTTP, streaming       │
│      ├── Changeset ── validate, diff, apply          │
│      ├── Git      ─── checkpoint, revert             │
│      ├── Exec     ─── build / start / test           │
│      ├── Cost     ─── prices, budgets, guards        │
│      └── Store    ─── SQLite                         │
└──────────────────────────────────────────────────────┘
        ↓                              ↓
  Windows Credential Manager     %APPDATA%/DevAssist
        (API key only)          (db, run logs, sidecar)
```

The Context layer resolves and records deterministic seed context **before** dispatch. On supported providers, the Agent may request additional bounded read-only search/read results through Context; the Model transport never reads the filesystem itself.

---

## 7. Phase plan

Each phase ends in something demonstrable. No phase is "internal only."

### Phase 0 — Foundation · 12 h
Tauri 2 scaffold, React + Vite + Tailwind + shadcn, SQLite with migrations, typed IPC bridge, `keyring` integration, structured logging, CI running typecheck/clippy/tests.
**Exit:** app launches, writes and reads the database, stores and retrieves a key from the OS credential store.

**Revised from 8 h.** An existing scaffold covers roughly half the phase but conflicts with the spec: it uses `tauri-plugin-sql` with the webview issuing SQL directly, which violates sections 4, 20, and 22, and grants `sql:allow-execute` to the frontend. Replacing it with `rusqlite` behind typed commands is ~4 h of rework that was not in the original estimate. Offset exactly by the 4 h freed in Phase 8 by decision 11; the totals below are unchanged.

### Phase 1 — Projects and configuration · 10 h
Project registration by folder picker, Git detection, `git init` offer, per-stage command configuration (build/start/test) with shell, working directory, timeouts, readiness URL, environment variables. Command suggestion from `package.json` / `.csproj`, pre-filled and never auto-run. Per-project instructions and `app_url`.
**Exit:** two real projects registered with different toolchains; commands persist across restart.

### Phase 2 — Chat and manual context · 16 h
Provider trait with the OpenAI implementation, custom base URL, model list, streaming responses, conversation and message persistence, cancel. Manual file pinning through the Files tab — the fallback path that discovery later degrades to, built first on purpose.
**Exit:** a real streaming conversation against a real key, with pinned files reaching the prompt.

**Revised from 18 h** by decision 15 — `streamdown` supplies streaming markdown rendering. The chat shell itself is hand-built, so the saving is modest.

### Phase 3 — Changesets, diff, and the Apply gate · 14 h ⭐
Structured-output changeset schema, `serde` re-validation, the four ops, path-escape rejection, exact-once patch matching, all-or-nothing application, one free reformat retry. Diff generation with `similar`, per-file diff review UI, the changeset card, Apply and Reject.
**Exit:** model proposes a multi-file change; diff is correct; Reject leaves the tree byte-identical; Apply writes exactly what was shown.

**Revised from 20 h** by decision 15 — `react-diff-viewer-continued` replaces a hand-written diff renderer. Net of integration. The changeset validation logic, which is the risky half of this phase, is unchanged.

**Rebalanced, totals unchanged:** 3 h of this phase's diff-viewer work was delivered inside Phase 2 (`prompts/phase-2-chat-and-diff.md`), and 2.5 h of Phase 4's checkpoint creation was pulled forward into this phase (`prompts/phase-3-changesets.md` decision C3) because `AGENTS.md` section 8 forbids writing to disk without a checkpoint and this phase's exit requires Apply to write. Net 13.5 h delivered under this heading.

### Phase 4 — Git checkpoints and revert · 8 h
`git2` checkpoint commit before first write, unborn-HEAD and clean-tree handling, file-snapshot fallback for non-Git projects, revert with process kill and confirmation.
**Exit:** apply then revert restores the working tree exactly, in both a Git and a non-Git project.

**Rebalanced to 5.5 h:** checkpoint creation (Git commit, `HEAD` on a clean tree, initial commit on an unborn `HEAD`, the non-Git snapshot) shipped with Phase 3 (decision C3 there). Delivered here (`prompts/phase-4-revert.md`): revert for both project kinds, the confirmation flow, `runs.reverted_at`, the Revert action on the card, and the Runs tab. Process kill before revert is a marked insertion point for Phase 5, which is where processes first exist.

### Phase 5 — The run loop · 20 h ⭐
The state machine: checkpoint → apply → build → start → test → repair. Command execution via PowerShell with process-tree kill, interleaved stdout/stderr capture with source markers, timeouts, HTTP readiness probing, output truncation, repair feedback re-entering at the earliest failed stage, attempt ceiling, terminal states, live stage tracker UI, Open App button.
**Exit:** a deliberately broken build is repaired automatically within the attempt limit, and a genuinely unfixable one terminates cleanly at the ceiling with the tree recoverable.

**Delivered** (`prompts/phase-5-run-loop.md`): `exec/` and the full Runner machine, repair as `tool_result` rows, `stop_on_repeated_error` and `confirm_each_repair` (pause/resume surviving restart), cancel, the stage tracker and Open App. Budget checks stay a Phase 7 hook (`guards::before_dispatch`). Verified by the checks only — the live walkthrough needs a display and a key.

### Phase 6 — Automatic file discovery · 32 h ⭐
Probe sidecar bundling with pinned version and SHA verification, the Rust sidecar client with timeout and process-tree kill, query construction, symbol map assembly with token trimming, error-trace parsers per toolchain, precedence and assembly with deterministic ordering, the secret denylist, path re-validation, `context_selections` persistence, `preview_context`, and the Files tab disclosure UI with pin/exclude and withheld-file reporting.
**Exit:** on a real client repository, a request with no manually pinned files produces a correct multi-file change; a `.env` in the project never reaches a prompt and is visibly reported as withheld; discovery with the sidecar deleted degrades to pinned-only without failing.

**Delivered** (`prompts/phase-6-discovery.md`): Probe `v0.6.0-rc331` pinned in `scripts/sidecar.json` with `fetch:sidecar` / `verify:sidecar`, the sidecar client, query construction, error-trace parsers, the symbol map with a per-conversation fingerprint, section 15 precedence assembly recording every candidate, the heuristic denylist gate, the pinned-only fallback, and the full Files-tab disclosure. Verified by the checks; the walkthrough against the client repository (section 11 steps 4, 5, 9, 14) is the user's.

### Phase 7 — Cost, budgets, and logs · 10 h
Price table, per-request usage capture including cached and reasoning tokens, unpriced-model handling, run and daily budget enforcement checked *before* dispatch, context token accounting surfaced pre-send, the activity log with filters, `.jsonl` export, retention.
**Exit:** cost shown in-app reconciles against the provider dashboard for a full session; a run stops at its budget ceiling before spending past it.

**Delivered** (`prompts/phase-7-cost-and-logs.md`): the LiteLLM-derived price table as a bundled resource with a user-data override, cost at `usage_events` write time (unpriced = NULL), run and daily ceilings checked before dispatch with the once-a-day 80 % warning, the tiered Limits tab, cost in the Composer / tracker / Runs tab / log, and the Logs tab's filters, live tail, export, and retention. Reconciliation against the provider dashboard (section 11 step 15) is the user's walkthrough.

### Phase 8 — Polish and packaging · 10 h
Empty/loading/error states everywhere, WiX MSI with sidecar bundling, WebView2 evergreen bootstrapper, icons and metadata, clean install/uninstall, first-run experience.
**Exit:** clean-machine install and uninstall; every view has an empty, loading, and error state.

**Revised from 14 h** by decision 11 — the accessibility pass and the keyboard-only walkthrough are out of scope.

### Enhancement — Agentic retrieval and hosted web search · 30–38 h
OpenAI Responses transport, bounded read-only `search_project` / `read_project_files`
tool loop backed by Probe and the existing denylist, optional hosted web search with
durable citations, per-round cost enforcement, tool audit rows, and Chat Completions
fallback for compatible endpoints. No shell, Git, direct-write, generic MCP, or agent
CLI capability is added.

### Enhancement — V2 agent toolset · 25–32 h
Adds bounded `list_project_files`, `inspect_symbols`, read-only `get_git_context`,
and Store-backed `get_run_diagnostics` alongside the existing search/read/web/proposal
surface. Includes dynamic availability, duplicate suppression, provider parity, audit
migration, and simple Agent Activity summaries. Git access is status and explicit-path
diff only; no Git mutation, shell, Runner control, direct write, generic MCP, or agent
CLI capability is added. See `prompts/v2-agent-toolset.md`.

### Enhancement — Comprehensive system prompts · 8–12 h
Adds a production-oriented base operating contract plus focused changeset,
repair, and validation-reformat contracts. Rust selects typed prompt modes so
normal, repair, and reformat requests receive only relevant guidance, while
failure details remain concise structured `tool_result` data. See
`prompts/comprehensive-system-prompts.md`.

### Enhancement — V3 prompt architecture, Phase 1 · 5–7 h
Introduces the versioned `PromptBundle`, structured `RuntimeContract`, safe
prompt manifest, and one request-level tool registry shared by prompt assembly
and provider dispatch. The compatibility renderer deliberately preserves the
existing provider-visible prompt while later V3 phases remain unapproved. See
`prompts/v3-phase-1-prompt-bundle-and-runtime-contract.md`.

### Enhancement — V3 prompt architecture, Phase 2 · 4–6 h
Replaces the long generic prompt prose with a small stable core and focused
task contracts: `core.md`, `interactive.md`, `proposal.md`, `repair.md`,
`reformat.md`, and `finalize.md`, superseding `base.md` and `changeset.md`.
Each mode assembles core + its task contract, plus the proposal contract when
`propose_changeset` is available; limit finalization is proposal-free. The
instruction hierarchy is corrected so the current user request outranks project
style preferences, while safety, permissions, the denylist, budgets, and the
Apply gate stay above both. No tools, settings, UI, migrations, or dependencies
were added. See `prompts/v3-phase-2-lean-prompt-contracts.md`.

### Enhancement — V3 prompt architecture, Phase 3 · 5–7 h
Moves project guidance, outlines, repository content, Git data, diagnostics, and
web/tool results out of the system prompt into typed, ordered evidence messages
placed before the current user request, which stays last and distinct. Adds the
`PromptMessage`/`PromptAuthority` logical model and structured evidence envelopes
(`type`, `source`, `path`, `revision`, `lineRange`, `truncated`, `content`) with
revisions computed after safety checks. Rewrites the OpenAI Responses, Anthropic
Messages, and Custom Chat Completions renderers to keep core/task/runtime as
system instructions and carry guidance/evidence as ordered messages. Makes each
provider tool description authoritative (purpose, return fields, partial/error/
revision behavior, retry safety, mutation status) and keeps cross-tool rules in
the task contract. Adds request-local revision dedupe with an `already_in_context`
result. No content-bearing evidence is logged. No migration, setting, UI, or
dependency was added. See `prompts/v3-phase-3-evidence-and-tool-contracts.md`.

### Enhancement — V3 prompt architecture, Phase 4 · 5–7 h
Makes every agent turn end in a truthful runtime outcome (`AgentTurnOutcome`:
Responded, Proposed, LimitReached, ProviderFailed, Cancelled) and separates
intermediate retrieval narration from the durable answer with a round-scoped
sink — intermediate prose is discarded, never persisted or logged. Turns the
five safe ceilings (local tool-call, tool-result token, agent round, hosted
web-search, repeated protocol correction) into at most one finalization call
that uses `PromptMode::LimitFinalization`/`finalize.md`, exposes no tools,
carries the retained evidence plus compact limit data, records usage, enforces
budgets first, and never runs after cancellation, missing credentials, provider
failure, or budget rejection; otherwise it returns a deterministic limit error.
Adds stable tool-failure codes with recovery hints. Applies identically to the
Responses and Anthropic loops; Custom Chat Completions keeps its single-call
behavior. Adds outcome and limit kind to audit data. No migration, setting, UI,
or dependency was added. See
`prompts/v3-phase-4-agent-completion-and-failure-handling.md`.

### Enhancement — V3 prompt architecture, Phase 5 · 6–9 h
Bounds long-conversation history deterministically and locally in a new
`model/history.rs`, with no summarization model call, embeddings, memory store,
background summarization, new context table, or new setting. A typed
`HistoryPolicy` derived from the `max_context_tokens` guard sets the history
budget; older state is compacted into a ledger built only from authoritative
Store facts (changeset id/summary/status/origin/attempt/paths and run
id/status/failed-stage/attempts/cost, plus bounded older user-request
excerpts), while the newest complete messages are kept verbatim within budget
and active repair/reformat feedback, current evidence, and the current message
stay outside compaction. Selection is deterministic (newest→oldest to budget,
floor honoured when it fits, changesets flattened once, tie-break by id), a
historical file statement never overrides current Phase 3 evidence, and
mandatory current material over budget fails before dispatch with a
`context_budget_exceeded` error and no spend. The safe manifest gains
content-free history-disclosure counts and the cutoff id. No migration or
setting was added. See `prompts/v3-phase-5-conversation-context-lifecycle.md`.

### Enhancement — V3 prompt architecture, Phase 6 · 4–6 h
Finishes V3 by verifying semantic parity across the OpenAI Responses, Anthropic
Messages, and Custom Chat Completions transports and making the harness
measurable and safe to release — it adds no capabilities. Finalizes
`PromptManifest` with a provider **renderer version**, logical message counts by
kind, agent/web availability, and reduced-capability flags alongside the
existing version/mode/section/history/tool/token fields; fixes cost estimation
to count the rendered logical evidence messages; and confirms the
provider-parameter policy (defaults for reasoning/verbosity, cache-friendly
stable prefixes, provider-reported cached tokens, parity errors block dispatch).
Adds `docs/prompt-evaluation.md` — the parity matrix, the manual worksheet, the
20 required scenarios, the procedure, and the rollout/rollback and accepted-
limitations record. No migration, panel, external service, or dependency added.
The manual provider matrix and Windows packaging remain pending real
credentials/hardware and are documented as such; V3 is not accepted on static
checks alone. See
`prompts/v3-phase-6-provider-parity-observability-and-evaluation.md`.

### V3 delivery status
Phases 1–6 of the V3 prompt architecture are implemented and pass the static
checks and Linux production build. Remaining before client release: the manual
provider evaluation matrix on OpenAI and Anthropic (core subset 1–8, 12–14, 17,
19), Custom smoke tests against a known compatible endpoint, and the Windows
packaging subset — all pending real provider credentials and Windows hardware,
tracked in `docs/prompt-evaluation.md`.

### QA and buffer · 18 h
Manual verification across at least two real repositories and toolchains, plus the adversarial cases — malformed edits, oscillating repairs, orphaned dev servers, denylisted pins, sidecar failure, symlink escapes.

**No automated tests** (decision 16). Every invariant is verified by hand against the acceptance script in section 11. The hours are unchanged: what is saved on writing tests is spent on repeating manual checks each time a phase lands.

### Documentation and handover · 12 h
README, build and signing instructions, architecture notes, configuration guide, a recorded walkthrough.

### Code signing · 4 h
Certificate integration into the build, timestamping, verification on a clean machine. Assumes the client provides the certificate.

---

## 8. Estimate

| Phase | Hours |
| --- | --- |
| 0 — Foundation | 12 |
| 1 — Projects and configuration | 10 |
| 2 — Chat and manual context | 16 |
| 3 — Changesets, diff, Apply gate ⭐ | 14 |
| 4 — Git checkpoints and revert | 8 |
| 5 — The run loop ⭐ | 20 |
| 6 — Automatic file discovery ⭐ | 32 |
| 7 — Cost, budgets, and logs | 10 |
| 8 — Polish and packaging | 10 |
| QA and buffer | 18 |
| **Core total** | **150** |
| Documentation and handover | 12 |
| Code signing | 4 |
| **Full total** | **166** |

**On discovery's cost.** Built from scratch — wiring tree-sitter grammars per language, implementing BM25 ranking, and writing block extraction — the same feature set is 48–55 h. Using Probe brings it to 32 h and removes the riskiest, least predictable work. Net saving roughly 16–20 h, and a much narrower failure surface.

**Calendar.** 150 h is about 4 weeks full-time or 6–7 weeks at 20–25 h/week. Phases 3, 5, and 6 are the product; the rest is scaffolding around them.

---

## 9. Milestones

Each is demonstrable and suitable as a payment stage.

| # | Milestone | Phases | Hours | What the client sees |
| --- | --- | --- | --- | --- |
| M1 | Shell and projects | 0–1 | 22 | App runs; their real projects registered and configured |
| M2 | Working chat | 2 | 16 | Real streaming conversation with their key and their files |
| M3 | Review and Apply | 3–4 | 22 | Reviewable diff, the Apply gate, checkpoint and revert |
| M4 | The automated loop | 5 | 20 | Broken build fixed automatically, bounded and recoverable |
| M5 | Automatic context | 6 | 32 | Asks for a change without naming a file; correct edit comes back |
| M6 | Shippable | 7–8 + QA | 38 | Signed installer, costs, logs, clean machine |
| | **Total** | | **150** | |

M3, M4, and M5 are the ones worth watching. Everything before M3 is plumbing; everything after M5 is finishing.

---

## 10. Risk register

| # | Risk | Impact | Likelihood | Mitigation |
| --- | --- | --- | --- | --- |
| R1 | Model returns malformed or non-matching edits | High | High | Exact-once match validation, all-or-nothing apply, one free reformat retry, `no_match` surfaced rather than guessed |
| R2 | Whole-file rewrites blow the budget | Med | High | Prompt guidance favouring `patch`, per-run budget checked before dispatch, cost visible per request |
| R3 | Repair loop oscillates between two failures | Med | Med | Attempt ceiling, budget ceiling, failure-signature comparison across attempts, clean terminal state |
| R4 | Orphaned dev server from the start stage | Med | Med | Process-tree kill, port checks, kill before revert |
| R5 | Build output floods the context | Med | High | Truncation to `max_excerpt_chars` with error-matched line selection |
| R6 | **Discovery leaks a secret into a prompt** | **High** | Med | Unconditional denylist that outranks user pins, path re-validation, visible withheld-file reporting, dedicated test fixtures |
| R7 | Probe licence inconsistency — `LICENSE` says Apache-2.0, `Cargo.toml` says MIT | Low | Certain | Both are permissive. Attribute under Apache-2.0, the stricter reading, in `NOTICE`. Raise upstream for clarification. No delivery blocker. |
| R8 | Probe has no stable 1.0 — current releases are `v0.6.0-rc*` | Med | Med | Pin an exact tag, vendor the binary into the repo, verify by SHA-256, never fetch at runtime. The manual-pinning path from Phase 2 is a permanent fallback, so upstream abandonment degrades the product rather than breaking it |
| R9 | Sidecar adds ~9 MB against a "lightweight" brief | Low | Certain | State it up front. ~20–27 MB total, versus ~120 MB for Electron |
| R10 | Discovery ranks poorly on an unusual codebase | Med | Med | Phase 6 is validated against the client's real repository, not a fixture; pin/exclude always available; discovery can be switched off per project |
| R11 | Context grows silently, raising per-request cost | Med | Med | Token count of the resolved set shown before send, recorded per request, and treated as a defect when it rises |
| R12 | WebView2 absent on the target machine | Low | Low | Evergreen bootstrapper in the installer |
| R13 | SmartScreen warnings on an unsigned build | Med | Low | Client-supplied certificate, budgeted at 4 h |
| R14 | Scope creep toward an IDE | High | Med | `AGENTS.md` section 3 is an explicit out-of-scope list and is the reference for any change request |

---

## 11. Acceptance demonstration

Run on a clean Windows machine, from the signed installer, against a real project. This doubles as the contractual definition of done.

1. Install from the MSI without administrator rights; app launches.
2. Enter an API key. Verify it appears in Windows Credential Manager, and appears in no file under `%APPDATA%/DevAssist` and no database row.
3. Register two projects with different toolchains. Configure build, start, and test commands for each.
4. Ask for a change **without naming any file**. Confirm the Files tab shows the discovered set with sources, ranks, and token counts before send.
5. Place a `.env` containing a fake secret in the project. Confirm it never appears in any prompt, is reported as withheld in the UI, and is logged as denied. Attempt to add it as context; confirm selection is refused.
6. Review the proposed diff. Click **Reject**. Confirm the working tree is byte-identical.
7. Ask again. Click **Apply**. Confirm a Git checkpoint commit is created before any file is written.
8. Watch build → start → test stream live with per-stage status and duration.
9. Introduce a deliberate compile error. Confirm the error-trace mode pulls the named file into the repair context, and the repair succeeds within the attempt limit.
10. Set the attempt limit to 1 against an unfixable failure. Confirm the run ends `attempts_exhausted` cleanly, with revert offered.
11. Set a low run budget. Confirm the run stops `budget_exceeded` **before** the call that would exceed it.
12. Click **Revert**. Confirm the working tree returns to its exact pre-Apply state and the dev server process is gone.
13. Click **Open App**. Confirm the configured URL opens in the default browser.
14. Delete the Probe sidecar binary. Confirm the app still runs, reports discovery unavailable, and works with manually selected context files.
15. Open the activity log. Confirm every step is present with token counts and costs, that totals reconcile against the provider dashboard, and that the API key appears nowhere in the export.
16. Uninstall. Confirm clean removal with `%APPDATA%/DevAssist` retained unless removal is chosen.

---

## 12. What happens first

1. **Access to one real client project**, used as the primary test fixture from Phase 1 onward. Building this against a toy repository is how you ship something that fails on contact with real code — and discovery in particular cannot be validated any other way.
2. **The signing certificate**, or written confirmation that the first delivery is unsigned.
3. **Phase 0 begins.** M1 demonstrated within the first week.

The client sees working software at six points, not one. If anything in the estimate is going to move, it will be visible at M3 or M5, with most of the budget still unspent.
