# App shell — main layout

**Status:** implemented
**Spec:** `AGENTS.md` §20 · `PLAN.md` decisions 14, 15 · the client's `DevAssist-Design-Concept.html` for column proportions
**Budget:** ~5 h, drawn from Phase 2's UI allocation (Phase 2 becomes 11 h backend + chat UI; total unchanged)
**Depends on:** Phase 1 (the rail lists projects)

---

## 1. What this is

The permanent frame everything else renders into: top bar, left rail, centre column, collapsible tabbed right panel. It ships with real projects in the rail and **empty states** everywhere else, so it is demonstrable before chat exists. §20 says a view without an empty state is incomplete; this prompt is mostly empty states, deliberately.

Reference layouts: the Codex desktop app and Claude Desktop — a narrow rail of threads on the left, a centred conversation column, a details pane on the right that can be dismissed. The client's concept has the same three columns at 236 / flexible / 510 px.

---

## 2. Visual direction — "Vercel style" on the decision-14 palette

Decision 14 fixed the palette (`#0d0f12` ground, `#7c5cff` accent). This prompt fixes the **structure**, taking Vercel's design language:

| Element | Rule |
| --- | --- |
| Type | **Geist Sans** for UI, **Geist Mono** for paths, commands, diffs, logs. Bundled via `@fontsource-variable/geist` + `@fontsource-variable/geist-mono` (OFL-1.1, offline — no Google Fonts; `csp` will be tightened in Phase 8). 13 px base in panels, 14 px in the transcript. |
| Surfaces | Flat. No drop shadows except the dialog overlay. Panels are separated by **1 px hairline borders** (`--border`), not by background changes. |
| Radii | 6 px controls, 8 px cards, 10 px dialog. Down from 10 px. |
| Accent | Sparingly: the primary button, the active rail item's left bar, focus ring, the streaming cursor. Everything else is grayscale. |
| Hover | Background shifts one step (`--muted`), 100 ms. No transforms. |
| Icons | lucide, 16 px, `strokeWidth 1.5`, `--muted-foreground` unless active. |
| Density | Rail rows 32 px. Panel tab strip 36 px. Top bar 44 px. |

Recorded on approval as **PLAN decision 17** ("visual structure: Vercel-style; palette per decision 14") and a line in `AGENTS.md` §20. The `index.css` tokens gain `--font-sans`, `--font-mono`, and the radius scale changes; no component gets a literal colour.

---

## 3. Layout

```
┌──────────────────────────────────────────────────────────────────────┐
│ TopBar 44px   [☰] Project name ▸ Conversation title      [Open App] [▤] [⚙] │
├────────────┬──────────────────────────────────────┬──────────────────┤
│ Rail 240px │ Centre (min 480px)                   │ Panel 480px      │
│            │                                      │ Files Diff Runs Logs │
│ PROJECTS   │   <empty: "Start a conversation">    │                  │
│  ▎OE Work… │                                      │  <empty per tab> │
│   Storybo… │                                      │                  │
│  + Add     │                                      │                  │
│            │                                      │                  │
│ CHATS      │                                      │                  │
│  Accounts… │                                      │                  │
│  + New     │  ┌──────────────────────────────┐    │                  │
│            │  │ Composer (disabled, hint)    │    │                  │
│ ⚙ Settings │  └──────────────────────────────┘    │                  │
└────────────┴──────────────────────────────────────┴──────────────────┘
```

- **Rail** collapses to 48 px icon strip (Ctrl+B). Projects section: each row is name + a one-line mono path truncated from the left; active row gets a 2 px accent bar; a `…` menu with *Settings*, *Open folder*, *Archive*. **Add project** opens Phase 1's dialog. Chats section lists conversations for the active project (empty until Phase 2, with "No conversations yet"). Bottom: Settings.
- **Centre** is where the transcript goes. Until Phase 2: one empty state — the project name, "Ask for a change and DevLoop will propose it as a reviewable diff. Nothing is written until you click Apply.", and a disabled composer with the hint "Chat arrives with the provider in Phase 2". If no project: "Add a project to begin" with the button.
- **Panel** toggles (Ctrl+.) and remembers its tab. Tabs are exactly §20's: **Files / Diff / Runs / Logs**. Each has an empty state: Files — "Files sent with the next message will appear here"; Diff — "No proposed change to review"; Runs — "No runs yet"; Logs — real, wired to `store::logs::recent` now via a `get_logs` command (§19) with a level filter, because Phase 0 already writes rows. Newest first, mono, level as a text badge (§20: never colour alone).
- **Resizable**: rail and panel widths drag via `react-resizable-panels`, within min/max, persisted.
- **Top bar**: hamburger (rail toggle), breadcrumb, then right-aligned: **Open App** (disabled with tooltip "Enabled after a successful run" — it becomes live in Phase 5; when enabled it calls `open_app_url`, which validates `http(s)` in Rust per §19), panel toggle, Settings gear.

