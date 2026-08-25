# UX — Settings windows, one-click import, message attachments

**Status:** implemented — code complete; typecheck, lint, fmt, clippy pass. Section 7 (deviations), the release build, and the doc updates (ARCHITECTURE/README/PLAN) are still to be written.
**Spec:** `AGENTS.md` §7 (registration, suggestions user-confirmable, `git init` with consent), §15 (user control, denylist), §16 (context resolved before dispatch), §19, §20 (settings modal, Files tab, composer), §21, §22 · `PLAN.md` decisions 12, 13, 17
**Budget:** 8 h (client change request, 25 August 2026 — outside the phase plan; drawn from the QA and buffer line)
**Exit:** Add project is one click to the folder picker; both settings surfaces are windows with a left nav; the Files tab has no pin controls; a message can carry attached files chosen from the composer, which reach the prompt whether discovery is on or off.
**Depends on:** Phases 1–7 (done)

---

## 1. Decisions made here

| # | Decision | Why |
| --- | --- | --- |
| U1 | Both settings surfaces become **in-app windows**: one shared `SettingsShell` (large overlay, ~`max-w-4xl` × `80vh`, left nav, scrolling content, sticky footer with Save / Cancel) rendered twice — **App Settings** (Provider · Limits · About) and **Project Settings** (General · Commands · Context · Danger). `SettingsDialog`, `ProjectSettingsSheet`, and `AddProjectDialog` are deleted. | The client asked for windows, not a tabbed dialog and a 420 px sheet. An in-app window keeps one webview and one set of stores; a native second window would need every store mirrored across webviews for no visible gain. Recorded as the interpretation; a native window is a later change if wanted. |
| U2 | **Add project is one click**: the rail button and the empty-state button call `useProjectStore.importProject()` → OS folder picker → `inspect_project_folder` → `create_project` (name = folder name, `initGit: false`) → the project is selected → **Project Settings opens on Commands, pre-filled with the detected commands** and, for a non-Git folder, the Git-init offer on General. Commands are saved only when the user clicks Save. | §7: suggestions must be user-editable and user-confirmable, and nothing runs until saved; `git init` needs consent. The one click registers; the window is the confirmation. |
| U3 | **`init_project_git(id)`** — a new command that runs `git init` on a registered project and sets `is_git = 1`, so the consent can be given after registration. | §7 offers Git at registration; with one-click import the offer has to come a moment later. One command beyond §19, recorded in section 6. |
| U4 | **Pins leave the UI.** The Files tab loses the "Pin a file" search and every pin/unpin control. Exclusions and deny patterns move to Project Settings → Context. The backend `pin` rule kind stays (dormant, no UI creates one) so nothing in `context/` changes shape. | The client's instruction. Keeping the rule kind avoids a migration and keeps §15's "pinned beats search" precedence available if pins return. |
| U5 | **Message attachments** replace pins as the user's manual control: a paperclip button in the composer opens a searchable picker over `list_project_files` (denylisted entries greyed with "protected — cannot be sent", multi-select); chosen files show as chips above the textarea; they are sent **with that message only** and cleared on send. Typing `@` at the start of a word in the textarea opens the same picker. | "Just like Codex": per-message, explicit, visible. |
| U6 | Attachments travel as `attachedPaths` on `send_message` and `preview_context` and are resolved at **precedence 1** (the slot §15 gives pins), recorded with `source = pinned`, and labelled **attached** in the UI. The denylist and the heuristic gate apply to them unchanged. | §15's precedence already has a slot for "files the user explicitly chose"; reusing it means no schema or assembly change. `context_selections` cannot say "attached" without a new source value and a CHECK rebuild — the label lives in the UI, recorded in section 6. |
| U7 | With discovery **off** for the project, the composer shows the attach button with the hint "Discovery is off — attach the files you want sent" and the Files tab says the same; with discovery on, the button is still there. | The client's stated case, without hiding the control when discovery is on. |
| U8 | The Files tab becomes disclosure-only: the resolved set for the draft (attachments first, labelled), exclude on discovered rows, dropped, withheld, discovery status, last sent. | §15 "always visible … source, rank, token count"; the controls that change *project* state now live in Project Settings → Context. |

---

## 2. Backend · 1.5 h

- `ipc/projects.rs`: `init_project_git(id)` (U3) — `projects::detect::git_init`, `store::projects::set_is_git`, audit `info`. Refused if already Git.
- `ipc/chat.rs`: `SendMessageInput.attached_paths: Vec<String>`; `preview_context(project_id, conversation_id, draft, attached_paths)`. Both pass `attachments` to `DiscoveryInputs::resolve`, which prepends them to `pins` (deduplicated) before `assemble::resolve` (U6). Paths are validated the same way pins are (resolve inside root, denylist, heuristic).
- `context/discover.rs`: `DiscoveryInputs::resolve` gains `attachments: &[String]`.

