//! The section 9 changeset shape, as a serde type and as the JSON schema
//! handed to the provider (decision C1). Both live here so they cannot
//! drift: the schema is derived from the same vocabulary the enum is tagged
//! with, and `parse` is the local re-validation section 9 requires
//! "regardless" of what the provider enforced.

use serde::{Deserialize, Serialize};

use super::ChangesetError;
use crate::store::changesets::EditOp;

/// The name of the one tool the model may call.
pub const TOOL_NAME: &str = "propose_changeset";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Changeset {
    pub summary: String,
    pub edits: Vec<Edit>,
}

/// Provider-facing terminal submission. Existing direct changes remain
/// compatible; agent turns may instead name the exact ephemeral proposal
/// revision, which the harness expands before persistence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposalSubmission {
    pub summary: String,
    #[serde(default)]
    pub edits: Option<Vec<WireEdit>>,
    #[serde(default)]
    pub draft_revision: Option<String>,
}

/// One edit exactly as it arrives on the wire: the same four keys for every
/// operation, so no operation is cheaper for the model to emit than another.
///
/// `Edit` stays the internal type — externally tagged, with only the fields its
/// operation actually uses — and everything downstream of `parse` (the store,
/// the validator, the diff view) is unchanged. This type exists solely so the
/// provider-facing shape can be uniform while the internal one stays honest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireEdit {
    pub op: String,
    pub path: String,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub blocks: Option<Vec<PatchBlock>>,
}

