# DevLoop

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

**Phase 0 — Foundation.** The shell, database, credential storage, logging, IPC
bridge, and CI. Projects, chat, changesets, and the run loop follow in Phases
1–8.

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
```

## Run

```sh
pnpm tauri dev
```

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
or the Rust build. `pnpm verify:sidecar` arrives with Phase 6.

**This project has no tests, by decision.** See `AGENTS.md` section 24. Do not
add them. Verification is the checks above plus manual execution against the
acceptance script in `PLAN.md` section 11.

## Where things live

The database, rolling logs, and per-run output are under the app data
directory — `%APPDATA%/DevLoop` on Windows, `~/.local/share/DevLoop` on Linux.
The API key is not among them; it is in the OS credential store under service
`DevLoop`.
