# Simplify the user-facing inspector

**Status:** implemented
**Objective:** expose only Agent activity and Review diff to end users, retain Runs and Logs in development builds, and remove Files from the right inspector.

## User-facing behavior

- Production builds show exactly two right-panel tabs:
  1. **Activity** — the agent's ordered retrieval/tool activity.
  2. **Review diff** — the validated proposed changes that require explicit Apply approval.
- Production utility navigation contains Chat and Review changes only, plus Settings at the bottom.
- Runs and Logs remain reachable in development builds only, using Vite's compile-time `import.meta.env.DEV` guard.
- Files is removed from the right panel and utility navigation.
- Existing run/log backend functionality and components remain intact; this is a visibility simplification, not data removal.

## Implementation

1. Update `SidePanel.tsx`:
   - remove the Files import, tab metadata, and tab content;
   - label the diff destination **Review diff**;
   - always expose Activity and Review diff;
   - append Runs and Logs only when `import.meta.env.DEV` is true;
   - normalize any unavailable persisted tab to Activity before rendering so production never shows an empty inspector.
2. Update `UtilityRail.tsx`:
   - keep Chat and Review changes for every build;
   - append Runs and Logs only in development builds;
   - make active-destination calculation respect the same visible destinations.
3. Update layout tab definitions and backend validation:
   - remove `files` from the persisted `PanelTab` union and Rust panel-tab allowlist;
   - retain `runs` and `logs` so developer builds can persist them;
   - make frontend hydration fall back to Activity when a persisted diagnostic tab is unavailable in production.
4. Remove now-unused latest-user-message lookup and Files dependencies from the inspector.

## Constraints

- Preserve the explicit Apply gate and validated diff behavior.
- Do not delete Runs, Logs, or Files functionality elsewhere in the application.
- Do not add settings, feature flags, dependencies, database migrations, or tests.
- Do not expose developer diagnostics in production through hidden buttons or keyboard shortcuts.
- Preserve the existing dark visual system, panel resizing, expand/restore behavior, and layout persistence.

## Verification

- `pnpm typecheck`
- `pnpm lint`
- `pnpm build`
- `cargo fmt --all --check`
- `cargo clippy --all-targets -- -D warnings`
- Native development check: Activity, Review diff, Runs, and Logs are available; Files is absent.
- Production-build inspection: only Activity and Review diff are rendered as inspector destinations.

## Acceptance criteria

- A shipped user sees only Activity and Review diff in the right panel.
- Runs and Logs are present only during development.
- Files no longer appears in the right panel.
- Old persisted tab values cannot leave the inspector blank.
- Chat, diff review, Apply, inspector close/expand, and resizing continue to work.
