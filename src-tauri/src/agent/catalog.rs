//! The declarative tool catalog, loaded from `tools.json`.
//!
//! Before this existed a single tool was defined in five places — a name
//! constant, a `TOOL_CATALOG` entry, a `DESC_*` string, a `json!` schema inside
//! `specs()`, and a roster line — all inside one 2000-line Rust file. Changing
//! a description or a schema meant editing Rust in five places and rebuilding,
//! and nothing checked that the five agreed.
//!
//! Now a tool is one JSON object. The gate, authority, budget, description,
//! roster line, and wire schema live together, and the tests below hold the
//! invariants that the scattered version could not express — above all that no
//! schema contains a union.

use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::Value;

const TOOLS_JSON: &str = include_str!("tools.json");

#[derive(Debug, Deserialize)]
pub struct Catalog {
    pub version: String,
    #[allow(dead_code)]
    #[serde(default)]
    pub notes: Vec<String>,
    pub tools: Vec<Declared>,
}

#[derive(Debug, Deserialize)]
pub struct Declared {
    pub name: String,
    pub authority: Authority,
    pub budget: Budget,
    pub gate: Gate,
    /// The one-line routing entry rendered into the prompt's tool roster.
    pub roster: String,
    /// The contract the model reads on the tool itself.
    pub description: String,
    /// The exact JSON Schema put on the wire.
    pub parameters: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Authority {
    ReadProject,
    ReadExternal,
    MutateProposalOverlay,
    ControlTurn,
    VerifyProposal,
    FinalizeProposal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Budget {
    Metadata,
    Content,
    Hosted,
    Terminal,
}

/// What must be true of the request for the tool to be offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gate {
    Always,
    Proposal,
    ProposalAndGit,
    Probe,
    Git,
    Diagnostics,
    Interactive,
    WebSearch,
}

pub fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        serde_json::from_str(TOOLS_JSON).expect("tools.json is malformed — see catalog::tests")
    })
}

pub fn find(name: &str) -> Option<&'static Declared> {
    catalog().tools.iter().find(|tool| tool.name == name)
}

/// The provider-facing schema for one declared tool.
pub fn spec(tool: &Declared) -> Value {
    serde_json::json!({
        "type": "function",
        "name": tool.name,
        "description": tool.description,
        "strict": true,
        "parameters": tool.parameters,
    })
}

