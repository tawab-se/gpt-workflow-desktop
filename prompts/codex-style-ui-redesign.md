# Codex-style UI redesign

**Status:** implemented
**Touches:** `AGENTS.md` §§20, 24–26; `PLAN.md` decisions D14/D17; frontend shell, navigation, transcript, composer, agent activity, changeset/run cards, inspector tabs, settings chrome, and Zustand UI state
**Estimate:** 24–32 h (roughly 3–4 focused development days), including manual visual verification
**Backend impact:** none expected; preserve the current typed IPC contracts, SQLite persistence, provider behavior, Apply gate, and Runner

---

## 1. Objective

Redesign DevLoop's primary screen so it feels as calm, focused, and legible as the Codex desktop experience while remaining recognizably DevLoop.

The result should make the user's current task obvious at a glance:

1. choose a project and conversation;
2. describe the requested change in a prominent composer;
3. understand what the agent is searching or reading;
4. review a proposed changeset;
5. follow Apply, build, start, test, and repair progress;
6. inspect files, diffs, runs, and logs without losing the chat.

This is a product-specific adaptation, not a pixel-for-pixel copy. Keep DevLoop's dark palette, Geist fonts, explicit Apply gate, project/run concepts, and right-hand review inspector.

---

## 2. Current-state assessment

The current frontend already has the correct architectural pieces:

- a resizable rail, centre column, and right inspector in `AppShell`;
- separate Zustand stores with narrow selectors;
- assistant prose, tool activity, changesets, and run progress embedded in the transcript;
- Files, Diff, Runs, and Logs inspector tabs;
- shared shadcn/Radix primitives and central Tailwind tokens;
- complete empty/loading/error states in the major views.

The redesign should therefore reuse the existing components and data flow. The main problems are presentation and interaction hierarchy:

- the rail gives Projects and Chats equal half-height sections, making both feel busy and neither feel primary;
- the top bar always says `No conversation` and does not communicate the active task well;
- the transcript is visually uniform, so prose, retrieval activity, proposed work, and execution state compete for attention;
- the composer reads as a footer form rather than the primary action surface;
- agent activity is a flat list of small status lines rather than a coherent, expandable work trace;
- alerts, attachments, controls, and send actions stack vertically around the composer and consume too much height;
- the Diff inspector nests a 256 px file list inside an often 480 px panel, leaving too little room for code;
- unconditional auto-scroll prevents the user from reading earlier content during a stream.

---

## 3. Binding design decisions

| # | Decision | Outcome |
| --- | --- | --- |
| U1 | Keep the existing three-region architecture. | No routing rewrite and no new application shell framework. |
| U2 | Turn the left rail into a workspace-first sidebar. | Active project switcher at the top, one prominent New chat action, then the active project's conversation history. Other projects move into the switcher instead of occupying half the rail. |
| U3 | Keep navigation compact but not icon-only by default. | Expanded width 256 px; collapsed width remains 48 px; persisted width behavior continues to use the existing UI settings. |
| U4 | Make the centre column visually dominant. | Conversation content uses a readable 760–800 px measure, more vertical rhythm, and fewer container borders. |
| U5 | Use a Codex-style composed input surface. | One bordered card contains attachments, textarea, context/discovery status, voice/attach actions, model label, cost, and Send/Stop. It floats above the bottom with surrounding space instead of looking like a form footer. No drop shadow is added because D17 permits shadows only on dialogs. |
| U6 | Use the same Composer component in two modes. | `hero` mode is centred in the empty conversation; `docked` mode stays at the bottom after the first message. State and send behavior remain identical. |
| U7 | Present agent work as a collapsible activity trace. | One summary row shows current/completed state; expansion reveals ordered search/read/web calls, counts, durations, and failures. Never expose raw reasoning or local file contents. |
| U8 | Preserve assistant prose as an open document, not a bubble. | User messages remain compact right-aligned cards; assistant content remains full width with clearer markdown typography and a subtle identity/status header. |
| U9 | Keep changesets and run stages as the highest-salience transcript objects. | A stronger card header, file summary, status timeline, and persistent Apply/Reject/View diff action area; no action is moved outside the explicit proposal card. |
| U10 | Treat the right side as an inspector. | Compact icon+label tabs, contextual header, and an Expand/Collapse action. Expanded Diff mode receives enough width for file navigation plus code review. |
| U11 | Do not add frontend dependencies. | Existing React, Zustand, Radix/shadcn, Lucide, Streamdown, Shiki, and resizable panels are sufficient. |
| U12 | Do not change backend behavior as part of the redesign. | No migrations, commands, capabilities, provider changes, retrieval changes, or Runner changes unless an existing UI contract is found to be genuinely missing. |
| U13 | Preserve current keyboard behavior and shortcuts. | Enter/Ctrl+Enter send, Shift+Enter inserts a newline, `@` attaches a file, and existing rail/panel/settings shortcuts remain available. |
| U14 | Keep all current security invariants visible. | Denylist warnings, discovery fallback, budget warnings, Apply checkpoint explanation, cancellation, and Revert remain explicit. |