Layout state — rail collapsed, panel open, panel tab, both widths — persists in the `settings` table under a `ui` group, debounced 300 ms. SQLite stays the source of truth (§6) and it costs nothing.

---

## 4. Keyboard

| Shortcut | Action |
| --- | --- |
| Ctrl+B | Toggle rail |
| Ctrl+. | Toggle panel |
| Ctrl+1–4 | Panel tab |
| Ctrl+N | New conversation (Phase 2) |
| Ctrl+, | Settings |
| Ctrl+Enter | Send (Phase 2, §20) |

One `useShortcuts` hook, one table. No shortcut fires while a dialog is open.

---

## 5. Components

`components/layout/`: `AppShell`, `TopBar`, `Rail`, `RailProjectItem`, `RailConversationItem`, `CentreColumn`, `SidePanel`, `EmptyState`. shadcn additions: `tabs`, `scroll-area`, `tooltip`, `dropdown-menu`, `separator`, `resizable`, `badge`, `textarea`, `switch`, `select`, `sheet`. `useLayoutStore` (Zustand) for chrome state; `useProjectStore` from Phase 1.

`get_logs(level?, limit)` is the one new IPC command; `open_app_url` is added now but only reachable when a run has succeeded.

---

## 6. Out of scope

Messages, streaming, the composer's behaviour, the changeset card, the diff viewer — all `prompts/phase-2-chat-and-diff.md`. Runs tab content (Phase 5). Files tab content (Phase 2 pinning). Log export and retention (Phase 7).

---

## 7. Verification

1. Checks: typecheck, lint, fmt, clippy.
2. `pnpm tauri dev`. Two projects in the rail; switching updates the breadcrumb and the empty state.
3. Ctrl+B collapses the rail to icons; tooltips name each project. Ctrl+. hides the panel. Drag the panel edge; quit; relaunch: same widths, same tab, same collapsed state.
4. Logs tab shows the Phase 0 audit rows, newest first; the level filter works.
5. Open App is disabled with its tooltip. Settings opens from the gear, the rail, and Ctrl+,.
6. Resize the window to 900 × 600 (the configured minimum): nothing overflows horizontally; the panel collapses first.

---

## 8. Deviations

Recorded rather than silently absorbed.

- **Phase 1 has not been built.** The client chose to run the shell before the
  project registry, so the rail's Projects section renders its empty state
  ("Add a project to begin") and **Add project** is present but disabled with
  the tooltip "Available after projects land in Phase 1". `store/useProjectStore.ts`
  is a typed placeholder — the `Project` shape and an empty array — so the rail
  compiles against the real thing rather than a stand-in that Phase 1 would
  have to unpick. No projects backend, table, or IPC command was added.
  Verification steps 2 and 3 ("two projects in the rail", "tooltips name each
  project") cannot be run until Phase 1 lands; the collapsed-rail tooltips are
  implemented and will name projects as soon as there are any.
- **`react-resizable-panels` v4** exports `Group` / `Panel` / `Separator`, not
  the `PanelGroup` / `PanelResizeHandle` pair the published shadcn `resizable`
  block still targets. `components/ui/resizable.tsx` is written against the v4
  API and re-exports the trio as `ResizableGroup` / `ResizablePanel` /
  `ResizableHandle`.
- **Widths persist on user interaction only.** The group reports pixel sizes on
  every frame of a drag; committing all of them would have rewritten the saved
  layout every time the window was resized. The store commits from
  `onLayoutChanged` when the library reports `isUserInteraction`, then debounces
  the write 300 ms.
- **`Ctrl+Enter` is not in `useShortcuts`.** It belongs to the composer, which
  is Phase 2. A global binding would fire it with the composer unfocused.
- **Phase 0's foundation check moved rather than died.** The app name, version,
  Tauri version, and launch count are in the Settings dialog's About block, and
  the version and launch count also sit under the composer, so a broken IPC
  bridge is visible without opening anything.
- **`sheet`, `switch`, and `select` primitives ship unused** except for
  `select`, which drives the Logs level filter. Section 5 of this prompt names
  all three; they are written and typechecked but no view needs the other two
  until Phases 2 and 7.
- **No tests**, per `AGENTS.md` section 24 and PLAN decision 16.
