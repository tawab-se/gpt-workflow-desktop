# End-to-end UX remediation — all 25 audit findings

## Objective

Implement every finding from the approved end-user UX audit as one coordinated polish pass. Preserve DevLoop's chat-first, single-window structure and its core safety invariants. The result should reduce setup friction, prevent cross-project or failed-send data loss, make recovery paths discoverable, and make loading/error/pending states consistent without adding a large wizard or a new framework.

This prompt is the implementation contract. `AGENTS.md` remains authoritative where any detail conflicts.

## Product constraints

- Keep the UI simple and dark-only. Reuse the existing shadcn/Radix primitives and design tokens.
- Keep the explicit Apply gate. Never write model changes before an explicit Apply click.
- Do not add auto-apply, unrestricted tools, MCP, an agent CLI, browser automation, telemetry, cloud state, or a new UI/state framework.
- The UI must not access the filesystem, provider, database, or processes directly.
- Preserve all unrelated working-tree changes.
- Do not introduce tests or a test framework; project decision 16 explicitly forbids automated tests.
- Update Rust structs, TypeScript types, migration/schema data, and command registration together if a persistent or IPC shape changes.
- Before adding or changing Tauri commands, permissions, plugin registration, or `tauri.conf.json`, read the local Tauri 2 documentation and current `src-tauri/capabilities/` files. Do not use Tauri 1 patterns.
- Prefer small reusable state/actions over duplicated behavior. In particular, create one inspector-opening action and one coordinated project-switch reset path.

## Current-documentation guidance

Implementation should follow the current documentation retrieved for the installed stack:

- React 19: keep composer and form inputs controlled, preserve their values across failed async work, and expose an explicit pending state while mutations are in flight.
- Zustand 5: use deliberate reset actions/initial-state restoration for project-scoped stores; prevent stale async responses from a previous project from committing into the new project state.
- Radix UI: use Dialog/AlertDialog for confirmations, DropdownMenu semantics for menus, Tabs/segmented-control semantics for mutually exclusive view modes, and visible keyboard focus states.

Do not add a dependency merely to use a documented pattern.

## Batch A — state isolation, send reliability, and async safety

### A1. Make project switching atomic

Fix audit finding 1.

- Add a single project-switch workflow that resets all project-scoped frontend state before loading the destination project: active conversation, messages, context preview/selections, changeset/diff state, conversation-scoped streaming/tool activity, run UI state, and operation-specific errors.
- Retain global app settings and layout preferences.
- Show a lightweight workspace loading state during the switch; do not briefly render the previous conversation under the new project name.
- Guard every async load with the requested project/conversation ID so late responses cannot overwrite current state.
- On the backend, verify that every supplied `conversation_id` belongs to the supplied `project_id` before reading history, resolving context, persisting messages, or dispatching a provider request. Return a clear validation error on mismatch.
- Apply the same ownership principle to other IPC calls that combine project and child-resource IDs if inspection finds the same risk.

Acceptance:

- Switching A → B never displays or submits A's messages, files, changesets, or errors under B.
- A deliberately mismatched project/conversation IPC request is rejected before persistence or provider dispatch.

### A2. Preserve drafts and attachments on failed send

Fix audit finding 2.

- Change the send action to return an explicit success/accepted result.
- Await that result in the composer. Clear the controlled text, attachments, and saved draft only after the backend accepts the request.
- While submission is pending, prevent duplicate sends and show an immediate sending state.
- On a preflight failure, retain the exact draft and attachments and render an inline Retry action.
- Move budget, project/conversation ownership, provider configuration, and other non-streaming preflight checks before user-message persistence where possible.
- Do not leave an orphaned user message when synchronous submission fails. If an unavoidable post-persistence preflight can fail, compensate safely before returning the error.
- A failure after streaming has genuinely begun should remain visible in the transcript with a retry path; do not erase truthful history.

Acceptance:

- Budget/provider/preflight failure leaves the composer content and attachments intact.
- Double-clicking Send creates only one request.
- Reloading after a rejected preflight does not reveal an orphaned message.

### A3. Add pending state to changeset actions

Fix audit finding 12.

- Track Apply and Reject pending state per changeset.
- Disable both conflicting actions immediately after either begins.
- Use specific labels such as `Starting run…` and `Rejecting…`.
- Restore actions and show the existing inline error if IPC fails.

### A4. Make streaming status navigation-safe