---

## 4. Target screen structure

```text
┌─────────────────────────────────────────────────────────────────────────────┐
│ sidebar toggle │ project / conversation              run state │ Open App  │
├────────────────┼───────────────────────────────────────┬─────────────────────┤
│ Project        │                                       │ Inspector           │
│ switcher       │  user request                         │ Files Diff Runs Logs│
│                │                                       │                     │
│ + New chat     │  agent activity ▸                     │ contextual content  │
│                │  assistant response                   │                     │
│ Recent chats   │                                       │                     │
│                │  proposed changes / run tracker       │                     │
│                │                                       │                     │
│                │      ┌─────────────────────────┐      │                     │
│ Settings       │      │ attachments / prompt    │      │                     │
│                │      │ tools · model · Send    │      │                     │
└────────────────┴──────┴─────────────────────────┴──────┴─────────────────────┘
```

At narrow window widths, collapse the sidebar first, then the inspector. Do not allow either side region to squeeze the centre below the existing minimum. The inspector remains directly recoverable from the top bar.

---

## 5. Work breakdown

### W1 — Visual foundation and shell · 3–4 h

- Refine the existing tokens in `src/index.css` without changing the approved palette:
  - add semantic tokens for sidebar, transcript measure, hover surface, activity line, and composer surface;
  - retain the 6/8/10 px radius rules and hairline separators;
  - standardize type sizes and line heights for chrome, prose, code metadata, and status labels.
- Update `AppShell` geometry:
  - default expanded rail target 256 px within the current persisted bounds;
  - central content remains flexible and never page-scrolls;
  - inspector gains a transient expanded state without persisting a surprising oversized width across restart.
- Add small shared presentation primitives only where repetition warrants them, such as `StatusDot`, `SectionHeader`, and `IconAction`.
- Do not add a second theme or literal colors inside components.

### W2 — Workspace sidebar and top bar · 4–5 h

- Replace the equal Projects/Chats split in `Rail` with:
  - active-project switcher/dropdown at the top;
  - primary New chat row directly below it;
  - one scrollable recent-conversations region;
  - Add project, Project settings, and App settings in predictable menu/footer locations.
- Reuse the existing project/conversation commands and confirmation dialogs.
- Preserve collapsed mode with tooltips and the active indicator.
- Simplify row visuals: remove always-visible card borders, use a single active surface, and reveal overflow actions on hover/focus.
- Make `TopBar` show the actual active conversation title, live run status when present, and existing Open App/panel/settings actions.
- Keep destructive bulk selection available but move it behind a compact Select action so it does not compete with everyday navigation.

### W3 — Transcript, empty state, and streaming behavior · 5–6 h

