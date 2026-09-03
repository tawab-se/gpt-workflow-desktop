# DevAssist

Windows desktop tool that automates the loop between AI-assisted coding
iterations: **chat → proposed changeset → review → Apply → Git checkpoint →
build → start → smoke test → bounded auto-repair → Open App.**

Nothing is written to your project without an explicit click, and every run is
preceded by a recoverable checkpoint.

- `AGENTS.md` — the authoritative specification
- `PLAN.md` — phases, estimate, risks, acceptance
- `ARCHITECTURE.md` — module layout and which phase fills what
- `prompts/` — the implementation prompt behind each phase

## Status

**Phases 0–7 and the bounded agent enhancements are implemented.** Shell, projects, streaming chat, structured
changesets with the Apply gate, Git checkpoints and revert, the run loop
(build → start → test → bounded repair), and automatic file discovery via the
bundled Probe sidecar, cost/budgets/logs, hosted web search, and the V4 bounded
capability toolset and mode-specific comprehensive system prompts are present.
The V3 prompt architecture is present through Phase 6. Request assembly produces
a versioned typed bundle, explicit runtime contract, and content-safe audit
manifest (Phase 1); the prompt prose is a small stable core plus focused
per-mode task contracts — `core`, `interactive`, `proposal`, `repair`,
`reformat`, and `finalize` — with the current user request above project style
and safety, permissions, budgets, and the Apply gate on top (Phase 2); project
guidance and untrusted evidence are structured messages with content revisions
rather than appended system prose, and tool descriptions are authoritative
(Phase 3); every agent turn ends in a truthful runtime outcome with limit
finalization (Phase 4); long conversations are compacted deterministically into
a fact-only ledger (Phase 5); and logical prompt semantics are equivalent across
the OpenAI, Anthropic, and Custom transports with an observable safe manifest
(Phase 6). Packaging and clean-machine acceptance (Phase 8) follow.

Provider capability: OpenAI Responses and Anthropic get the full bounded local
tool loop plus native hosted web search. Custom Chat Completions gets the same
sequential local read, planning, user-input, and ephemeral proposal tools, but
not hosted web search. If a Custom endpoint rejects function tools, DevAssist
discloses the reduction and retries once with the existing proposal-only flow.
Hosted-search citations appear only when the provider natively supplies them. See `docs/prompt-evaluation.md`
for the provider parity matrix, the manual evaluation procedure, and accepted
provider-specific limitations.

Each phase's prompt in `prompts/` records what was built, what deviated from
the spec, and what was verified.

## Stack

- **Shell** Tauri 2 (Rust backend, system WebView)
- **Frontend** React 19 + TypeScript + Vite, Tailwind v4 + shadcn/ui, Zustand
- **Database** SQLite via `rusqlite`, migrations applied at startup
- **Secrets** the OS credential store via `keyring` — Credential Manager on
  Windows, Secret Service on Linux. The key value never crosses the IPC boundary
  to the frontend; only `set_api_key` / `has_api_key` / `clear_api_key` exist,
  and `has_api_key` returns a boolean.

## Prerequisites

Node 20+, pnpm 10+, and a stable Rust toolchain on every platform.

