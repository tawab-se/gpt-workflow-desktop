# OpenCovibe-inspired DevLoop UI redesign

**Status:** implemented
**Reference:** OpenCovibe's dense desktop-agent layout and interaction hierarchy, adapted rather than copied
**Touches:** frontend shell, navigation, transcript, composer, activity presentation, inspector, changeset/run cards, shared visual tokens, and frontend-only layout state
**Backend impact:** layout constants only (default rail width and persisted inspector tab validation)

---

## 1. Objective

Redesign DevLoop so it has the polished, information-rich feeling of OpenCovibe while remaining a substantially simpler product.

The primary experience must still be:

1. select a project and conversation;
2. describe a change;
3. see what context the agent searches or reads;
4. review the validated proposal;
5. click Apply explicitly;
6. follow checkpoint, apply, build, start, test, and repair;
7. inspect details without leaving the conversation.

The visual reference contributes these ideas:

- a narrow application navigation strip;
- a dedicated conversation sidebar;
- a dominant central transcript;
- an activity-oriented right inspector;
- compact, structured tool cards;
- a permanently anchored composer;
- dense information separated by spacing and hairline rules rather than large cards.

This is not a clone. Do not copy OpenCovibe branding, icons, text, source components, Svelte architecture, CLI integration, plugin surfaces, terminal, file editor, Teams, Memory, marketplace, or unrestricted agent permissions.

---

## 2. Product constraints

- Preserve the explicit Apply gate. No model-proposed file change is written before Apply.
- Preserve checkpoint, Revert, budget, denylist, cancellation, and bounded retrieval behavior.
- Keep React 19, Zustand, Tailwind v4, shadcn/Radix, Lucide, Streamdown, and Shiki.
- Do not add a UI framework or frontend dependency.
- Do not add routes or turn DevLoop into an IDE.
- Do not add a terminal, file editor, plugin marketplace, MCP surface, team dashboard, or remote web server.
- Do not change Rust, IPC contracts, SQLite schema, Tauri capabilities, provider transport, retrieval, or Runner behavior unless a concrete missing datum is discovered. Stop and amend this prompt before expanding scope.
- Preserve every empty, loading, error, success, warning, confirmation, disabled, and retry state already implemented.
- Preserve unrelated dirty-worktree changes.
- Do not add tests, fixtures, snapshots, test dependencies, or test scripts; `AGENTS.md` section 24 prohibits them.

---

## 3. Design direction

### 3.1 Character

The UI should feel:

- calm rather than decorative;
- technical without feeling like a terminal;
- dense but readable;
- transparent about agent activity;
- focused on the current task;
- safe when a proposal or run needs a decision.

### 3.2 Visual system

- Keep DevLoop's existing dark palette and purple primary accent. Borrow OpenCovibe's hierarchy, not its branding.
- Keep Geist Sans and Geist Mono bundled locally.
- Continue using flat surfaces, one-pixel borders, and the existing radius scale.
- Reduce the number of simultaneously visible bordered containers.
- Use the primary accent only for selection, focus, active work, and Apply/Send.
- Use green/red only for success/failure and amber only for genuine warning or pending-attention states.
- Tool types may have restrained icon tints, but do not turn every tool into a saturated badge.
- Raise low-contrast metadata enough to remain legible at normal Windows scaling.
- Standardize chrome at 12–13 px, transcript prose at 14 px, and code/tool metadata at 11–12 px.

### 3.3 Density

- Conversation rows: approximately 52–58 px with title, relative time, and a small stream/status indicator.
- Utility rail: 48 px.
- Expanded conversation pane: approximately 236–268 px inside the existing resizable left region.
- Top bar: 44 px.
- Inspector: existing resizable width, with an activity-friendly minimum of 300 px.
- Transcript measure: approximately 760–820 px.
- Composer remains visually substantial but should not consume more height than necessary.

---

## 4. Target application structure