- Introduce a reusable `ConversationViewport` around `Transcript` with a 760–800 px readable measure.
- Give message types distinct hierarchy:
  - compact user card aligned right;
  - open assistant prose with improved Streamdown typography;
  - muted tool-result/repair feedback block;
  - high-salience changeset/run card.
- Memoize stable transcript rows so streaming one assistant message does not unnecessarily redraw every completed message.
- Replace forced auto-scroll with sticky-bottom behavior:
  - follow deltas only while the user is already near the bottom;
  - preserve reading position when the user scrolls upward;
  - show a `Jump to latest` control when new content arrives below the viewport.
- Improve the empty conversation:
  - clear product line such as `What do you want to change?`;
  - short explanation of review-before-Apply;
  - the real Composer rendered in `hero` mode, not a second fake input.
- Loading and error states remain local to the transcript rather than replacing the entire shell.

### W4 — Composer redesign · 5–6 h

- Refactor `Composer` into clear internal regions while retaining one public component:
  - alert/status shelf above the input only when needed;
  - attachment chips inside the surface and horizontally wrapping;
  - auto-growing textarea with a sensible maximum height;
  - attach and voice actions at bottom-left;
  - compact model/provider label, context state, token/cost summary, and Send/Stop at bottom-right.
- Keep settings discoverable without duplicating all configuration in the composer.
- Show agentic retrieval state clearly:
  - `Agent can search project` when active;
  - `Attached files only` when discovery is disabled/unavailable;
  - web search state only when enabled.
- Consolidate stacked budget/provider/discovery errors into compact dismissible status rows so the input retains space.
- Preserve `@` file attachment, dictation, disabled reasons, cancellation, and current send/newline behavior.

### W5 — Agent activity, changesets, and runs · 4–5 h

- Replace `AgentActivity`'s flat rows with `AgentActivityTrace`:
  - collapsed summary: current verb plus call count, e.g. `Explored project · 4 actions`;
  - running indicator while a call is active;
  - expandable ordered rows with tool icon, human label, result count, duration, and status;
  - compact visible failure/block reason where available;
  - web citations remain separate, visible source chips after the answer.
- Centralize agent-tool event subscription in a Zustand store or parent controller instead of opening two listeners per rendered assistant message.
- Restyle `ChangesetCard` without changing its semantics:
  - summary and state in the header;
  - concise changed-file rollup with additions/deletions;
  - invalid reasons remain prominent;
  - Apply is the sole primary action;
  - checkpoint/snapshot explanation stays directly under the actions.
- Make `StageTracker` read as a vertical run timeline with the active stage expanded and older completed stages compacted.
- Keep Stop, Open App, output expansion, cost, attempts, Revert, and terminal explanations available.

### W6 — Inspector, settings consistency, and responsive polish · 3–4 h

- Give `SidePanel` an inspector header with:
  - current tab title and relevant count/status;
  - collapse button;
  - expand/restore button for code-heavy Diff and Logs views.
- Restyle tabs as compact icon+label controls while retaining the fixed Files/Diff/Runs/Logs order and keyboard shortcuts.
- In Diff:
  - use a narrower collapsible file navigator in normal mode;
  - provide adequate code width in expanded mode;
  - retain unified/split, wrapping, Shiki guards, status, and line counts.
- Harmonize Files, Runs, and Logs toolbars so filter/actions align and empty states use the same spacing.
- Apply the same sidebar/surface hierarchy to SettingsShell without redesigning its forms or moving settings between product sections.
- Verify 900 px minimum-window behavior and common widths at 1280, 1440, and 1920 px.

### W7 — Verification and handoff · 2 h

- Run the repository's required checks:
  - `pnpm typecheck`
  - `pnpm lint`
  - `cargo fmt --all --check`
  - `cargo clippy --all-targets -- -D warnings`
- Do not add tests, snapshots, fixtures, or a test framework; `AGENTS.md` §24 explicitly prohibits them.
- Run `pnpm tauri dev` and perform the manual acceptance walkthrough in §7.
- Capture screenshots at the empty-chat, streaming, proposed-changeset, running, success, Diff-expanded, and settings states for review.