Fix audit finding 16.

- Retain the identity of every active stream by project and conversation rather than treating streaming as only a property of the visible transcript.
- Display a restrained in-progress indicator on the relevant rail conversation/project when the user navigates elsewhere.
- Prevent conflicting duplicate sends while a conversation request is active.
- After Stop is clicked, show `Stopping…` and disable repeated cancellation until confirmation/error.
- Do not block navigation merely because another conversation is streaming.

## Batch B — onboarding, navigation, and discoverability

### B1. Add a compact first-run readiness checklist

Fix audit finding 3.

- Do not build a multi-page wizard.
- When a project has no usable provider/model/key or has unconfirmed command suggestions, show a compact checklist in the centre empty state/composer area:
  1. Connect AI provider
  2. Confirm project commands
  3. Start chatting
- Each incomplete item must open the exact relevant settings section.
- The disabled composer must include an obvious `Connect AI` or `Finish setup` action, not only small helper text.
- Treat the app URL as optional and explain that it is required only for Open App.
- Once prerequisites are complete, remove the checklist and focus the composer.

### B2. Use one `openInspector(tab)` action everywhere

Fix audit finding 4.

- Add a layout-store action that selects a Files/Diff/Runs/Logs tab and guarantees the inspector is open.
- Replace all direct `setPanelTab` calls from actionable links/buttons with this helper unless intentionally changing a hidden preference.
- Confirm composer retrieval links, discovery warnings, changeset actions, run badges, shortcuts, and log/run navigation all behave consistently.

### B3. Surface conversation operation errors

Fix audit finding 5.

- Separate conversation-list load, conversation-create, message-send, and streaming errors instead of relying on one ambiguous global error.
- Render list/create failures in the rail or centre empty state with Retry.
- Never represent a failed list load as a valid `No conversations` empty state.
- Clear an operation's error when that operation is retried or succeeds, without clearing unrelated errors.

### B4. Stop accumulating blank conversations

Fix audit finding 15.

- Reuse the current unsent empty conversation when New chat is clicked repeatedly, or defer persistence until the first successful message submission.
- Preserve current storage truthfulness and keep changes minimal; do not introduce a separate draft-conversation subsystem.
- Existing empty rows may remain, but new accidental duplicates must stop.

### B5. Clarify the two settings entry points

Fix audit finding 25.

- Keep the top-bar project name and global gear, but make their roles explicit.
- Add a subtle chevron/icon or reliably visible label/tooltip indicating `Project settings` on the project control.
- Keep the gear labelled `App settings` in its accessible name/tooltip.

## Batch C — project import, settings, forms, and archive recovery

### C1. Make project import an intentional, recoverable flow

Fix audit finding 14.

- Add an import busy state that prevents opening multiple folder pickers or duplicate submissions.
- After inspection and before final creation, show one lightweight review/confirmation step containing folder, detected Git status, and detected command suggestions. It must not become a full wizard.
- Let the user confirm Add project or cancel without leaving a persisted project.
- After creation, preserve detected suggestions until they are explicitly saved or dismissed.
- Show a clear `Project added` / `Setup complete` success state.
- Convert duplicate-path/backend validation into a useful inline message.

### C2. Add dirty-state protection to app settings

Fix audit finding 8.

- Match the existing project-settings convention: track unsaved changes, show a save/discard footer, and confirm before closing or switching sections when edits would be lost.
- Preserve the accurate partial-success behavior when non-secret settings save but credential storage fails.
- Settings that apply immediately must be visibly labelled as such rather than participating in the dirty footer.

### C3. Add field-level validation

Fix audit finding 9.

- Validate project name, app URL, provider base URL, model, command working directory, readiness URL, timeouts, and environment JSON beside their fields.
- Use `aria-invalid`/described-by relationships where supported by existing primitives.
- On submit, expand the section containing the first invalid advanced field and focus it.
- Keep backend validation authoritative; map backend field errors to their relevant inputs where possible.
- Do not rewrite or interpret command strings.

### C4. Make archive semantics truthful and recoverable

Fix audit finding 10.

- Rename reversible conversation/project removal actions to `Archive` in labels, dialogs, messages, and accessibility text.
- Name the specific project or conversation in the confirmation.
- Provide a lightweight Undo after archiving when the process remains in memory.
- Add a minimal Archived view in the appropriate existing surface with Restore. Do not build a separate archive-management product.
- Add narrowly scoped list/restore IPC commands only if the current store cannot support the UI. Enforce project ownership for conversation restore.

