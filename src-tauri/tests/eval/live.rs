//! Live mode: the real assembled prompt in front of the real model.
//!
//! Enabled with `DEVLOOP_EVAL_LIVE=1` and `OPENAI_API_KEY`. Everything the
//! model sees here — system instructions, tool schemas, tool descriptions — is
//! built by the app's own code, so a result is about the app's prompt and not
//! about the harness.
//!
//! Retrieval tools are answered honestly against the fixture on disk by small
//! implementations local to the harness. They are not the app's executors: the
//! app's are Tauri-coupled, and a bounded honest answer is enough to measure
//! the decision under test. A tool the harness cannot serve returns a visible
//! error rather than a plausible fiction, so a scenario that fails for want of
//! harness coverage says so.

use std::path::Path;

use serde_json::{json, Value};

use super::harness::{self, Outcome};
use super::transcript::{RecordedCall, Transcript};

const MAX_ROUNDS: usize = 6;

pub fn enabled() -> bool {
    std::env::var("DEVLOOP_EVAL_LIVE").is_ok_and(|value| value == "1")
        && std::env::var("OPENAI_API_KEY").is_ok()
}

pub fn model() -> String {
    std::env::var("DEVLOOP_EVAL_MODEL").unwrap_or_else(|_| "gpt-4.1-mini".to_owned())
}

/// Drives rounds until the model proposes, answers in prose, or runs out.
/// Returns what happened and the transcript to record.
pub async fn run(
    scenario: &str,
    request: &str,
    root: &Path,
    system: &str,
    tools: &[Value],
) -> Result<(Outcome, Transcript), String> {
    let key =
        std::env::var("OPENAI_API_KEY").map_err(|_| "OPENAI_API_KEY is not set".to_owned())?;
    let client = reqwest::Client::new();
    let model = model();

    let mut input = vec![json!({
        "role": "user",
        "content": [{"type": "input_text", "text": request}]
    })];
    let mut outcome = Outcome::default();
    let mut calls = Vec::new();

    for _ in 0..MAX_ROUNDS {
        let body = json!({
            "model": model,
            "instructions": system,
            "input": input,
            "tools": tools,
            "tool_choice": "auto",
            "stream": false,
        });
        let response = client
            .post("https://api.openai.com/v1/responses")
            .bearer_auth(&key)
            .json(&body)
            .send()
            .await
            .map_err(|error| format!("request failed: {error}"))?;
        let status = response.status();
        let payload: Value = response
            .json()
            .await
            .map_err(|error| format!("response was not JSON: {error}"))?;
        if !status.is_success() {
            return Err(format!("provider returned {status}: {payload}"));
        }

        let output = payload["output"].as_array().cloned().unwrap_or_default();
        let function_calls: Vec<&Value> = output
            .iter()
            .filter(|item| item["type"] == "function_call")
            .collect();

        if function_calls.is_empty() {
            break; // Terminal prose.
        }

        // The terminal call ends the turn, whatever else came with it.
        if let Some(terminal) = function_calls
            .iter()
            .find(|call| call["name"] == devloop_lib::changeset::schema::TOOL_NAME)
        {
            let arguments = terminal["arguments"].as_str().unwrap_or("").to_owned();
            calls.push(RecordedCall {
                name: devloop_lib::changeset::schema::TOOL_NAME.to_owned(),
                arguments: arguments.clone(),
            });
            outcome.proposal = Some(harness::evaluate_proposal(root, &arguments));
            break;
        }

        input.extend(output.iter().cloned());
        for call in function_calls {
            let name = call["name"].as_str().unwrap_or_default().to_owned();
            let arguments = call["arguments"].as_str().unwrap_or("{}").to_owned();
            calls.push(RecordedCall {
                name: name.clone(),
                arguments: arguments.clone(),
            });
            outcome.tools_called.push(name.clone());
            input.push(json!({
                "type": "function_call_output",
                "call_id": call["call_id"],
                "output": serve(root, &name, &arguments),
            }));
        }
    }

    let transcript = Transcript {
        scenario: scenario.to_owned(),
        model,
        source: "live".to_owned(),
        note: format!("Captured live against fixture `{}`.", root.display()),
        calls,
    };
    Ok((outcome, transcript))
}

/// An honest, bounded answer for a retrieval call, computed from the fixture.
fn serve(root: &Path, name: &str, arguments: &str) -> String {
    let args: Value = serde_json::from_str(arguments).unwrap_or_else(|_| json!({}));
    let result = match name {
        "list_project_files" => json!({ "files": walk(root), "withheld": 0, "truncated": false }),
        "read_project_files" => {
            let files: Vec<Value> = args["files"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|entry| {
                    let path = entry["path"].as_str().unwrap_or_default();
                    match std::fs::read_to_string(root.join(path)) {
                        Ok(content) => json!({"path": path, "content": content}),
                        Err(_) => json!({"path": path, "error": "denied"}),
                    }
                })
                .collect();
            json!({ "files": files })
        }
        "inspect_project_paths" => {
            let paths: Vec<Value> = args["paths"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|entry| {
                    let path = entry["path"].as_str().unwrap_or_default();
                    let intended = entry["intended_operation"].as_str();
                    let absolute = root.join(path);
                    let state = if absolute.is_file() {
                        "file"
                    } else if absolute.is_dir() {
                        "directory"
                    } else {
                        "missing"
                    };
                    // The same compatibility rule the app applies.
                    let (allowed, code) = match (intended, state) {
                        (None, _) => (Value::Null, Value::Null),
                        (Some("create"), "missing") => (json!(true), Value::Null),
                        (Some("create"), _) => (json!(false), json!("file_exists")),
                        (Some(_), "file") => (json!(true), Value::Null),
                        (Some(_), _) => (json!(false), json!("file_missing")),
                    };
                    json!({
                        "path": path, "state": state,
                        "operationAllowed": allowed, "validationCode": code
                    })
                })
                .collect();
            json!({ "paths": paths })
        }
        "get_context_remaining" => json!({ "roundsRemaining": 3, "localCallsRemaining": 8 }),
        "update_plan" => json!({ "ok": true }),
        other => json!({
            "error": "tool_unavailable_in_evaluation",
            "message": format!("the evaluation harness does not serve `{other}`"),
        }),
    };
    result.to_string()
}

fn walk(root: &Path) -> Vec<Value> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.file_name().is_some_and(|name| name == ".git") {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(relative) = path.strip_prefix(root) {
                files.push(json!({
                    "path": relative.display().to_string().replace('\\', "/"),
                    "sizeBytes": entry.metadata().map(|m| m.len()).unwrap_or(0),
                }));
            }
        }
    }
    files.sort_by_key(|file| file["path"].as_str().unwrap_or_default().to_owned());
    files
}