---

## 6. Expected file changes

Primary edits:

```text
src/index.css
src/components/layout/AppShell.tsx
src/components/layout/Rail.tsx
src/components/layout/RailProjectItem.tsx
src/components/layout/RailConversationItem.tsx
src/components/layout/TopBar.tsx
src/components/layout/CentreColumn.tsx
src/components/layout/SidePanel.tsx
src/components/chat/Transcript.tsx
src/components/chat/MessageBubble.tsx
src/components/chat/Composer.tsx
src/components/chat/AgentActivity.tsx
src/components/chat/ChangesetCard.tsx
src/components/runs/StageTracker.tsx
src/components/context/FilesTab.tsx
src/components/diff/DiffPanel.tsx
src/components/runs/RunsTab.tsx
src/components/logs/LogsTab.tsx
src/components/settings/SettingsShell.tsx
src/store/useLayoutStore.ts
src/lib/constants.ts
```

Likely additions:

```text
src/components/chat/ConversationViewport.tsx
src/components/chat/AgentActivityTrace.tsx
src/components/layout/InspectorHeader.tsx
src/components/ui/status-dot.tsx
src/store/useAgentActivityStore.ts
```

Do not touch Rust, migrations, Tauri capabilities, or provider/agent logic unless implementation discovers a concrete missing UI datum. If that happens, stop and amend this prompt before expanding scope.

---

## 7. Manual acceptance walkthrough

1. Launch with no projects. The shell is stable and the primary action to add a project is unmistakable.
2. Register two projects. Switch between them from the project switcher and confirm only the active project's chats are shown.
3. Create an empty conversation. The hero composer is centred and uses the same draft/attachment/send behavior as the docked composer.
4. Type a long prompt, attach several files with `@` and the attach button, remove one, and confirm the composer grows only to its maximum height.
5. Send with Enter and Ctrl+Enter; insert a newline with Shift+Enter. Confirm the composer moves to docked mode without losing state or focus unexpectedly.
6. During streaming, scroll upward. Confirm streaming does not force the viewport down and `Jump to latest` restores following.
7. Trigger project search/read activity. Confirm the compact trace updates live, expands cleanly, and does not reveal raw reasoning or file contents.
8. Trigger hosted web search. Confirm the trace identifies it and citations remain clickable through the validated opener.
9. Receive a valid changeset. Confirm Apply is visually primary, Reject and View diff are secondary, and nothing writes before Apply.
10. Expand the Diff inspector. Confirm the changed-file navigator and unified/split code view both remain usable at 1280 px and above.
11. Apply the changeset. Confirm checkpoint, apply, build, start, and test stages update in place; Stop remains accessible while running.
12. Exercise a repair and terminal failure. Confirm attempt/cost information, failure output, and Revert remain visible.
13. Complete a successful run. Confirm Open App appears in both the run card and top bar only when valid.
14. Collapse and restore the sidebar and inspector; restart the app and confirm persisted layout choices still hydrate correctly.
15. Open Provider, Limits, project commands, Files, Runs, and Logs. Confirm the new visual system is consistent and every view retains its empty/loading/error behavior.

---

## 8. Definition of done

- The interface has a clear Codex-like chat hierarchy without copying branding or removing DevLoop-specific controls.
- The active project, conversation, retrieval activity, proposal state, and run state are understandable without opening Settings or Logs.
- Chat remains usable while the inspector is open, and Diff has a practical expanded review mode.
- Streaming remains responsive and never steals the user's scroll position after they scroll away from the bottom.
- The Composer is the obvious primary interaction in both empty and active conversations.
- The explicit Apply gate, checkpoint explanation, budget visibility, discovery/denylist disclosures, cancellation, and Revert behavior remain intact.
- No new dependency, backend endpoint, filesystem access, shell capability, test suite, or out-of-scope feature is introduced.
- All required checks pass and the full walkthrough is completed manually.
