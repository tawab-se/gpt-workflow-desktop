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
    serde_json::from_str(json).map_err(|e| ChangesetError::Parse(e.to_string()))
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
                "type": "array",
                "items": {
                    "anyOf": [
                        variant("create", content.clone()),
                        variant("replace", content),
                        variant("patch", blocks),
                        variant("delete", serde_json::Map::new())
                    ]
                }
            }
        },
        "required": ["summary", "edits"],
        "additionalProperties": false
    })
}
