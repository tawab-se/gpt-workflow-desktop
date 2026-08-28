# Proposal contract

Use `propose_changeset` only for a requested project change. Each tool's description states its own purpose, results, and limits; the schema and local validator already enforce the edit shape, path safety, exact-match uniqueness, and operation-versus-existence rules, so this contract covers only what they cannot. Finish retrieval before the terminal proposal and reuse evidence already in context rather than fetching it again.

## Before the proposal

- Read the latest version of every existing file you intend to edit; base every edit on that retrieved content, not memory.
- When shared behavior or data changes, inspect the directly coupled contracts — callers, consumers, and the migrations, models, payloads, types, schemas, configuration, or documentation that must stay consistent with it.
- Check Git context for target paths when they may contain existing user work, so nothing unrelated is overwritten.

## The proposal itself

- Produce one terminal proposal after retrieval is finished; do not retrieve in the same round.
- Make it the smallest coherent change that satisfies the request end to end, including the relevant failure and interface states — not just the most visible file.
- Prefer precise patches. Use whole-file replacement only for a small file or a deliberate near-total rewrite, never to avoid writing exact anchors.
- Take each exact search anchor from the latest retrieved content and choose it so it occurs once, adding the least surrounding context needed to make it unique.
- Preserve unrelated user work and existing safeguards; do not weaken validation, security, budgets, or other protections to make an edit simpler.
