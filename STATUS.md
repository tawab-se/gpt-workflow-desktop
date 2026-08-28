# DevLoop implementation status

Last updated: 2026-08-29

## Current status

V3 Phase 1 — Prompt bundle and runtime contract is implemented.

- Request assembly now produces a versioned, typed `PromptBundle`.
- `RuntimeContract` records effective permissions, limits, project state, run
  state, and available tools without containing secrets, commands, absolute
  paths, logs, or file bodies.
- Prompt version is `devloop-agent-v3.1`.
- One request-level `ToolRegistry` controls provider-exposed tools, hosted web
  availability, runtime tool names, prompt-manifest tool names, and agent budget
  estimation.
- Interactive, repair, reformat, and limit-finalization modes are typed.
- Reformat retries construct a separate typed bundle and use proposal-only
  tools.
- A safe debug manifest is recorded before each provider dispatch. It contains
  metadata and estimates only, not prompt or project content.
- The compatibility renderer intentionally preserves the current
  provider-visible system prompt. The runtime contract is not sent to providers
  in Phase 1.
- No migration, frontend change, setting, or dependency was added for Phase 1.

The authoritative implementation record is
`prompts/v3-phase-1-prompt-bundle-and-runtime-contract.md`.

## Verification

The final Phase 1 state passed:

```text
pnpm typecheck
pnpm lint
cargo fmt --all --manifest-path src-tauri/Cargo.toml --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
git diff --check
pnpm tauri build
```

The Linux build host produced the optimized application binary and `.deb`,
`.rpm`, and `.AppImage` packages under `src-tauri/target/release/`.

Live OpenAI, Anthropic, and Custom-provider streaming acceptance has not been
run because it requires configured provider credentials. This is the remaining
Phase 1 manual verification item; it is not a compile or packaging blocker.

The worktree also contains earlier approved V2 toolset, comprehensive-prompt,
UI, migration, and documentation changes. Phase 1 was implemented without
discarding or resetting those changes. No commit was created.

## Next step

Proceed with V3 Phase 2 — Lean prompt contracts, using
`prompts/v3-phase-2-lean-prompt-contracts.md` as the implementation prompt.

Before implementation:

1. Review Phase 2 against the completed Phase 1 types and compatibility
   boundary.
2. Confirm that Phase 2 is explicitly approved for execution.
3. Re-read the approved Phase 2 prompt and inspect the final Phase 1 diff.

Phase 2 should then move behavioral prompt prose into the lean typed contract
structure while preserving the Apply gate, bounded tool authority, provider
parity, budget enforcement, and failure handling. It must not silently begin
Phase 3 or later work.

After Phase 2 implementation, repeat the static checks and full production
Tauri build listed above, then update this file and the Phase 2 prompt with the
actual result.
