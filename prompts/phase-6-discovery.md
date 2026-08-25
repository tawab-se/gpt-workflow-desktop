# Phase 6 — Automatic file discovery

**Status:** implemented
**Spec:** `AGENTS.md` §4 (Context), §6 (`context_selections`, `context_rules`), §14 (`max_context_files`, `max_context_tokens`, `max_map_tokens`, `max_search_results`, `discovery_timeout_seconds`), §15 (the whole section), §16 (prompt order, "resolved before dispatch"), §19 (`preview_context`, `get_context_selection`; events `context:resolving`, `context:resolved`, `context:unavailable`), §20 (Files tab), §22, §23 (sidecar bundling), §24 (`pnpm verify:sidecar`) · `PLAN.md` §4 (the whole section), §7 Phase 6, decision 7, risks R6, R7, R8, R10, R11, milestone M5, §11 steps 4, 5, 9, 14
**Budget:** 32 h (PLAN §7, unchanged)
**Exit (PLAN §7):** on a real client repository, a request with no manually pinned files produces a correct multi-file change; a `.env` in the project never reaches a prompt and is visibly reported as withheld; discovery with the sidecar deleted degrades to pinned-only without failing.
**Depends on:** Phase 2 (pins, denylist, `context_selections`), Phase 5 (exec kill, the repair loop that consumes error-trace mode)

---

## 1. Decisions made here