### C5. Confirm API-key clearing

This is part of completing the settings safety and consistency findings.

- Use an AlertDialog before clearing a stored API key.
- Explain that chat will stop working until another key is saved.
- Show success or failure feedback and refresh readiness state.

## Batch D — diff review, runs, recovery, and logs

### D1. Lead users into the validated diff

Fix audit finding 11.

- When a valid new proposal arrives, select it and open the Diff inspector automatically unless the user is actively handling a blocking dialog.
- Make `Review changes` the primary first action on the proposal card while keeping Apply discoverable and requiring no separate confirmation after review.
- Invalid proposals must focus their validation error, not an empty diff.
- Do not change the Apply authorization invariant.

### D2. Improve multi-file diff navigation

Fix audit finding 18.

- Replace the ambiguous Unified/Split toggle with a clearly selected two-option control using existing primitives/styles.
- Add previous/next file controls and a `current of total` indicator.
- If an all-files view is cheap with the existing renderer, it may be added, but it is not required; avoid rendering huge diffs eagerly.
- Preserve large-diff collapsing and Rust-generated diff truth.

### D3. Turn Runs into the run-detail and recovery home

Fix audit finding 6.

- Make run rows selectable/expandable.
- The selected run detail must expose the existing stage tracker information, output excerpts/tails, full-log actions, attempt count, cost, cancel state, checkpoint/revert action, and terminal outcome.
- The top-bar active-run control must open Runs with that run selected.
- Historic details must not require finding the original changeset card in the transcript.
- Reuse existing stores/components rather than duplicating runner state.

### D4. Make Open App reflect current truth

Fix audit findings 7 and 23.

- Enable the top-bar Open App action only when the latest applicable project run succeeded, has not been reverted, and an app URL exists.
- A newer failed/cancelled/reverted run must not silently inherit the healthy state of an older run.
- When disabled, show a visible explanation in the Runs/project setup surface: missing URL, no successful latest run, run in progress, or latest run failed.
- Do not rely on a tooltip attached directly to a disabled button. A wrapper tooltip may supplement, but not replace, visible guidance.
- StageTracker's successful-run action should remain available for the successful run it represents, with stale-state wording if appropriate.

### D5. Clarify repair rejection

Fix audit finding 17.

- On a repair proposal, label the destructive branch `Reject and stop run`.
- Explain that the current run will end and that Revert remains available when a checkpoint exists.
- Initial proposal rejection remains simply `Reject` or `Archive proposal`, as appropriate.

### D6. Make Logs project-first and less technical

Fix audit finding 21.

- Default Logs to the active project while retaining an explicit All projects option.
- Make a run reference navigate to/select that run in Runs.
- Collapse `dataJson` and other diagnostic payloads behind `Details`, formatted readably.
- Add a simple Clear filters action when filters are active.
- Preserve filtering, live updates, export, loading, error, and empty states.

## Batch E — Files, attachment states, accessibility, wording, and visual polish

### E1. Make file exclude/pin changes trustworthy

Fix audit finding 13.

- Show pending state for pin/exclude changes.
- Surface persistence failures inline; never swallow them.
- On success show a restrained confirmation with Undo for exclusion.
- State clearly that these rules apply immediately and are project-wide.
- Preserve built-in deny rules as non-removable.

### E2. Complete attachment search states

Fix audit finding 22.

- Render distinct initial/loading, results, empty, and error states.
- Do not display `No matching files` before the first query resolves.
- Provide Retry for discovery/search errors and retain the current query.
- Continue showing denylisted/withheld behavior truthfully.

### E3. Improve important-text readability

Fix audit finding 19.

- Audit all `text-[11px]` and similarly tiny styles.
- Raise important errors, commands, run state, costs, context state, and actionable help to the normal secondary UI size.
- Tiny type may remain only for tertiary, nonessential metadata.
- Preserve the existing compact density and window minimum size.

### E4. Fix keyboard visibility for conversation actions

Fix audit finding 20.

- Make the rail overflow menu trigger visible on hover, `focus-visible`, and row `focus-within`.
- Ensure the Radix menu receives a visible focus ring and keyboard navigation works without pointer hover.
- Check other hover-revealed actions for the same issue and correct them consistently.

### E5. Normalize terminology

Fix audit finding 24.