/// Every `anyOf`/`oneOf`/`allOf` found anywhere in a schema, by JSON pointer.
/// A union is the one construct this catalog forbids: under strict decoding it
/// makes the model choose a shape by emitting a discriminator token, and it
/// reliably picks whichever branch closes the object soonest.
#[cfg_attr(not(test), allow(dead_code))]
fn unions(schema: &Value, path: String, found: &mut Vec<String>) {
    match schema {
        Value::Object(map) => {
            for key in ["anyOf", "oneOf", "allOf"] {
                if map.contains_key(key) {
                    found.push(format!("{path}/{key}"));
                }
            }
            for (key, value) in map {
                unions(value, format!("{path}/{key}"), found);
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                unions(item, format!("{path}/{index}"), found);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// The invariant this whole file exists for. Every proposal DevAssist has
    /// ever produced collapsed to `delete`, the only branch of the edit union
    /// that did not require a third, large field. No schema may contain a union.
    #[test]
    fn no_schema_contains_a_union() {
        for tool in &catalog().tools {
            let mut found = Vec::new();
            unions(&tool.parameters, String::new(), &mut found);
            assert!(
                found.is_empty(),
                "`{}` has a union at {found:?} — an operation is chosen by picking \
                 a tool, never by a tag inside a union",
                tool.name
            );
        }
    }

    /// Strict decoding requires a closed object with every property required,
    /// at every level. A schema that violates it is rejected at request time,
    /// which surfaces as a provider error rather than a bad proposal.
    #[test]
    fn every_object_is_closed_and_fully_required() {
        fn check(tool: &str, schema: &Value, path: &str) {
            let Some(map) = schema.as_object() else {
                return;
            };
            if map.get("type").and_then(Value::as_str) == Some("object") {
                assert_eq!(
                    map.get("additionalProperties"),
                    Some(&Value::Bool(false)),
                    "`{tool}`{path} must set additionalProperties: false"
                );
                let properties: HashSet<&str> = map
                    .get("properties")
                    .and_then(Value::as_object)
                    .map(|properties| properties.keys().map(String::as_str).collect())
                    .unwrap_or_default();
                let required: HashSet<&str> = map
                    .get("required")
                    .and_then(Value::as_array)
                    .map(|items| items.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                assert_eq!(
                    properties, required,
                    "`{tool}`{path} must list every property in `required`"
                );
            }
            if let Some(properties) = map.get("properties").and_then(Value::as_object) {
                for (name, value) in properties {
                    check(tool, value, &format!("{path}/{name}"));
                }
            }
            if let Some(items) = map.get("items") {
                check(tool, items, &format!("{path}/items"));
            }
        }
        for tool in &catalog().tools {
            check(&tool.name, &tool.parameters, "");
        }
    }

    /// A description states when to reach for the tool, not only what it
    /// returns. The tools that lacked a `Trigger:` clause were never once
    /// selected by the model across the app's entire recorded history.
    #[test]
    fn every_description_states_purpose_and_trigger() {
        for tool in &catalog().tools {
            assert!(
                tool.description.contains("Purpose:"),
                "`{}` has no Purpose clause",
                tool.name
            );
            assert!(
                tool.description.contains("Trigger:"),
                "`{}` has no Trigger clause",
                tool.name
            );
        }
    }

    #[test]
    fn names_are_unique_and_roster_lines_present() {
        let mut seen = HashSet::new();
        for tool in &catalog().tools {
            assert!(seen.insert(&tool.name), "`{}` is declared twice", tool.name);
            assert!(
                !tool.roster.trim().is_empty(),
                "`{}` has no roster line",
                tool.name
            );
            assert!(
                !tool.roster.ends_with('.'),
                "`{}` roster line reads as a fragment, not a sentence",
                tool.name
            );
        }
    }

    /// The four edit tools replace a single `propose_changeset(edits: anyOf[…])`.
    /// Each carries exactly one operation, so the operation is chosen by tool
    /// selection — something models do reliably.
    #[test]
    fn each_edit_operation_has_its_own_tool() {
        for (name, required) in [
            ("create_file", vec!["path", "content"]),
            ("replace_file", vec!["path", "content"]),
            ("patch_file", vec!["path", "blocks"]),
            ("delete_file", vec!["path"]),
        ] {
            let tool = find(name).unwrap_or_else(|| panic!("`{name}` is not declared"));
            let actual: Vec<&str> = tool.parameters["required"]
                .as_array()
                .expect("required")
                .iter()
                .filter_map(Value::as_str)
                .collect();
            assert_eq!(actual, required, "`{name}` has the wrong required fields");
            assert_eq!(tool.authority, Authority::MutateProposalOverlay);
            assert_eq!(tool.gate, Gate::Proposal);
        }
    }

    /// `delete_file` is the one tool a model reaches for by mistake, so its
    /// description has to rule out the mistake explicitly.
    #[test]
    fn delete_rules_out_being_used_as_preparation() {
        let delete = find("delete_file").expect("delete_file");
        assert!(delete.description.contains("Never as preparation"));
        assert!(delete.description.contains("nothing cleared first"));
    }

    /// The defect, now closed. The terminal `propose_changeset` schema used to
    /// be `anyOf[array of anyOf[create|replace|patch|delete], null]`, in which
    /// `delete` was the only branch that closed at two required fields while
    /// every other branch committed the decoder to a third, large string. Every
    /// proposal the app produced chose `delete`.
    ///
    /// The same walker that guards this catalog now guards that schema, and the
    /// arity is uniform, so no operation is cheaper to emit than another.
    #[test]
    fn the_terminal_schema_is_union_free_and_uniform() {
        let schema = crate::changeset::schema::json_schema();
        let mut found = Vec::new();
        unions(&schema, String::new(), &mut found);
        assert!(
            found.is_empty(),
            "the terminal schema still contains a union at {found:?}"
        );

        let item = &schema["properties"]["edits"]["items"];
        let required = item["required"].as_array().expect("required");
        assert_eq!(
            required.len(),
            4,
            "every operation must cost the same four keys to emit"
        );
        let ops = item["properties"]["op"]["enum"]
            .as_array()
            .expect("op enum")
            .len();
        assert_eq!(ops, 4, "all four operations stay reachable");
    }

    #[test]
    fn the_catalog_is_versioned() {
        assert!(catalog().version.starts_with("devloop-tools-v"));
    }
}

/// The registry, the prompt roster, and the wire schemas all resolve the four
/// edit tools through this file, so these check the wiring rather than the
/// declaration.
#[cfg(test)]
mod wiring_tests {
    use super::*;
    use crate::agent::tools::{self, Availability, ToolRegistry, DECLARED_TOOLS, EDIT_TOOLS};

    fn proposal_registry() -> ToolRegistry {
        ToolRegistry::from_parts(
            Availability {
                probe: false,
                git: true,
                diagnostics: false,
            },
            true,
            false,
            true,
            true,
        )
    }

    #[test]
    fn the_four_edit_tools_are_offered_when_a_proposal_is_allowed() {
        let registry = proposal_registry();
        for name in EDIT_TOOLS {
            assert!(registry.allows(name), "`{name}` is not offered");
        }
    }

    /// No draft, no edits: without the proposal capability these must vanish
    /// rather than fail at call time.
    #[test]
    fn the_edit_tools_disappear_without_the_proposal_capability() {
        let registry = ToolRegistry::from_parts(
            Availability {
                probe: false,
                git: true,
                diagnostics: false,
            },
            true,
            false,
            false,
            true,
        );
        for name in EDIT_TOOLS {
            assert!(!registry.allows(name), "`{name}` leaked without a proposal");
        }
    }

    /// The schema on the wire is the one in tools.json, not a second copy.
    #[test]
    fn the_wire_schema_comes_from_the_declaration() {
        let specs = proposal_registry().response_specs(serde_json::json!({"name": "x"}));
        for name in EDIT_TOOLS {
            let declared = find(name).expect("declared");
            let spec = specs
                .iter()
                .find(|spec| spec["name"] == name)
                .unwrap_or_else(|| panic!("`{name}` is not on the wire"));
            assert_eq!(spec["parameters"], declared.parameters);
            assert_eq!(spec["description"], declared.description.as_str());
            assert_eq!(spec["strict"], serde_json::json!(true));
        }
    }

    /// Every offered tool is named in the prompt, and the four edit tools take
    /// their roster line from the same declaration as their schema.
    #[test]
    fn the_roster_comes_from_the_declaration() {
        let registry = proposal_registry();
        let rendered = tools::roster(&registry.available_names());
        for name in EDIT_TOOLS {
            let declared = find(name).expect("declared");
            assert!(
                rendered.contains(&format!("- `{name}` — {}", declared.roster)),
                "`{name}` roster line does not match tools.json"
            );
        }
    }

    /// The whole point: an operation is picked by choosing a tool, so no schema
    /// the model sees asks it to pick one by emitting a tag inside a union.
    /// Every tool declared in tools.json reaches the wire with the schema and
    /// description it declares — no second copy anywhere.
    #[test]
    fn every_declared_tool_is_wired_from_the_declaration() {
        let registry = ToolRegistry::from_parts(
            Availability {
                probe: true,
                git: true,
                diagnostics: true,
            },
            true,
            true,
            true,
            true,
        );
        let specs = registry.response_specs(serde_json::json!({"name": "x"}));
        for name in DECLARED_TOOLS {
            let declared = find(name).unwrap_or_else(|| panic!("`{name}` is not declared"));
            let spec = specs
                .iter()
                .find(|spec| spec["name"] == name)
                .unwrap_or_else(|| panic!("`{name}` is declared but never reaches the wire"));
            assert_eq!(
                spec["parameters"], declared.parameters,
                "`{name}` schema drifted"
            );
            assert_eq!(spec["description"], declared.description.as_str());
        }
    }

    /// The overview and the command list answer questions about the project
    /// itself, so they are available even when no change is being proposed.
    #[test]
    fn project_understanding_tools_do_not_need_a_proposal() {
        let registry = ToolRegistry::from_parts(
            Availability {
                probe: false,
                git: false,
                diagnostics: false,
            },
            true,
            false,
            false,
            true,
        );
        assert!(registry.allows("get_project_overview"));
        assert!(registry.allows("list_project_commands"));
    }

    /// Reaching outside the project rides one switch, the same one hosted web
    /// search uses.
    #[test]
    fn fetch_url_is_gated_with_external_access() {
        let availability = Availability {
            probe: false,
            git: true,
            diagnostics: false,
        };
        let off = ToolRegistry::from_parts(availability, true, false, true, true);
        assert!(
            !off.allows("fetch_url"),
            "fetch_url leaked with external access off"
        );
        assert!(!off
            .response_specs(serde_json::json!({"name": "x"}))
            .iter()
            .any(|spec| spec["name"] == "fetch_url"));

        let on = ToolRegistry::from_parts(availability, true, true, true, true);
        assert!(on.allows("fetch_url"));
        assert!(on
            .response_specs(serde_json::json!({"name": "x"}))
            .iter()
            .any(|spec| spec["name"] == "fetch_url"));
    }

    #[test]
    fn nothing_on_the_wire_carries_a_union() {
        let changeset = crate::model::prompt::changeset_tool();
        let specs = proposal_registry().response_specs(serde_json::json!({
            "type": "function",
            "name": changeset.name,
            "description": changeset.description,
            "strict": true,
            "parameters": changeset.parameters,
        }));
        let mut offenders = Vec::new();
        for spec in &specs {
            let name = spec["name"].as_str().unwrap_or("?").to_owned();
            let mut found = Vec::new();
            unions(&spec["parameters"], String::new(), &mut found);
            if !found.is_empty() {
                offenders.push(format!("{name}{found:?}"));
            }
        }
        assert!(
            offenders.is_empty(),
            "these tools still make the model choose a shape from a union: {offenders:?}"
        );
    }
}
