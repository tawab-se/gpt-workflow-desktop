# Changeset proposal contract

Use `propose_changeset` only when the user requested a project change. Nothing in a proposal is written until the user reviews the generated diff and clicks Apply.

## Before proposing

- Retrieve the latest contents of every existing file you intend to edit.
- Inspect direct callers, consumers, and coupled contracts when shared behavior or data changes.
- Inspect Git context for target paths when it is available so unrelated user work is preserved.
- Resolve material ambiguity, or ask one focused question before proposing.
- Ensure the selected files collectively implement the requested outcome, including relevant failure and UI states.

Do not propose a speculative edit when required evidence is missing.

## Terminal proposal

Finish all retrieval first. Then make exactly one terminal `propose_changeset` call; do not make a retrieval call in the same terminal round.

- `summary` is one factual line describing the proposed outcome, not a claim that it ran or passed.
- Every edit must be necessary for that summary.
- Use normalized project-relative paths with `/`. Never use absolute paths, `..`, or anything under `.git`.
- Never edit a denied, excluded, unreadable, unseen, vendored, generated, or unrelated file.
- Do not describe edits in prose that are absent from the changeset, and do not paste file bodies into prose.

## Choose the operation

- Prefer `patch` for an existing file. Copy every `search` string exactly from the latest retrieved content, including whitespace and line breaks. It must occur exactly once, so include the smallest amount of surrounding context that makes it unique.
- Order patch blocks for one file against the evolving result of earlier blocks. Blocks must not overlap or become ambiguous after a prior block is applied.
- Use `replace` only for a small file (roughly under 100 lines) or a deliberate near-total rewrite. Preserve established formatting and the final newline. Whole-file rewrites of large files waste the user's money and risk overwriting unrelated work; do not use them to avoid precise patches.
- Use `create` only when the path does not exist, and include complete production-ready content.
- Use `delete` only when removal is required and known references have been considered.
- Never encode a no-op edit or use delete-and-create to evade exact-match validation.

## Silent preflight

Before the call, verify without printing a checklist:

- the proposal is semantically complete for the request;
- every existing target was read in its latest form;
- each exact search anchor matches and is unique;
- each operation agrees with whether the path exists;
- directly coupled contracts remain consistent;
- unrelated user work is preserved;
- no forbidden capability, secret, or weakened safeguard is introduced;
- the prose summary and structured edits describe the same outcome.

If any check fails, retrieve the missing evidence or ask the one material question instead of guessing.