```text
┌──────────────────────────────────────────────────────────────────────────────┐
│ utility/sidebar toggle │ project · conversation     model/run │ Open App    │
├──────┬─────────────────┼──────────────────────────────┬───────────────────────┤
│ logo │ project switch │                              │ Inspector             │
│      │                 │ user request                 │ Activity Files Diff   │
│ Chat │ Chats           │                              │ Runs Logs             │
│ Diff │ search          │ agent activity summary      │                       │
│ Runs │ conversation 1  │ assistant response          │ grouped turn/tool     │
│ Logs │ conversation 2  │                              │ activity or selected  │
│      │ conversation 3  │ proposal / live run         │ review surface        │
│      │                 │                              │                       │
│ gear │ archived/add   │ anchored composer            │                       │
└──────┴─────────────────┴──────────────────────────────┴───────────────────────┘
```

The narrow utility strip and conversation list together remain one logical `Rail` region, so the existing resizable-shell architecture and persisted width can remain.

At the minimum 900 px window width:

- the utility strip remains visible;
- the conversation pane may collapse;
- the inspector may close or use its existing expanded overlay behavior;
- the centre column must remain usable and must never be squeezed below its minimum.

Automatic width adaptations must not overwrite the user's persisted manual layout preference.

---

## 5. Interaction hierarchy

The following order must be visually obvious:

1. Composer / current user request
2. Proposed changes and Apply decision
3. Active run stage or terminal recovery action
4. Assistant answer
5. Agent retrieval activity
6. Historical navigation and diagnostic detail

The activity panel must never make search/read calls appear more important than a waiting Apply, failed run, or available Revert.

---

## 6. Work breakdown

### R1 — Shell and visual foundation

Refine `src/index.css`, shared constants, and `AppShell`:

- add only the semantic tokens needed for the new navigation strip, selected conversation, quiet tool surfaces, inspector toolbar, and composer focus state;
- keep colors centralized; components must not introduce literal colors;
- retain the resizable left, centre, and right regions;
- make the central transcript the dominant surface;
- ensure dividers align continuously across the top bar and regions;
- make hover, selected, active, disabled, and focus states consistent;
- avoid shadows outside dialogs;
- retain persisted manual rail/panel widths and open/collapsed states.

### R2 — Two-level workspace rail

Refactor `Rail` into two visually distinct internal regions.

#### Utility strip

- Display a compact DevLoop mark/monogram at the top using text/CSS or an existing asset; do not generate a new raster logo.
- Provide a small set of shortcuts only:
  - Chat: returns focus to the conversation surface;
  - Review: opens the Diff inspector;
  - Runs: opens the Runs inspector;
  - Logs: opens the Logs inspector;
  - Settings at the bottom.
- Indicate the active destination with a quiet accent bar/surface.
- Every icon must have a tooltip and accessible label.
- Do not add placeholder destinations.

#### Conversation pane

- Put the project switcher in a compact header.
- Add one clear New chat button.
- Add a lightweight client-side conversation search input; it filters only the already-loaded active-project list and requires no IPC change.
- Keep everyday rows visually clean: title, relative/short timestamp, active state, and stream indicator.
- Keep rename/archive actions in the existing row overflow menu.
- Keep bulk selection available behind the current Select affordance.
- Keep archived conversations restorable without turning archive management into a separate screen.
- Keep Add project and project settings discoverable in the project switcher/footer.
- Collapsed mode shows only the utility strip, not a miniature conversation list.

### R3 — Task-oriented top bar

Refine `TopBar` so it communicates the active task rather than acting as a generic toolbar:

- show project and current conversation title with truncation;
- show configured model as quiet metadata, not a large selector;
- show active run state with a small pulse and stage label when available;
- keep Open App prominent only when truthful and enabled;
- keep sidebar/inspector controls and settings accessible;
- do not add Fork, branch management, provider hot-switching, or other OpenCovibe-only actions;
- prevent the top bar from becoming taller or wrapping at normal widths.

### R4 — Transcript and message hierarchy

Refine `Transcript`, `MessageBubble`, `StreamingMessage`, and `ToolResultMessage`:

- maintain sticky-bottom behavior and Jump to latest;
- retain compact right-aligned user messages;
- render assistant responses as an open document with a compact DevLoop identity/status line;
- slightly tighten vertical rhythm between a response and its tool/proposal cards;
- distinguish repair feedback and system/tool results with a restrained inset surface;
- retain sanitized streaming Markdown, code rendering, citations, and memoized stable rows;
- never show hidden chain-of-thought or raw reasoning;
- do not make every message a bubble.

### R5 — OpenCovibe-style activity cards

Upgrade `AgentActivity` without changing agent behavior:

