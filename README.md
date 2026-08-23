# gpt-workflow-desktop

Tauri 2 + React + Vite + Tailwind + shadcn/ui desktop app scaffold.

## Stack

- **Shell**: Tauri 2 (Rust backend, WebView2 on Windows)
- **Frontend**: React 19 + TypeScript + Vite
- **Styling**: Tailwind CSS v4 + shadcn/ui (`new-york` style)
- **Database**: SQLite via `tauri-plugin-sql`, migrations run on startup
- **Secrets**: API key stored via the `keyring` crate — Windows Credential
  Manager on Windows, Keychain on macOS, Secret Service on Linux. The key
  value never crosses the IPC boundary to the frontend; only
  `set_api_key` / `has_api_key` / `clear_api_key` are exposed, and
  `has_api_key` returns a boolean, never the key itself.
- **IPC**: `get_app_info` is a typed round-trip command (Rust struct →
  TypeScript interface) demonstrating the command pattern used for
  everything else.

## Requirements (Windows)

- [Node.js](https://nodejs.org/) 20+
- [Rust](https://www.rust-lang.org/tools/install) (stable toolchain)
- [Microsoft C++ Build Tools](https://tauri.app/start/prerequisites/#windows) (Desktop development with C++ workload)
- WebView2 Runtime (preinstalled on most modern Windows systems)

## Setup

```sh
npm install
```

## Run (dev)

```sh
npm run tauri dev
```

## Build

```sh
npm run tauri build
```

## Exit criteria checklist

- [ ] App launches via `npm run tauri dev`
- [ ] The "launch count" setting increments and persists across a full app restart (SQLite)
- [ ] Entering an API key and clicking "Save key" stores it in Windows Credential Manager
      (verify via Control Panel → Credential Manager → Windows Credentials →
      look for `com.tawab.gptworkflowdesktop`)
- [ ] The API key value is never visible in the frontend/devtools — only a
      stored/not-stored status
- [ ] Clicking "Clear key" removes it from Credential Manager