| # | Decision | Why |
| --- | --- | --- |
| F1 | Probe is vendored at `src-tauri/binaries/probe-<target-triple>[.exe]`, pinned by **exact release tag** in `scripts/sidecar.json` (`{ tag, assets: { "x86_64-pc-windows-msvc": sha256, "x86_64-unknown-linux-gnu": sha256 } }`). `pnpm verify:sidecar` (§24) checks presence, executable bit, SHA-256, and that `probe --version` prints the pinned tag; `beforeBuildCommand` runs it. Never fetched at runtime. | §15, §23, risk R8. The tag current at implementation time is recorded in `sidecar.json`, not in this prompt, so the prompt does not go stale. Linux is vendored too because the development machine runs the loop; only Windows ships. |
| F2 | The sidecar is driven through **Phase 5's `exec` layer** (same spawn, same process-tree kill) with `discovery_timeout_seconds`, JSON output, `stdin` closed. Exact subcommands and flags (`search`, `extract`, the symbol listing, `--format json`, result caps) are **verified against the pinned tag's `--help` at implementation time** and recorded as doc comments in `context/sidecar.rs`. | §15 "exactly as in section 12". Probe is pre-1.0 (R8); pinning flags in a prompt written before the tag is chosen would be guessing. |
| F3 | **Query construction** (`context/query.rs`) is deterministic and local: identifiers from the message (camelCase and snake_case kept whole *and* split), quoted strings, path-like tokens, and file extensions; English stopwords and tokens under 3 chars dropped; deduplicated; ordered by first occurrence; capped at 12 terms. Repair queries add the failing stage's error lines' identifiers, error-trace paths first. | §15 "a query built from the user's message"; determinism is binding. |
| F4 | **Error-trace parsers** live in one module, `context/error_trace.rs`, one const table of patterns: `tsc` (`path(12,5): error TS…`, `path:12:5 - error`), Node stacks (`at … (path:12:5)`), `dotnet`/MSBuild (`path(12,5): error CS…`), `javac`/Maven (`path:[12,5]`), `rustc` (`--> path:12:5`), Python (`File "path", line 12`), Jest/Vitest (`● path`, `at path:12`), and a generic `path:line` fallback. Every hit is resolved to a project-relative path through `changeset::paths::resolve`; anything outside the root, under a denylisted directory, or non-existent is dropped and counted. | §15 mode 3 and PLAN §4 item 2. One table, per §13's "keep the list in one place". |
| F5 | The **symbol map** is built from Probe's symbol listing, one line per symbol (`path: kind name(signature)`), grouped by file, files ordered search-hits-first then path ascending, trimmed to `max_map_tokens` by dropping whole files from the end, and sent **whole or not at all**. It is sent on the first message of a conversation and whenever the project's file-set fingerprint (sorted relative paths + sizes, hashed) differs from the one stored on the conversation: `conversations.symbol_map_hash TEXT NULL` (migration `0009`). | §15 mode 1 and precedence rule 5. The fingerprint needs a home that survives a restart; §6 has no column for it — recorded as a deviation. |
| F6 | **Assembly** (`context/assemble.rs`) per §15's precedence, exactly: pinned → error-trace → changeset-under-repair → search rank → symbol map. Fill until `max_context_files` **or** `max_context_tokens` binds; never split a block; drop the lowest-ranked whole candidate and record it (`excluded_reason = over_limit`). Rank ties break on path ascending. Every candidate — included or not — becomes a `context_selections` row with `source`, `rank_score`, `token_count`, `included`, `excluded_reason`, `denylist_pattern`. | §15 Assembly and User control, verbatim. Recording the dropped ones is what makes "why didn't the model see this" answerable. |
| F7 | A **user exclusion beats everything**, including an error-trace hit; a pin beats a search rank but **never** beats the denylist. Both persist as `context_rules` (Phase 2's `pin`/`exclude`; `deny` for user-added patterns, built-ins not removable — already enforced by `builtin`). | §15 User control and the denylist's "including for pinned files". |
| F8 | The denylist gains the **heuristic** rules: `appsettings.*.json` is withheld when any string value has Shannon entropy ≥ 4.5 bits/char over ≥ 20 chars, or matches a connection-string / key pattern (`Server=`, `Password=`, `AccountKey=`, `sk-`, `AKIA`, `-----BEGIN`). The same heuristic is applied to *every* candidate as a second gate, not only to `appsettings`. Each withheld file is logged (`warn`, path + pattern) and reported in the UI. | §15's list names the `appsettings` heuristic; applying it everywhere costs nothing and closes the obvious gap (a `config.json` with a key in it). Silent omission and silent inclusion are both forbidden. |
| F9 | **Path re-validation**: every path the sidecar returns goes through `changeset::paths::resolve` before it is read. Trust it for ranking, never for safety. | §15, §22. |
| F10 | **Failure behaviour**: sidecar missing, non-zero exit, timeout, or unparseable JSON → `error` log with the cause, `context:unavailable { reason }` event, the composer shows "Discovery unavailable — pinned files only", and the request proceeds with pinned files. Discovery never blocks a message, an apply, or a run. `discovery_enabled = false` on the project skips the sidecar entirely with no notice. | §15 Failure behaviour. |
| F11 | `preview_context(project_id, draft)` runs full discovery on the draft message, debounced **800 ms after typing stops** in the Files tab, and only while the Files tab is visible; the result is shown but not recorded (no `context_selections` rows — those are written by `send_message`). The sidecar call is cancelled if a newer draft arrives. | §17: the token count of the resolved set is shown before send. A sidecar call per keystroke would be wasteful; a debounce and a visibility gate make it cheap. |
| F12 | Repair context (Phase 5 E7's list) becomes the §15 precedence: error-trace hits from the failed stage's excerpt at rank 2, the changeset's touched files at rank 3, then search on the repair query. The Runner, not the Model layer, calls Context (§4). | §15: "this mode has priority over the other two during repair". |

---

## 2. Backend

### W1 — Sidecar bundling and `verify:sidecar` · 3 h

`scripts/sidecar.json` (F1), `scripts/verify-sidecar.mjs` (Node, no dependencies), `package.json` script `verify:sidecar`, `tauri.conf.json` `bundle.externalBin: ["binaries/probe"]`, `beforeBuildCommand: "pnpm verify:sidecar && pnpm build"`. `NOTICE` gains Probe under Apache-2.0 (risk R7: the stricter reading). The binaries are committed (Git LFS is not assumed; ~10 MB each is acceptable and the pin is the point).

### W2 — Sidecar client · 3 h

`context/sidecar.rs`: `Sidecar::locate(app) -> Result<PathBuf, DiscoveryError>` (Tauri's resolved sidecar path; missing → `DiscoveryError::Missing`); `search(root, query, max_results)`, `extract(root, path, line)`, `symbols(root)` — each an `exec::spawn` with `discovery_timeout_seconds` and tree-kill on timeout (F2), JSON parsed with serde into DevLoop's own `Block { path, start_line, end_line, kind, name, text, score }`; every path re-validated (F9). `DiscoveryError::{Missing, Timeout, Exit { code, stderr }, Parse(String), PathEscape(String)}`.

### W3 — Query construction · 2 h

`context/query.rs` per F3, plus `repair_query(excerpt, error_paths)`.

### W4 — Search, extract, symbol wrappers · 3 h

`context/modes.rs`: `search_mode(root, query) -> Vec<Candidate>` (cap `max_search_results`), `extract_mode(root, &[PathLine]) -> Vec<Candidate>` (whole enclosing blocks; a path with no line → the whole file), `symbol_map(root, order) -> Option<SymbolMap>` (F5). `Candidate { path, source, rank_score, text, token_count, block: Option<(start, end)> }`.

### W5 — Error-trace parsers · 4 h

`context/error_trace.rs` per F4: `parse(excerpt, root) -> Vec<PathLine>` in first-seen order, deduplicated by path (lowest line kept), with a `dropped` count for anything that failed resolution. Exercised against captured real outputs from the client repository's toolchains during implementation and the samples kept as doc comments (not tests — decision 16).

### W6 — Symbol map · 3 h

Per F5: `context/symbol_map.rs`, the fingerprint, `conversations.symbol_map_hash` (migration `0009`), `store::conversations::{get_symbol_map_hash, set_symbol_map_hash}`.

### W7 — Assembly, precedence, determinism, selections · 5 h

`context/assemble.rs` per F6/F7: `resolve(ResolveRequest { root, project_id, message, mode: Chat | Repair { excerpt, touched_paths }, pins, excludes, limits }) -> ResolvedContext { files, rows, symbol_map, dropped, withheld, unavailable_reason }`. Phase 2's `pins::resolve_pinned` becomes the `discovery_enabled = false` path of the same function. `context_selections` rows for every candidate, with `source` in `pinned|search|error_trace|symbol_map|changeset` and `excluded_reason` in `denylisted|excluded_by_user|over_limit|path_escape|unavailable`.

Prompt assembly (§16): the symbol map is its own labelled block before the file blocks; each file block is labelled with its path and line range.

### W8 — Denylist heuristics and re-validation · 2 h

`context/denylist.rs` per F8: `heuristic_withhold(path, content) -> Option<&'static str>` with the pattern name (`high_entropy`, `connection_string`, `private_key_block`). Applied in `assemble` after the pattern denylist, to every candidate including pins. Withheld files → `warn` log with path and pattern, `context:resolved { withheld: [...] }`.

### W9 — Runner and chat integration, failure fallback · 2 h

`send_message` and `runner/repair.rs` call `context::assemble::resolve` (F12); both handle `unavailable_reason` per F10 (`context:unavailable`, proceed with pins). `preview_context` gains a `draft` argument and cancellation (F11). `discovery_timeout_seconds`, `max_context_files`, `max_context_tokens`, `max_map_tokens`, `max_search_results` join `GuardSettings` (Phase 5 W1's struct) and are read from settings.

---

## 3. Frontend

### W10 — Files tab disclosure · 4 h

The §20 Files tab in full: **Resolved set** (preview while composing — F11 — then the recorded set for the last message): rows with source badge (`pinned` / `search` / `error trace` / `symbol map` / `changeset`), rank, token count, an **exclude** control on every discovered row, **pin** on search rows; running total against `max_context_tokens`; the symbol map as one row with its token count; a **Dropped** disclosure listing over-limit candidates; a **Withheld** notice naming each denylisted file and its pattern (never hidden); a **Discovery unavailable** state with the reason and a Retry; the `discovery_enabled` switch state. Pinned and excluded rules persist via the existing `add/remove_context_rule`; a user-added `deny` pattern can be entered here (F7). Loading and empty states per §20.

`Composer`: the pre-send token readout (§17) from the preview; the "Discovery unavailable — pinned files only" notice (F10).

### W11 — Docs and `NOTICE` · 1 h

`NOTICE` (Probe, Apache-2.0), `ARCHITECTURE.md` (the full `context/` module, sidecar, migration 0009), `README.md` (`pnpm verify:sidecar`, how to bump the pin), `PLAN.md` §7 Phase 6 delivered, this file's section 6.

---

## 4. Out of scope

Everything in §15 "Not built": embeddings, vector search, PageRank over the symbol graph, LSP, cross-repository search, and **letting the model call discovery as a tool** — refuse if asked, citing §15. Cost of context in dollars (Phase 7 — token counts are shown now). Probe upgrades beyond the pinned tag.

---

## 5. Verification

Against the client's real repository (PLAN §12 item 1), not a fixture:

1. Checks: typecheck, lint, fmt, clippy, `pnpm verify:sidecar`, `pnpm tauri build --no-bundle`.
2. **No pins, correct change** (PLAN §11 step 4 / M5): unpin everything; ask for a change "without naming any file" — e.g. "make the login form show the server's error message". Before send, the Files tab shows the discovered set with sources, ranks, and token counts; after send, `context_selections` has one row per candidate with `included` and `excluded_reason` filled; the proposal touches the right files.
3. **Determinism**: send the same message twice against an unchanged tree; `context_selections` for both are identical in paths, order, and `included`.
4. **Symbol map**: first message of a new conversation includes it (`source = symbol_map`, one row, ≤ `max_map_tokens`); the second message does not; touch a file (add one) and the third does.
5. **`.env` never leaves** (PLAN §11 step 5): create `.env` with `FAKE_SECRET=1` and a `config.json` with `"apiKey": "sk-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"`; ask a question that would rank both. Both appear under **Withheld** with their pattern; neither has `included = 1`; the `warn` log rows name them; pinning `.env` is refused.
6. **Exclusion beats error trace**: exclude `src/x.ts`, break its build, Apply a change; the repair's context does not include `src/x.ts` (`excluded_reason = excluded_by_user`), and the Files tab says so.
7. **Error trace wins** (PLAN §11 step 9): with nothing pinned, break `src/services/auth.ts` on line 142; the repair context lists it with `source = error_trace`, rank 2, before any search hit, and the repair fixes it.
8. **Limits bind**: set `max_context_files = 3`; a broad request shows three included rows and the rest under **Dropped** with `over_limit`.
9. **Sidecar gone** (PLAN §11 step 14): delete the binary; send a message. `context:unavailable` fires, the composer shows the notice, the message goes out with pinned files only, the log has the error, nothing hangs. Restore the binary; the next message discovers again.
10. **Timeout**: `discovery_timeout_seconds = 1` on a large tree; the sidecar is killed (no orphan), fallback as in 9.
11. **Path safety**: symlink a directory inside the project to `/tmp`; nothing under it is ever included (`path_escape`), and the sidecar's own paths through it are dropped.
12. `NOTICE` names Probe, its tag, and Apache-2.0.

---

## 6. Deviations and what was actually run

Recorded rather than silently absorbed, per `AGENTS.md` §2.

Declared in advance (sections 1–3) and implemented as written:

- `conversations.symbol_map_hash` (F5) — beyond §6. Migration `0009`.
- `preview_context` gains `draft` and `conversation_id` arguments (F11) — §19 names the command, not its arguments. It is an `async` command, as is `send_message` now: discovery runs (and is recorded) before the request is assembled, so the command returns after resolution — `context:resolving` fires first so the UI can show it.
- The pinned tag is **`v0.6.0-rc331`** (`scripts/sidecar.json`); the exact subcommands, flags, and JSON shapes verified against it are the doc comment at the top of `context/sidecar.rs` (F2). `--version` prints `probe-code 0.6.0`, not the tag, so `verify:sidecar` checks the version string plus the SHA-256.

Found during implementation:

- **The binaries are not committed.** F1 assumed ~10 MB each; the extracted binaries are ~60 MB each (the 9.5 MB in PLAN §4 is the compressed archive). `src-tauri/binaries/` is gitignored; `pnpm fetch:sidecar` (dependency-free — Node's `zlib` reads both the tar.gz and the zip) downloads by the pinned tag, verifies the **archive** SHA-256 against `sidecar.json`, extracts, and verifies the **binary** SHA-256. `pnpm verify:sidecar` checks the binary only and runs in `beforeBuildCommand`. A fresh clone must run `fetch:sidecar` before the first Rust build, because `tauri-build` resolves `externalBin` for the host triple — documented in the README. Still never fetched at runtime (§15, §23).
- **`context_selections.excluded_reason` keeps Phase 2's vocabulary** (`user_excluded`, `denylisted`, `over_file_limit`, `over_token_limit`, `unreadable`) rather than the names section 2 W7 proposed. Migration `0004` put them in a `CHECK` constraint, which SQLite cannot alter without rebuilding the table; the existing five cover every case (`path_escape` records as `unreadable`; "unavailable" is a property of the resolution, not of a row, and travels on `context:unavailable`). The TypeScript union is unchanged.
- **`probe symbols` refuses a directory argument** ("Path is not a regular file"), so the symbol map passes explicit files: a gitignore-aware, denylist-filtered walk restricted to the languages Probe parses, search-hit files first, then path order, capped at 300 files and batched 80 per invocation (argv is finite).
- **The entropy rule is scoped to config-like files** (`json`, `yaml`, `toml`, `ini`, `env`, `properties`, `xml`, `txt`, and any `appsettings*` / `.env*` name); the connection-string and private-key-block rules apply to every candidate. F8 said "every candidate" for entropy too, but source files and lockfiles carry high-entropy hashes legitimately and would have been withheld with a false "secret" report — noise that trains the user to ignore the notice.
- **No regex crate.** Error-trace shapes (F4) are scanned by hand — tokens with a known source extension and a `:line`, `(line,col)`, `:[line,col]`, or `File "…", line N` shape; the toolchain table is the module's doc comment.
- **`context/discover.rs`** holds the store/settings glue (`DiscoveryInputs`, `symbol_map_due`, `record_resolution`) so the chat command and the Runner's repair path share one implementation without the Runner importing from `ipc/` (§4).
- **The preview runs on every draft pause, not only while the Files tab is visible** (F11 said visibility-gated). The Composer's pre-send token readout (§17) needs the preview regardless of which tab is open; the 800 ms debounce and superseding of stale calls keep it to one sidecar call per pause in typing.
- **Repair discovery uses the original request as the message** and `query::for_repair` leads with the error-trace paths' stems and the error lines' identifiers (F3/F12).
- **A pin beats the denylist nowhere**: pinned files pass through the same pattern and heuristic gates as discovered ones (§15 "including for pinned files"); a pinned `.env` shows under Withheld with its pattern.

Verified this session (Ubuntu, no display, no API key):

- `pnpm typecheck`, `pnpm lint`, `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `pnpm verify:sidecar` — all pass with zero warnings.
- `pnpm tauri build --no-bundle` — passed: `verify:sidecar ok` ran from `beforeBuildCommand`, `Finished release profile [optimized] target(s) in 55.87s`, exit code 0, and Tauri placed `probe` (60 MB) beside `target/release/devloop` — the bundled-path branch of `Sidecar::locate()` resolves in a built app.
- The pinned binary was exercised directly against this repository: `search "resolve pinned denylist"` returned ranked `function_item` blocks with `bm25_score`, `extract path:line` returned the enclosing function, `symbols` on two files returned 15 symbols — the JSON shapes `sidecar.rs` parses.

Not exercised this session: every step of section 5 that needs the app running against the client's repository and a key — the no-pins correct change, determinism across two sends, the symbol-map first/second/changed-file sequence, the `.env`/`config.json` withheld case through the UI, exclusion-beats-error-trace, error-trace-wins during repair, limits binding, the sidecar-deleted and timeout fallbacks, and the symlink escape. Those are the user's walkthrough; steps 2, 5, 9, and 11 are the ones that prove the phase's exit and risk R6.