- collapsed summary examples:
  - `Searching project…` while active;
  - `Explored project · 4 actions` when complete;
  - `Activity needs attention · 1 failed` when blocked/failed;
- expansion reveals a compact ordered timeline;
- show tool icon, human label, file/result count when available, duration, and status;
- group repeated adjacent calls of the same type when doing so does not hide a failure;
- make failures and blocked calls visible without expanding raw payloads;
- keep web citations separate below the answer;
- use stable Zustand selectors and stable fallback references to avoid React `getSnapshot` loops;
- never expose full tool arguments, secret-denied contents, or raw file contents in the activity summary.

### R6 — Activity-first inspector

Add an `Activity` inspector tab while preserving Files, Diff, Runs, and Logs.

- `PANEL_TABS` order becomes Activity, Files, Diff, Runs, Logs.
- Activity is the default for a fresh layout; preserve a valid previously persisted tab.
- The Activity tab aggregates existing agent-tool calls for the active conversation by turn/message.
- Reuse `useAgentActivityStore`; do not create a second event subscription system.
- Each turn group shows request summary/title, action counts, status, and expandable ordered calls.
- Empty state: explain that project search, file reads, and web search will appear during a request.
- Loading and error states must be distinct.
- Tabs use compact icons; labels may collapse responsively when the inspector is narrow.
- Do not automatically steal the user's chosen inspector tab during streaming.
- A new validated proposal may continue opening Diff according to the existing approved UX behavior.
- The inspector header retains close and expand/restore actions.

### R7 — Composer refinement

Keep one Composer component in hero and docked modes:

- preserve controlled draft behavior and retain content/attachments on failed submission;
- keep alerts outside the main input surface but visually attached to it;
- keep attachment chips inside the composer;
- keep file attachment, dictation, context/retrieval state, optional web status, model, cost, Send, Stop, Sending, and Stopping;
- make the input surface slightly stronger than surrounding chrome, using border/focus rather than shadow;
- keep the action row compact and aligned;
- preserve `@` attachment behavior;
- preserve Enter to send and Shift+Enter for a newline as implemented;
- keep disabled reasons paired with a direct corrective action;
- do not add mode selectors, slash-command menus, skill pickers, or provider switching.

### R8 — Proposal and run emphasis

Restyle `ChangesetCard` and `StageTracker` so safety decisions dominate the interface:

- proposal header clearly states Proposed changes, validation state, and summary;
- show a concise file/addition/deletion rollup;
- keep Review changes, Apply, and Reject semantics unchanged;
- Apply remains the only primary action and includes the checkpoint/snapshot reassurance nearby;
- pending Apply/Reject states stay explicit and conflict-free;
- run tracker uses a compact vertical pipeline with checkpoint → apply → build → start → test → repair;
- active stage is expanded; completed stages compact;
- cost, attempts, output, cancel, terminal explanation, Open App, and Revert remain available;
- failures and recovery actions must be more prominent than ordinary tool activity;
- do not add auto-apply or implicit repair approval beyond existing settings.

### R9 — Inspector consistency

Polish Files, Diff, Runs, and Logs without changing their product scope:

- share toolbar height, spacing, empty-state measure, section labels, and row density;
- keep Files pin/exclude/denylist feedback visible;
- keep Diff review usable in normal width and excellent in expanded mode;
- keep Runs as the durable recovery home;
- keep Logs project-first and diagnostic payloads collapsed;
- make the selected item and actionable failure obvious;
- avoid nested heavy cards and excessive colored badges.

### R10 — Responsive and polish pass

- Verify at 900, 1024, 1280, 1440, and 1920 px widths.
- Verify Windows display scaling assumptions at 100% and 125% where practical.
- Ensure menus/dialogs remain inside the viewport.
- Ensure long project, conversation, model, path, and error strings truncate or wrap intentionally.
- Ensure loading indicators do not cause layout shift.
- Ensure disabled controls have a visible nearby explanation where the next action is otherwise unclear.
- Retain keyboard shortcuts and visible focus treatment.

---

## 7. Expected file changes

Primary edits:

