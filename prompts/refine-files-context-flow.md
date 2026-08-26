# Refine message files as context

Status: **Implemented**

## Objective

Replace the chat surface's email-style “attachment” mental model with an explicit **Files / context** model. A user selects project files to include as high-priority context for one message; the app must explain that behavior plainly and must not imply arbitrary binary uploads.

## Product decisions

1. The composer action is labelled **Add context** and uses a file/code-oriented icon rather than a paperclip.
2. The picker is titled **Add files to context**. Its description says selected project files are included as context for the next message only and that protected files cannot be sent.
3. Selected files appear as compact context chips inside the composer. Accessible labels use “Selected context files” and “Remove … from context.”
4. The `@` shortcut continues to open the same project-file picker, but the placeholder and hints say “add a file to context,” never “attach.”
5. Retrieval status uses:
   - **Selected context only** when discovery is off or unavailable;
   - **Agent can search project** when agentic retrieval is enabled;
   - **Project discovery on** otherwise.
6. The Files panel calls explicitly selected files **selected** or **added context**, not **attached**. Its empty, unavailable, and discovery-off states use the same vocabulary as the composer.
7. Project and app settings descriptions use “selected context files” rather than “attached files.”
8. Rename runtime concepts from `attachments` / `attachedPaths` to `contextFiles` / `contextPaths` across React state, component props, TypeScript IPC, and Rust chat/discovery input. This is an IPC argument rename only; it does not require a database migration.
9. Preserve current semantics:
   - selections belong to one draft/message and clear only after an accepted send;
   - failed sends retain the draft and selected context;
   - explicit files retain highest context precedence;
   - denylist/path validation remains mandatory;
   - automatic discovery, agent tools, token preview, and persistent project pins remain unchanged;
   - stored `context_selections.source = pinned` remains unchanged to avoid a schema migration.

## Files in scope

- `src/components/chat/Composer.tsx`
- `src/components/chat/AttachFilesDialog.tsx` (rename to `ContextFilesDialog.tsx`)
- `src/components/context/FilesTab.tsx`
- `src/components/settings/AppSettingsWindow.tsx`
- `src/components/settings/ProjectSettingsWindow.tsx`
- `src/components/layout/CentreColumn.tsx`
- `src/store/useContextStore.ts`
- `src/store/useChatStore.ts`
- `src/lib/ipc.ts`
- `src-tauri/src/ipc/chat.rs`
- `src-tauri/src/context/discover.rs`
- relevant current documentation (`README.md`, `ARCHITECTURE.md`, `PLAN.md`, `AGENTS.md`) only where user-facing/current behavior is described

Historical implementation prompts are records and will not be rewritten.

## Acceptance criteria

1. No active user-facing UI string calls selected project context an attachment.
2. No active chat/context implementation identifier uses `attachment`, `attachments`, or `attachedPaths` for this feature.
3. The picker searches only the active project's files and retains loading, empty, error, retry, protected-file, multi-select, and already-selected states.
4. The composer retains selected context after a rejected/failed send and clears it after an accepted send.
5. `@` and the composer action both open the same context picker.
6. Context preview and send pass the same selected paths to Rust under `contextPaths` / `context_paths`.
7. Rust still merges explicit message context before persistent pins and applies all existing safety checks.
8. Typecheck, lint, production build, Rust formatting, Clippy, and `git diff --check` pass. Per project policy, no tests are added.

## Manual verification

1. Open a project and click **Add context**. Search, select several files, and confirm the button says **Add to context**.
2. Confirm selected context chips appear in the composer and can be removed.
3. Type `@` at a word boundary and confirm the same picker opens.
4. Confirm a protected file is visible but cannot be selected.
5. Cause a preflight send failure and confirm the draft plus selected context remain.
6. Send successfully and confirm selected context clears.
7. Turn discovery off and confirm both composer and Files panel consistently say **Selected context only**.
