# Phase 2 — Chat, manual context, and the diff viewer

**Status:** awaiting approval
**Spec:** `AGENTS.md` §6 (`conversations`, `messages`, `context_rules`), §15 (denylist, pinned files), §16, §17, §19, §20 · `PLAN.md` §7 Phase 2, decision 15, M2
**Budget:** 11 h (Phase 2's remaining allocation after the shell) **+ 3 h pulled forward from Phase 3** for the diff viewer component. Phase 3 drops to 11 h. Totals unchanged.
**Exit (PLAN §7):** a real streaming conversation against a real key, with pinned files reaching the prompt. Plus: the diff panel renders a multi-file diff from a typed contract.
**Depends on:** Phase 1, app shell

---

## 1. Decisions made here

| # | Decision | Why |
| --- | --- | --- |
| C1 | Provider transport is **OpenAI Chat Completions** with `stream: true` and `stream_options.include_usage`. | It is the surface every "OpenAI-compatible" endpoint actually implements — OpenRouter, Azure, Ollama, LM Studio. The Responses API is not. §16's custom-base-URL promise depends on this. |
| C2 | Streaming is parsed as SSE in Rust (`reqwest` `stream` + `eventsource-stream`), deltas emitted as Tauri events. | §4: the UI never calls a provider. |
| C3 | The changeset JSON schema and structured output are **Phase 3**. Phase 2's system prompt asks for prose only. | Keeps this phase honest: nothing here can produce a changeset, so nothing here can be applied. |
| C4 | **The built-in secret denylist ships now**, as a pure pattern check on pin and on prompt assembly. | §15 says it applies unconditionally, including to pins. Shipping pinning without it would let a user pin `.env` and send it — risk R6. ~1 h. Phase 6 extends it with the heuristic rules; the pattern list lives in `context/denylist.rs` from today. |
| C5 | The diff viewer consumes a typed `FileDiff` contract and is fed by a fixture-free empty state until Phase 3's `get_changeset_diff` exists. | The user asked for the viewer now. Building the component against the contract Phase 3 will fill is cheaper than building it twice. |
| C6 | Cost readouts render nothing until Phase 7. | §17: never show a figure not derived from reported usage. `usage_events` rows are **written** from this phase on, so Phase 7 has history to sum. |

---

## 2. Backend

### W1 — Schema · 0.5 h

`migrations/0003_conversations.sql`: `conversations`, `messages` (§6 exactly; `role` CHECK in `system|user|assistant|tool_result`), `context_rules` (`kind` in `pin|exclude|deny`, `builtin`), `usage_events` (§6; `cost_usd REAL NULL`).

### W2 — Model layer · 3.5 h

`model/mod.rs`: `trait Provider { async fn list_models(&self) -> Result<Vec<String>>; async fn stream_chat(&self, req: ChatRequest, sink: impl Sink) -> Result<Usage>; }` — one trait, one implementation (`model/openai.rs`), per §16.

- Key read from `secrets` at request time; never held in a struct that could be logged.
- Retry on 429/5xx, exponential backoff, max 3. Never on 400. Provider error bodies surfaced verbatim (§16).
- `model/prompts/base.md` — the one system prompt file (§16). Phase 2's version: role, that DevLoop will later ask for structured changes, respond in prose, be brief.
- Prompt assembly per §16 order: base → project `instructions` → (schema: Phase 3) → resolved context → history → user message.
- `Usage { prompt, completion, cached, reasoning }` from the final SSE `usage` object → `usage_events` row with `cost_usd = NULL` (unpriced until Phase 7).

### W3 — Context (manual) · 2 h

`context/mod.rs` with `denylist.rs` (C4: `.env*`, `*.pem|key|pfx|p12|keystore|jks`, `id_rsa|id_ed25519|id_ecdsa`, `*.secrets.json`, `secrets.*`, `credentials*`, `.npmrc|.pypirc|.netrc`, and the directory list `.git/ node_modules/ bin/ obj/ target/ dist/ .vs/ .idea/`) and `pins.rs`.

- `list_project_files(project_id, query)` — gitignore-aware walk with the `ignore` crate, capped at 5 000 entries, project-relative paths, substring match on `query`. Denylisted paths are returned **flagged**, not hidden, so the UI can say why they cannot be pinned.
- `add_context_rule` refuses a `pin` that the denylist matches, with code `denylisted` and the pattern in the message.
- `resolve_context(project_id)` — Phase 2 version: pinned files, denylist re-checked, each read and token-counted (chars/4 — Phase 7 may replace), stopped at `MAX_CONTEXT_FILES` / `MAX_CONTEXT_TOKENS`, dropping whole files lowest-pinned-last. Writes `context_selections` rows — **this table is added here** (§6) because "why didn't the model see this" starts being askable in this phase.

### W4 — Chat commands and events · 2 h

§19: `list_conversations`, `get_conversation`, `create_conversation`, `archive_conversation`, `send_message` (persists the user row, resolves context, spawns the stream on tokio, returns the assistant message id immediately), `cancel_message` (a `CancellationToken` per in-flight message in managed state), `preview_context`, `get_context_selection`, `add/remove/list_context_rule`, `list_project_files`, `get_usage_summary` (returns token totals; dollars null).

Events: `message:delta {messageId, text}`, `message:complete {messageId, usage}`, `message:error {messageId, code, message}`, `context:resolved {messageId, files}`, `usage:updated`.

Model list: `list_models` command hitting `GET {base}/models`; failure degrades to free text with the provider's message shown.

---

## 3. Frontend

### W5 — Transcript and composer · 2.5 h

`components/chat/`: `Transcript`, `MessageBubble` (user: right-weighted card; assistant: no bubble, full width — as in Claude/Codex), `StreamingMessage` (streamdown, accent caret while streaming), `ToolResultMessage` (collapsed by default; Phase 5 uses it for repair feedback), `Composer`.

Composer per §20: autosize textarea, **Ctrl+Enter sends, Shift+Enter newline** (and Enter alone inserts a newline — the client's mockup sent on Enter; §20 wins, and a code-heavy tool should not fire on Enter). Footer: model name (click → Settings), attempt-limit indicator reading `MAX_REPAIR_ATTEMPTS` from constants, a **Stop** button while streaming, and the cost slot left empty (C6). Disabled with a reason when: no project, no key ("Add an API key in Settings"), no model.

`useChatStore`: conversations, active id, messages, streaming state, `send`, `cancel`, `newConversation`. Event listeners registered once in the store, not per component.

Conversation title: first 60 chars of the first user message. Rail's Chats section becomes live; Ctrl+N works.

### W6 — Files tab · 1.5 h

The §20 Files tab, Phase 2 form: **Pinned** list (path, token count, unpin) with a running total against `MAX_CONTEXT_TOKENS`; a **Pin a file** search (cmdk-style filtered list over `list_project_files`, denylisted entries greyed with "protected — cannot be sent"); a **Last sent** section reading `get_context_selection` for the latest message: path, source badge (`pinned` only for now), tokens, and a visible **"1 file withheld"** notice when the denylist excluded something. The `discovery_enabled` switch from project settings is reflected as a one-line status.

### W7 — Diff viewer · 3 h (Phase 3 UI, pulled forward)

`components/diff/DiffPanel.tsx` + `FileDiffView.tsx`, on `react-diff-viewer-continued` + `shiki` (decision 15).

Contract (`src/lib/ipc.ts`, mirrored in Rust when Phase 3 lands):

```ts
interface FileDiff { path: string; op: "create"|"replace"|"patch"|"delete"; language: string;
                     oldText: string; newText: string; additions: number; deletions: number; }
interface ChangesetDiff { changesetId: number; summary: string; files: FileDiff[]; }
```

- Left: file list grouped by directory, `A/M/D` letter badge **and** colour, `+n −m` counts, keyboard navigable. Right: the diff, unified by default, split toggle, line numbers, wrap toggle, per-file collapse. Large-file guard: over 2 000 lines renders collapsed with "Show diff".
- Shiki initialised once with a pinned grammar set (`ts tsx js jsx json java xml html css yaml markdown rust csharp toml`), `github-dark-default` theme mapped onto decision-14 tokens. Highlighting off for files above 5 000 lines.
- Empty state until Phase 3: "No proposed change to review". Add a `?diffPreview` dev-only query flag that mounts a hardcoded three-file sample so the component is verifiable now; it is stripped by `import.meta.env.PROD`.
- The **changeset card** in the transcript and Apply/Reject are Phase 3; a `View diff` action on the card will select the Diff tab.

---

## 4. Out of scope

Structured changesets, validation, Apply/Reject, the changeset card (Phase 3). Any command execution (Phase 5). Discovery, symbol map, error-trace, Probe (Phase 6). Prices, dollar figures, budgets, log export (Phase 7).

---

## 5. Verification

1. Checks: typecheck, lint, fmt, clippy. `pnpm tauri build` too — `Cargo.toml` and capabilities change.
2. Settings → Provider: base URL, key, then the **model list** populates from `/models`. Point the base URL at a local OpenAI-compatible server if you have one; the list still works.
3. New chat, send "Summarise this project in three lines." — text streams token by token; Stop mid-stream leaves a partial assistant message marked *stopped*; a second send works.
4. Files tab: pin `README.md` and `package.json`; totals update. Try to pin `.env` (create one with `FAKE_SECRET=1`): refused, greyed, reason shown. Send a message; **Last sent** lists the two pins, and the `.env` never appears in `context_selections` as `included = 1` — check: `sqlite3 … "select path, included, excluded_reason from context_selections"`.
5. Kill the network mid-stream: the provider's own error appears in the transcript; the `messages` row is kept with what arrived.
6. `select * from usage_events` shows one row per completed call with non-null token counts and `cost_usd IS NULL`.
7. Open `http://localhost:1420/?diffPreview` in `pnpm tauri dev`: the Diff tab shows the sample — A/M/D badges, unified/split toggle, syntax colours, keyboard navigation between files.