```text
src/index.css
src/lib/constants.ts
src/store/useLayoutStore.ts
src/components/layout/AppShell.tsx
src/components/layout/Rail.tsx
src/components/layout/RailConversationItem.tsx
src/components/layout/TopBar.tsx
src/components/layout/CentreColumn.tsx
src/components/layout/SidePanel.tsx
src/components/chat/Transcript.tsx
src/components/chat/MessageBubble.tsx
src/components/chat/AgentActivity.tsx
src/components/chat/Composer.tsx
src/components/chat/ChangesetCard.tsx
src/components/runs/StageTracker.tsx
src/components/context/FilesTab.tsx
src/components/diff/DiffPanel.tsx
src/components/runs/RunsTab.tsx
src/components/logs/LogsTab.tsx
```

Likely additions:

```text
src/components/layout/UtilityRail.tsx
src/components/chat/ActivityPanel.tsx
src/components/ui/status-dot.tsx
```

Avoid additions when a small internal component is sufficient. Do not split files merely to imitate OpenCovibe's structure.

No Rust, migration, capability, or package dependency change is expected.

---

## 8. State and performance rules

- Zustand selectors must return stored primitives/references or use stable module-level fallbacks.
- Never return inline `[]`, `{}`, mapped arrays, filtered arrays, `Object.values`, or `new Set` directly from a selector without memoization/shallow stabilization.
- The Activity panel must not register one global listener per row or per render.
- Streaming deltas should update only the active message and necessary summaries.
- Conversation search stays local and memoized.
- Avoid rendering full logs, full diffs, or every historical tool detail eagerly.
- Preserve stale-request guards during project/conversation switching.

---

## 9. Manual acceptance walkthrough

1. Launch with no projects. The utility rail is stable and Add project remains the obvious next action.
2. Add two projects and switch between them. Only the active project's conversations and state appear.
3. Collapse and restore the conversation pane. The utility strip remains usable.
4. Create several conversations, filter them with search, rename/archive one, and restore it.
5. Start an empty conversation. The hero composer is central and the review-before-Apply promise is visible.
6. Type a long prompt, attach several files, remove one, and verify the composer grows only to its maximum.
7. Trigger a request with project search/read tools. Confirm both inline activity and the Activity inspector update without duplicate rows or render loops.
8. Scroll upward while streaming. Confirm position is preserved and Jump to latest works.
9. Trigger hosted web search. Confirm activity identifies web search and source citations remain separate/clickable.
10. Receive a valid changeset. Confirm the proposal visually outranks agent activity and Apply remains explicit.
11. Review a multi-file diff in normal and expanded inspector modes.
12. Apply the changeset. Confirm stage status, output, cost, attempts, Stop, and Open App behavior.
13. Exercise a failure/repair and a terminal failure. Confirm Revert and recovery explanation are prominent.
14. Open Files, Runs, and Logs and verify consistent loading, empty, error, and selected states.
15. Resize through the target widths and restart the app. Confirm manual layout choices hydrate without narrow-window adaptations corrupting persistence.
16. Confirm no new file editor, shell, terminal, marketplace, plugin, MCP, Teams, Memory, or unrestricted agent capability appears.

---

## 10. Required verification

Run and report actual results:

```text
pnpm typecheck
pnpm lint
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
```

Run `pnpm tauri dev` and complete the applicable manual walkthrough. Capture review screenshots for:

- empty project/conversation;
- active streaming with activity inspector;
- proposed changeset;
- active run;
- terminal failure/revert;
- expanded diff;
- narrow-window layout.

Do not run `pnpm tauri build` unless implementation unexpectedly changes packaging, capabilities, Rust, or dependencies.

---

## 11. Definition of done

- DevLoop visibly reflects the strongest parts of the OpenCovibe reference without copying its branding or expanding into its product scope.
- The utility strip, conversation pane, central chat, and activity-first inspector have a clear hierarchy.
- The interface remains approachable despite showing more agent transparency.
- A new user can identify where to type, what the agent is doing, what requires approval, and how to recover from failure.
- Agent activity is compact by default and detailed on demand.
- Proposed changes, Apply, active run state, failure, and Revert remain the highest-salience workflow elements.
- Current functionality, safety invariants, typed IPC boundaries, and durable state remain intact.
- No new frontend dependency, backend feature, test suite, or out-of-scope surface is introduced.
- Required checks pass and the manual walkthrough shows no blank screens, render loops, stale project data, lost drafts, or broken navigation.