## 3. Frontend · 6 h

### W1 — Settings shell and App Settings · 1.5 h
`components/settings/SettingsShell.tsx` (nav list, section slot, footer), `components/settings/AppSettingsWindow.tsx` with sections **Provider** (base URL, model list / free text, key status + save/clear — existing behaviour), **Limits** (Basic / Advanced, defaults, resets — existing behaviour), **About** (version, Tauri, launches, data directory path, price-table source and model count via `get_app_info` gaining `dataDir` and `priceTable { source, models }`). `useLayoutStore.settingsOpen` gains a `section` so Ctrl+, opens Provider and the first-run banner opens Provider.

### W2 — Project Settings window · 1.5 h
`components/settings/ProjectSettingsWindow.tsx`: **General** (name, app URL, instructions, Git status with the **Initialise Git** button when not Git — U3), **Commands** (build/start/test: enabled, command, shell, working dir, timeout, readiness URL + timeout for start, env vars — existing `CommandSection`/`EnvVarsEditor` moved over; a "from package.json" note when pre-filled), **Context** (discovery switch, exclusions list with remove, deny patterns with add/remove, built-ins shown read-only), **Danger** (archive with confirmation). One dirty-tracked Save for General + Commands + discovery switch; rule edits apply immediately (they already do). `useLayoutStore.projectSettingsOpenId` gains `section` and `prefill: SuggestedCommand[] | null`.

### W3 — One-click import · 0.75 h
`useProjectStore.importProject()` (U2); rail and empty-state buttons call it; `AddProjectDialog` deleted; a picker cancel is a no-op; errors surface in the rail's existing error line.

### W4 — Attachments in the composer · 1.5 h
`useContextStore.attachments: string[]`, `addAttachment/removeAttachment/clearAttachments`; the preview and `send` pass them. `components/chat/AttachFilesPopover.tsx` (cmdk search over `listProjectFiles`, multi-select, denylisted greyed) opened by the paperclip button and by `@` (U5); `AttachmentChips` above the textarea; the U7 hint. `useChatStore.send` takes `attachedPaths` and clears them after a successful send.

### W5 — Files tab and shortcuts · 0.75 h
Files tab per U8; `useShortcuts` Ctrl+, opens App Settings; the top-bar project gear opens Project Settings → General.

## 4. Docs · 0.5 h
`ARCHITECTURE.md` (settings components, attachments, `init_project_git`), `README.md` (one-click import, attachments), `PLAN.md` (this request under the buffer line), this file's section 6.

---

## 5. Out of scope

Native OS windows for settings (U1). Persistent pins (U4). Attaching files from outside the project root (§22). Drag-and-drop of files onto the composer.

---

## 6. Verification

1. Checks: typecheck, lint, fmt, clippy, `pnpm tauri build --no-bundle`.
2. **Import**: click Add project → the OS picker opens immediately → pick a Node project → it appears selected in the rail and Project Settings opens on Commands with `npm run build` / `npm run dev` pre-filled from `package.json`; nothing is in `project_commands` until Save; after Save the rows exist. Cancel the picker: nothing happens.
3. **Git consent**: import a non-Git folder → General shows "Not a Git repository" with **Initialise Git**; click → `.git` exists, `is_git = 1`, the button is gone.
4. **App Settings**: Ctrl+, opens the window on Provider; Limits Basic/Advanced round-trip through a restart; About shows the data directory and the price-table count.
5. **Project Settings**: every field round-trips; Context lists exclusions and built-in deny patterns; archive asks for confirmation.
6. **Attachments**: with discovery off, the composer shows the hint; attach two files via the paperclip and one via `@`; chips appear; the Files tab lists them as **attached** with token counts; send — `context_selections` has three `pinned` rows with `included = 1`; the chips are cleared. Attach a `.env`: greyed in the picker, cannot be chosen.
7. **Files tab**: no pin control anywhere; exclude on a discovered row still works and persists in Project Settings → Context.

---

## 7. Deviations and what was actually run

*(Filled in after implementation, per `AGENTS.md` §2.)*

Expected in advance:

- `init_project_git` command (U3) — beyond §19.
- `attachedPaths` on `send_message` / `preview_context` (U6) — §19 names the commands, not their arguments.
- Attachments recorded as `source = pinned` (U6) — the UI label differs from the stored value.
- `get_app_info` gains `dataDir` and price-table facts (W1).
- Settings are in-app windows (U1), not OS windows.
