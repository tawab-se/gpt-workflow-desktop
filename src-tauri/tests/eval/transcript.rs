//! Recorded turns, so the harness runs in CI without an API key.
//!
//! A recording is what a model actually emitted — either captured from a live
//! run, or transcribed from the app's own audit trail after a real failure.
//! Replaying it answers "does the pipeline judge this correctly?"; only a live
//! run answers "does the model still do this?". Both matter, and the `source`
//! field keeps them from being confused.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::harness::{self, Outcome};

#[derive(Debug, Serialize, Deserialize)]
pub struct Transcript {
    pub scenario: String,
    pub model: String,
    /// `live` — captured from a provider call.
    /// `observed` — transcribed from a real failure in the app's audit trail.
    pub source: String,
    /// What the turn was recorded against, for the reader.
    pub note: String,
    pub calls: Vec<RecordedCall>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RecordedCall {
    pub name: String,
    pub arguments: String,
}

pub fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("eval")
        .join("recorded")
}

pub fn load(scenario: &str) -> Option<Transcript> {
    let path = dir().join(format!("{scenario}.json"));
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw)
        .map_err(|error| panic!("recorded transcript for `{scenario}` is malformed: {error}"))
        .ok()
}

pub fn save(transcript: &Transcript) -> std::io::Result<()> {
    let dir = dir();
    std::fs::create_dir_all(&dir)?;
    let json = serde_json::to_string_pretty(transcript).expect("serialize");
    std::fs::write(dir.join(format!("{}.json", transcript.scenario)), json)
}

/// Replays a transcript into the same Outcome shape a live run produces.
pub fn replay(transcript: &Transcript, root: &std::path::Path) -> Outcome {
    let mut outcome = Outcome::default();
    for call in &transcript.calls {
        if call.name == devloop_lib::changeset::schema::TOOL_NAME {
            outcome.proposal = Some(harness::evaluate_proposal(root, &call.arguments));
        } else if harness::is_retrieval_tool(&call.name) {
            outcome.tools_called.push(call.name.clone());
        }
    }
    outcome
}
