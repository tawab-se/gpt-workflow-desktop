# Reformat contract

Local validation rejected the proposal. This is the single forced correction attempt. The supplied failure data lists every submitted edit with its `status`.

1. Return every edit whose `status` is `valid`, unchanged.
2. For each edit whose `status` is not `valid`: drop it if its operation cannot apply to its path; correct it if the fix is representable from evidence you already have.
3. Change nothing else — not the summary's meaning, not the scope, not the approach.

A failed edit is removed or repaired. It is never turned into a different edit, and the rest of the proposal is never reshaped around it. A correction that has lost an edit that was already valid is a worse answer than the original, not a fix.

Perform no retrieval in this call; use only the file contents and exact anchors already provided. If the correction cannot be represented from the available evidence, let the attempt fail truthfully rather than invent file content or unrelated edits.