**Windows** (the delivery target) — [Microsoft C++ Build
Tools](https://tauri.app/start/prerequisites/#windows) with the "Desktop
development with C++" workload, and the WebView2 runtime, which is preinstalled
on most modern systems.

**Linux** (development) — the GTK and WebKit development packages. On Ubuntu
24.04:

```sh
sudo apt install -y \
  libwebkit2gtk-4.1-dev libglib2.0-dev libgtk-3-dev libsoup-3.0-dev \
  libjavascriptcoregtk-4.1-dev librsvg2-dev libxdo-dev \
  libayatana-appindicator3-dev libdbus-1-dev
```

`libdbus-1-dev` is required by the `keyring` Secret Service backend. Storing a
key at runtime also needs a secret service daemon (gnome-keyring or KWallet)
running.

## Setup

```sh
pnpm install
pnpm fetch:sidecar   # downloads the pinned Probe binary into src-tauri/binaries/
```

`fetch:sidecar` is required before the first Rust build: `tauri.conf.json`
declares Probe as an external binary, and the Rust build script resolves it for
the host target. The binaries (~60 MB each) are not committed; the pin and
their SHA-256 are in `scripts/sidecar.json`.

## Run

```sh
pnpm tauri dev
```

## Providers and agentic retrieval

DevAssist supports OpenAI and Anthropic directly, plus one Custom
OpenAI-compatible endpoint. Each provider keeps its API key in a separate OS
credential-store account, and models are selected from a dropdown populated by
bundled defaults and provider discovery.

On all tool-capable transports, DevAssist can list and inspect project paths,
search semantic blocks or deterministic exact text, inspect symbols, read
bounded file ranges, inspect read-only Git status and explicit-path diffs, and
retrieve persisted run diagnostics. It can also maintain a concise plan, ask
one focused question, report its remaining limits, and rehearse dependent edits
inside an ephemeral proposal workspace. Proposal reads are overlay-aware, but
the real project remains unchanged until Review diff → Apply. These tools cannot
execute commands, mutate Git, control the Runner, write project files, or bypass
the review-and-Apply gate. Exclusions and secret deny rules apply to every local result.

Custom provider settings offer Auto, Responses API, and Chat Completions transports.
OpenAI uses Responses and Anthropic uses Messages. Tool-capable Custom Chat
Completions endpoints use sequential local calls; endpoints that reject tools
receive one clearly disclosed proposal-only fallback. Hosted
web search is disabled by default because it sends queries to the provider and
may incur separate tool charges; when enabled, supported answers display
durable clickable source citations.

Agent rounds are bounded by calls, tokens, cost, and round limits. Interrupted
provider streams fail explicitly instead of being accepted as complete;
partial text remains visible, but failed or stopped assistant rows are not sent
back as valid history. Usage and run cost are committed before any paid
follow-up round.

## Build

```sh
pnpm tauri build
```

## Checks

`AGENTS.md` section 24 defines these. Run them before calling anything done.

```sh
pnpm typecheck                                      # tsc --noEmit
pnpm lint                                           # ESLint
cd src-tauri && cargo fmt --all --check             # Rust formatting
cd src-tauri && cargo clippy --all-targets -- -D warnings
```

`pnpm tauri build` is added when a change could affect packaging, capabilities,
or the Rust build. `pnpm verify:sidecar` confirms the pinned Probe binary is
present, executable, matches its SHA-256, and reports the pinned version; it
runs automatically before every `pnpm tauri build`.

**This project has no tests, by decision.** See `AGENTS.md` section 24. Do not
add them. Verification is the checks above plus manual execution against the
acceptance script in `PLAN.md` section 11.

## Discovery engine (Probe)

Automatic file discovery (`AGENTS.md` section 15) runs
[Probe](https://github.com/probelabs/probe) as a sidecar process — never
linked, never fetched at runtime. The pin lives in `scripts/sidecar.json`:

- **Bump the pin:** change `tag` and `version`, update each asset's
  `archiveSha256` from the release's `.sha256` files, run
  `pnpm fetch:sidecar --force`, then copy the printed binary SHA-256s into
  `binarySha256`. Re-check the CLI surface documented in
  `src-tauri/src/context/sidecar.rs` against the new tag's `--help` before
  shipping.
- **Missing or wrong binary:** the app still runs; discovery reports itself
  unavailable and messages use explicitly selected context files only. `pnpm tauri build`
  refuses to build until `verify:sidecar` passes.

Probe is Apache-2.0; see `NOTICE`.

## Prices and budgets

Costs (`AGENTS.md` section 17) come from `src-tauri/resources/model-prices.json`,
generated from LiteLLM's price list (MIT; see `NOTICE`) and bundled as a
resource. A model missing from the table is shown as **unpriced** — never
zero — and the budget ceilings cannot apply to it (a warning is logged).

- **Refresh without a rebuild:** drop a newer copy at `<data dir>/model-prices.json`
  (same shape) and restart; the override wins over the bundled file.
- **Regenerate the bundled table:** `node scripts/update-prices.mjs` (or pass a
  local path to a downloaded `model_prices_and_context_window.json`).

Budgets, timeouts, and context limits are edited in Settings → Limits (Basic
and Advanced tiers); every value is enforced by the run loop regardless of tier.

## Where things live

The database, rolling logs, and per-run output are under the app data
directory — `%APPDATA%/DevAssist` on Windows, `~/.local/share/DevAssist` on Linux.
The API key is not among them; it is in the OS credential store under service
`DevAssist`.