impl WireEdit {
    /// Narrows the uniform wire shape to the operation it claims to be.
    ///
    /// A missing field here is a recoverable message the model can act on, not
    /// a silently easier path: that asymmetry is what the flat schema exists to
    /// remove.
    pub fn into_edit(self) -> Result<Edit, ChangesetError> {
        let WireEdit {
            op,
            path,
            content,
            blocks,
        } = self;
        // Names the likely cause and the way out. `content` arrives null most
        // often because a whole-file rewrite ran past what the model could
        // write in one reply, and "requires content" alone reads as a schema
        // complaint rather than the truncation it usually is.
        let missing = |field: &str, op: &str| {
            let hint = if field == "content" {
                " — if the file was too large to write in full, patch the                  sections that change instead"
            } else {
                ""
            };
            ChangesetError::Parse(format!(
                "edit for `{path}`: `{op}` requires `{field}`, which was null{hint}"
            ))
        };
        match op.as_str() {
            "create" => Ok(Edit::Create {
                content: content.ok_or_else(|| missing("content", "create"))?,
                path,
            }),
            "replace" => Ok(Edit::Replace {
                content: content.ok_or_else(|| missing("content", "replace"))?,
                path,
            }),
            "patch" => {
                let blocks = blocks.ok_or_else(|| missing("blocks", "patch"))?;
                if blocks.is_empty() {
                    return Err(ChangesetError::Parse(format!(
                        "edit for `{path}`: `patch` requires at least one block"
                    )));
                }
                Ok(Edit::Patch { path, blocks })
            }
            "delete" => Ok(Edit::Delete { path }),
            other => Err(ChangesetError::Parse(format!(
                "edit for `{path}`: unknown operation `{other}`"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    Create {
        path: String,
        content: String,
    },
    Replace {
        path: String,
        content: String,
    },
    Patch {
        path: String,
        blocks: Vec<PatchBlock>,
    },
    Delete {
        path: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchBlock {
    pub search: String,
    pub replace: String,
}

impl Edit {
    pub fn path(&self) -> &str {
        match self {
            Edit::Create { path, .. }
            | Edit::Replace { path, .. }
            | Edit::Patch { path, .. }
            | Edit::Delete { path } => path,
        }
    }

    pub fn op(&self) -> EditOp {
        match self {
            Edit::Create { .. } => EditOp::Create,
            Edit::Replace { .. } => EditOp::Replace,
            Edit::Patch { .. } => EditOp::Patch,
            Edit::Delete { .. } => EditOp::Delete,
        }
    }
}

/// Local re-validation of the completed structured output.
pub fn parse(json: &str) -> Result<Changeset, ChangesetError> {
    let submission: ProposalSubmission =
        serde_json::from_str(json).map_err(|e| ChangesetError::Parse(e.to_string()))?;
    match (submission.edits, submission.draft_revision) {
        (Some(edits), None) => Ok(Changeset {
            summary: submission.summary,
            edits: edits
                .into_iter()
                .map(WireEdit::into_edit)
                .collect::<Result<Vec<_>, _>>()?,
        }),
        (None, Some(_)) => Err(ChangesetError::Parse(
            "draft_revision must be resolved by the active agent turn".into(),
        )),
        // The agent turn resolves a revision before this runs, so reaching
        // here with both means the inline edits are the resolved changeset
        // and the revision is a leftover. Taking the edits keeps a valid
        // proposal rather than failing on a field that has done its job.
        (Some(edits), Some(_)) => Ok(Changeset {
            summary: submission.summary,
            edits: edits
                .into_iter()
                .map(WireEdit::into_edit)
                .collect::<Result<Vec<_>, _>>()?,
        }),
        (None, None) => Err(ChangesetError::Parse(
            "provide edits or draft_revision".into(),
        )),
    }
}

/// The provider-level schema (section 9). Written to satisfy OpenAI strict
/// mode — every object closes `additionalProperties` and lists every
/// property as required — which compatible servers accept as ordinary JSON
/// Schema.
/// The terminal submission schema, deliberately union-free.
///
/// It used to be `anyOf[array of anyOf[create|replace|patch|delete], null]`.
/// Under strict decoding a union makes the model choose a shape by emitting a
/// discriminator token, and `delete` was the only branch that closed the object
/// at two fields — every other branch committed the decoder to a third, large
/// string. Every proposal the app produced chose `delete`, including ones whose
/// own summary said "Create …".
///
/// One flat shape removes that gradient: every edit carries the same four keys
/// whatever its operation, so no operation is cheaper to emit than another.
/// `content` and `blocks` are nullable because they do not apply to every
/// operation; which of them is required for which `op` is enforced by
/// `WireEdit::into_edit` and re-checked by the validator, where a wrong answer
/// is a recoverable error message rather than a silently easier path.
pub fn json_schema() -> serde_json::Value {
    let string = serde_json::json!({ "type": "string" });
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["summary", "edits", "draft_revision"],
        "properties": {
            "summary": string,
            // The mutual exclusion cannot be a `oneOf` — unions are banned
            // here, because under strict decoding the model picks whichever
            // branch closes the object soonest. So it is stated on both
            // fields instead, where the model reads them, rather than only in
            // the tool description where a smaller model reliably misses it.
            "draft_revision": {
                "type": ["string", "null"],
                "description": "EITHER this OR `edits`, never both. The active proposal workspace revision, when the draft was built with the edit tools this turn. Set it to null whenever you supply `edits`."
            },
            "edits": {
                "type": ["array", "null"],
                "description": "EITHER this OR `draft_revision`, never both. The changeset given inline. Set it to null whenever you supply `draft_revision`.",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["op", "path", "content", "blocks"],
                    "properties": {
                        "op": {
                            "type": "string",
                            "enum": ["create", "replace", "patch", "delete"],
                            "description": "create: the path does not exist. replace: rewrite an existing file. patch: change part of an existing file. delete: remove an existing file, only when removal is the request."
                        },
                        "path": { "type": "string" },
                        "content": {
                            "type": ["string", "null"],
                            "description": "The complete file contents. Required for create and replace; null for patch and delete."
                        },
                        "blocks": {
                            "type": ["array", "null"],
                            "description": "Search-and-replace pairs. Required for patch; null for every other operation.",
                            "items": {
                                "type": "object",
                                "additionalProperties": false,
                                "required": ["search", "replace"],
                                "properties": { "search": string, "replace": string }
                            }
                        }
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod schema_tests {
    use super::*;

    /// The recorded failure: a long redesign prompt on a smaller model. The
    /// reply ran out of room mid-file, `content` arrived null, and the error
    /// read as a schema complaint rather than the truncation it was.
    #[test]
    fn a_null_content_names_the_size_it_probably_was() {
        let edit = WireEdit {
            op: "replace".to_owned(),
            path: "index.html".to_owned(),
            content: None,
            blocks: None,
        };
        let error = edit.into_edit().expect_err("must be refused");
        let text = error.to_string();
        assert!(text.contains("index.html"), "{text}");
        assert!(text.contains("patch"), "names the way out: {text}");
    }

    #[test]
    fn a_missing_patch_block_says_only_what_it_needs() {
        // No size hint here: `blocks` being null is a shape mistake, not a
        // truncation, and a wrong cause is worse than none.
        let edit = WireEdit {
            op: "patch".to_owned(),
            path: "a.tsx".to_owned(),
            content: None,
            blocks: None,
        };
        let text = edit.into_edit().expect_err("refused").to_string();
        assert!(!text.contains("patch the sections"), "{text}");
    }

    /// The recorded failure: a smaller model emitted both `edits` and
    /// `draft_revision` on every attempt, because the schema requires all
    /// three keys and nothing on the fields said one had to be null. It cost
    /// a round each time. Both keys now describe the same changeset, so the
    /// submission resolves instead of being rejected.
    #[test]
    fn both_keys_together_still_yield_a_changeset() {
        let json = r#"{"summary":"Rename the heading","draft_revision":"rev-2",
            "edits":[{"op":"patch","path":"src/a.tsx","content":null,
            "blocks":[{"search":"old","replace":"new"}]}]}"#;
        let changeset = parse(json).expect("both keys resolve");
        assert_eq!(changeset.summary, "Rename the heading");
        assert_eq!(changeset.edits.len(), 1);
    }

    #[test]
    fn the_exclusive_rule_is_stated_on_both_fields() {
        // The tool description is far from the fields; a smaller model reads
        // the schema. Both sides must say it, or neither is reliable.
        let schema = json_schema();
        for field in ["edits", "draft_revision"] {
            let described = schema["properties"][field]["description"]
                .as_str()
                .unwrap_or_default();
            assert!(
                described.contains("never both"),
                "`{field}` must state the exclusion: {described}"
            );
        }
    }

    #[test]
    fn neither_key_is_still_an_error() {
        // Nothing to propose is a real mistake, not a shape to reconcile.
        let json = r#"{"summary":"x","draft_revision":null,"edits":null}"#;
        assert!(parse(json).is_err());
    }

    /// The schema must be union-free. This is the whole fix: `delete` used to
    /// be the only branch that closed at two required fields, so under strict
    /// decoding it was the cheapest shape to emit, and every proposal the app
    /// ever produced chose it — including ones whose summary said "Create …".
    #[test]
    fn the_edit_shape_carries_no_union() {
        let schema = json_schema();
        let blob = schema.to_string();
        for union in ["anyOf", "oneOf", "allOf"] {
            assert!(
                !blob.contains(union),
                "the terminal schema still contains `{union}`"
            );
        }
    }

    /// Every operation costs the model exactly the same to emit: the same four
    /// keys, all required. There is no cheapest branch to fall into.
    #[test]
    fn every_operation_has_identical_arity() {
        let schema = json_schema();
        let item = &schema["properties"]["edits"]["items"];
        let required: Vec<&str> = item["required"]
            .as_array()
            .expect("required")
            .iter()
            .map(|value| value.as_str().unwrap())
            .collect();
        assert_eq!(required, vec!["op", "path", "content", "blocks"]);
        assert_eq!(item["additionalProperties"], false);

        let ops: Vec<&str> = item["properties"]["op"]["enum"]
            .as_array()
            .expect("op enum")
            .iter()
            .map(|value| value.as_str().unwrap())
            .collect();
        assert_eq!(ops, vec!["create", "replace", "patch", "delete"]);
    }

    /// The fields that do not apply to an operation are nullable rather than
    /// absent — that is what keeps the arity uniform.
    #[test]
    fn inapplicable_fields_are_nullable_not_missing() {
        let schema = json_schema();
        let properties = &schema["properties"]["edits"]["items"]["properties"];
        assert_eq!(
            properties["content"]["type"],
            serde_json::json!(["string", "null"])
        );
        assert_eq!(
            properties["blocks"]["type"],
            serde_json::json!(["array", "null"])
        );
    }

    /// Uniform arity moves the create/delete distinction out of the schema, so
    /// the conversion has to hold it instead: a create without content is a
    /// clear, recoverable error rather than a silently easier path.
    #[test]
    fn a_create_without_content_is_a_named_error() {
        let error = parse(
            r#"{"summary":"add ping","draft_revision":null,
                "edits":[{"op":"create","path":"app/routes/ping.ts","content":null,"blocks":null}]}"#,
        )
        .expect_err("a create with no content must not parse");
        let message = error.to_string();
        assert!(message.contains("create"), "{message}");
        assert!(message.contains("content"), "{message}");
        assert!(message.contains("app/routes/ping.ts"), "{message}");
    }

    #[test]
    fn a_patch_without_blocks_is_a_named_error() {
        let error = parse(
            r#"{"summary":"tweak","draft_revision":null,
                "edits":[{"op":"patch","path":"a.ts","content":null,"blocks":null}]}"#,
        )
        .expect_err("a patch with no blocks must not parse");
        assert!(error.to_string().contains("blocks"));
    }

    /// A delete carries neither, and that is legitimate — the point was never
    /// to make deletes hard, only to stop them being the path of least
    /// resistance for every other operation.
    #[test]
    fn a_delete_needs_neither_content_nor_blocks() {
        let changeset = parse(
            r#"{"summary":"remove old route","draft_revision":null,
                "edits":[{"op":"delete","path":"app/routes/old.ts","content":null,"blocks":null}]}"#,
        )
        .expect("a delete must parse");
        assert_eq!(changeset.edits[0].op(), EditOp::Delete);
    }

    #[test]
    fn parses_a_create_edit_round_trip() {
        let changeset = parse(
            r#"{"summary":"add ping route",
                "edits":[{"op":"create","path":"app/routes/ping.ts","content":"export const x=1","blocks":null}],
                "draft_revision":null}"#,
        )
        .expect("a well-formed create must parse");
        assert_eq!(changeset.edits.len(), 1);
        assert_eq!(changeset.edits[0].op(), EditOp::Create);
        assert_eq!(changeset.edits[0].path(), "app/routes/ping.ts");
    }
}
