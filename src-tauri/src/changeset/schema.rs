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
    pub edits: Option<Vec<Edit>>,
    #[serde(default)]
    pub draft_revision: Option<String>,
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
            edits,
        }),
        (None, Some(_)) => Err(ChangesetError::Parse(
            "draft_revision must be resolved by the active agent turn".into(),
        )),
        (Some(_), Some(_)) => Err(ChangesetError::Parse(
            "provide either edits or draft_revision, not both".into(),
        )),
        (None, None) => Err(ChangesetError::Parse(
            "provide edits or draft_revision".into(),
        )),
    }
}

/// The provider-level schema (section 9). Written to satisfy OpenAI strict
/// mode — every object closes `additionalProperties` and lists every
/// property as required — which compatible servers accept as ordinary JSON
/// Schema.
pub fn json_schema() -> serde_json::Value {
    let string = serde_json::json!({ "type": "string" });
    let variant = |op: &str, extra: serde_json::Map<String, serde_json::Value>| {
        let mut properties = serde_json::Map::new();
        properties.insert(
            "op".to_owned(),
            serde_json::json!({ "type": "string", "enum": [op] }),
        );
        properties.insert("path".to_owned(), string.clone());
        let mut required = vec!["op".to_owned(), "path".to_owned()];
        for (key, value) in extra {
            required.push(key.clone());
            properties.insert(key, value);
        }
        serde_json::json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false
        })
    };

    let mut content = serde_json::Map::new();
    content.insert("content".to_owned(), string.clone());

    let mut blocks = serde_json::Map::new();
    blocks.insert(
        "blocks".to_owned(),
        serde_json::json!({
            "type": "array",
            "items": {
                "type": "object",
                "properties": { "search": string, "replace": string },
                "required": ["search", "replace"],
                "additionalProperties": false
            }
        }),
    );

    serde_json::json!({
        "type": "object",
        "properties": {
            "summary": { "type": "string" },
            "edits": {
                "anyOf": [
                    {
                        "type": "array",
                        "items": {
                            "anyOf": [
                                variant("create", content.clone()),
                                variant("replace", content),
                                variant("patch", blocks),
                                variant("delete", serde_json::Map::new())
                            ]
                        }
                    },
                    { "type": "null" }
                ]
            },
            "draft_revision": { "type": ["string", "null"] }
        },
        "required": ["summary", "edits", "draft_revision"],
        "additionalProperties": false
    })
}

#[cfg(test)]
mod schema_tests {
    use super::*;

    /// The provider must be offered all four operations. If `create` ever
    /// stops reaching the wire, every "add a file" request degrades into the
    /// nearest op the model is still allowed to pick.
    #[test]
    fn offers_every_operation_to_the_provider() {
        let schema = json_schema();
        let variants = schema["properties"]["edits"]["anyOf"][0]["items"]["anyOf"]
            .as_array()
            .expect("edit variants");
        let ops: Vec<&str> = variants
            .iter()
            .map(|v| v["properties"]["op"]["enum"][0].as_str().unwrap())
            .collect();
        assert_eq!(ops, vec!["create", "replace", "patch", "delete"]);
    }

    /// `create` must carry a required `content`; a create variant that only
    /// required `op` and `path` would be indistinguishable from `delete`.
    #[test]
    fn create_requires_a_body() {
        let schema = json_schema();
        let create = &schema["properties"]["edits"]["anyOf"][0]["items"]["anyOf"][0];
        let required: Vec<&str> = create["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert!(required.contains(&"content"), "create must require content");
        assert_eq!(create["additionalProperties"], false);
    }

    #[test]
    fn parses_a_create_edit_round_trip() {
        let changeset = parse(
            r#"{"summary":"add ping route",
                "edits":[{"op":"create","path":"app/routes/ping.ts","content":"export const x=1"}],
                "draft_revision":null}"#,
        )
        .expect("a well-formed create must parse");
        assert_eq!(changeset.edits.len(), 1);
        assert_eq!(changeset.edits[0].op(), EditOp::Create);
        assert_eq!(changeset.edits[0].path(), "app/routes/ping.ts");
    }
}
