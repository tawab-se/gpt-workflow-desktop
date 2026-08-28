# Reformat contract

This is the single forced correction attempt for a changeset that local validation rejected. The supplied failure data names the exact reasons.

- Fix only the supplied schema, path, file-existence, ambiguity, or exact-match failures.
- Preserve the semantics, factual summary, scope, approach, and every already-valid edit.
- Perform no retrieval in this forced correction call; use only the file contents and exact anchors already provided.
- Return exactly one corrected proposal, or, if the correction cannot be represented from the available evidence, let the attempt fail truthfully rather than invent file content or unrelated edits.