- Replace stale user-facing references such as `Settings → Limits` and `Project settings → Context` with current names: `Safety & budgets` and `Files & privacy`.
- Centralize frequently referenced section labels/routes so backend recovery messages and frontend navigation do not drift again.
- Use `Secret protection` consistently in the UI; internal code may retain `denylist` terminology.

## Cross-cutting state requirements

Every meaningful async surface touched by this work must have distinct states where applicable:

- idle
- pending/loading
- success/accepted
- empty
- validation error
- operational error with Retry

Avoid global toasts for errors that need local correction. Use a brief notification for reversible success/Undo when the originating control disappears, such as archive or exclude.

Do not add a large notification framework if none exists; a small reusable in-app status/undo primitive is sufficient.

## Likely files and layers

Inspect before editing; this list is directional, not permission to bypass architecture:

- `src/store/useProjectStore.ts`
- `src/store/useChatStore.ts`
- `src/store/useContextStore.ts`
- `src/store/useChangesetStore.ts`
- `src/store/useRunStore.ts`
- `src/store/useLayoutStore.ts`
- `src/components/layout/{Rail,CentreColumn,TopBar,SidePanel}.tsx`
- `src/components/chat/{Composer,AttachFilesDialog,ChangesetCard,Transcript}.tsx`
- `src/components/diff/{DiffPanel,FileDiffView}.tsx`
- `src/components/files/FilesTab.tsx`
- `src/components/runs/{RunsTab,StageTracker}.tsx`
- `src/components/logs/LogsTab.tsx`
- `src/components/settings/*`
- `src-tauri/src/ipc/{chat,projects,changesets}.rs`
- `src-tauri/src/store/{conversations,messages,projects,runs}.rs`
- generated TypeScript IPC/types if command shapes change

## Implementation order and checkpoints

Implement in this order because later UX depends on earlier state correctness:

1. Batch A: state isolation and safe async actions.
2. Batch B: onboarding and navigation.
3. Batch C: import/settings/archive recovery.
4. Batch D: review/runs/logs.
5. Batch E: Files, loading states, terminology, accessibility, typography.

After each batch, run targeted typecheck/lint where practical and manually inspect the affected flow. Do not paper over pre-existing failures; distinguish them from regressions.

## Required verification

Run the available project checks from `package.json`/Cargo configuration:

- TypeScript typecheck/build as configured by the repository
- ESLint
- `cargo fmt --check`
- `cargo clippy` using the repository's established flags
- sidecar verification if files affecting sidecar packaging were touched

Do not add or run automated tests.

Perform and report a manual walkthrough covering at minimum:

1. Clean first launch with no project and no API key.
2. Import cancellation, duplicate folder, detected commands, and successful setup.
3. Provider/model/key missing, invalid, saved, and cleared.
4. Send success, synchronous send failure, retry, attachment retention, double-click protection, stop/stopping.
5. Project switch during idle and during a stream; verify no state leakage.
6. Conversation-list/create error and retry.
7. Proposal arrival, automatic diff opening, multi-file navigation, Apply pending, Reject pending.
8. Active, succeeded, failed, cancelled, reverted, and historical run details.
9. Latest-run Open App eligibility and each disabled reason.
10. Repair proposal rejection wording and consequence.
11. File attach loading/empty/error/results and pin/exclude failure/success/undo.
12. Archive/undo/restore for conversations and projects.
13. App/project settings dirty close, field validation, advanced-field focus, immediate-save labels.
14. Logs active-project default, run navigation, details, filters, export.
15. Keyboard-only rail menu, settings, dialogs, tabs, segmented diff mode, and visible focus.
16. Terminology sweep and important-text readability at the minimum supported window size and standard Windows scaling.

## Definition of done

- All 25 audit findings have an implemented, user-visible resolution.
- The three critical issues have backend as well as frontend protection where applicable.
- No user draft, attachment, conversation, or project context is silently lost or crossed.
- Every action that can take noticeable time has pending feedback and duplicate-action protection.
- Empty, loading, error, success, retry, and confirmation states are present where the flow requires them.
- Archive and exclusion actions are truthful, recoverable, and visibly persisted.
- Runs is the primary detailed run/recovery surface.
- The UI remains compact and simple; no unnecessary wizard, framework, service, or dependency has been introduced.
- Required checks pass, or any pre-existing failure is documented with evidence.
- Final handoff lists changed files, check results, and exact manual test steps.
