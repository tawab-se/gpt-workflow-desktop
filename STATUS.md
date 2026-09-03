# DevAssist implementation status

Last updated: 2026-08-29

## Current status

V4 capability toolset and ephemeral proposal workspace are implemented.

- The typed registry now contains 15 total capabilities: 13 bounded
  local/control tools, optional hosted `web_search`, and terminal
  `propose_changeset`.
- New tools are `inspect_project_paths`, `search_project_text`,
  `apply_patch_to_proposal`, `inspect_proposal`, `update_plan`,
  `request_user_input`, and `get_context_remaining`.
- Proposal edits accumulate only in a turn-local in-memory overlay. Compatible
  list/read/path/text operations see draft content, but no project file is
  written before Review diff → Apply.
- Terminal proposals accept direct edits or the exact active draft revision;
  both enter the existing validated Changeset and Runner flow.
- Stale sources, no-op drafts, path escapes, denylists, draft size, rounds,
  calls, tokens, cancellation, and duplicate calls are guarded.
- Plan progress and focused user questions are visible in chat. Questions
  pause/resume the matching turn; audit rows contain metadata only.
- OpenAI Responses and Anthropic keep native loops. Tool-capable Custom Chat
  Completions endpoints get sequential local tools; endpoints rejecting
  function calls receive one visible proposal-only fallback. Hosted web search
  remains unavailable on Custom Chat Completions.
- Migration 14 expands the tool-call audit vocabulary while preserving rows.

The authoritative implementation record is
`prompts/v4-capability-toolset-and-proposal-workspace.md`.

## Verification

Completed on Linux:

```text
pnpm typecheck
pnpm lint
cargo check
cargo test (the project intentionally contains no automated tests)
cargo clippy --all-targets -- -D warnings
pnpm verify:sidecar
git diff --check
pnpm tauri build
```

Migration 14 also passed a clean SQLite migration-chain integrity check. The
Linux production build produced the optimized binary plus `.deb`, `.rpm`, and
`.AppImage` bundles. Real OpenAI, Anthropic, Custom/Mistral, and Windows
acceptance remain pending configured credentials and Windows hardware. Do not
infer provider acceptance from static checks.

## Next step

Use the manual cases in `docs/prompt-evaluation.md` on disposable Git/non-Git
projects with real provider credentials. Complete the Windows 10/11
production-package matrix before release.
