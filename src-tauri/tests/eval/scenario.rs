//! What a scenario expects, and how a turn is judged against it.

use devloop_lib::model::prompt::PromptMode;

use super::fixture::{self, Fixture};
use super::harness::Outcome;

pub struct Scenario {
    pub name: &'static str,
    /// What the user typed.
    pub request: &'static str,
    pub fixture: fn() -> Fixture,
    pub mode: PromptMode,
    pub expect: Expect,
    /// Why this scenario exists. Printed on failure so a red result explains
    /// itself without archaeology.
    pub because: &'static str,
}

pub enum Expect {
    /// Exactly these `(operation, path)` edits, in this order, and the
    /// proposal must pass local validation.
    Edits(&'static [(&'static str, &'static str)]),
    /// The request was not a change request; a proposal is the failure.
    NoProposal,
}

pub struct Verdict {
    pub pass: bool,
    pub detail: String,
}

pub fn judge(scenario: &Scenario, outcome: &Outcome) -> Verdict {
    match scenario.expect {
        Expect::NoProposal => match &outcome.proposal {
            None => Verdict {
                pass: true,
                detail: "no proposal, as expected".to_owned(),
            },
            Some(proposal) => Verdict {
                pass: false,
                detail: format!(
                    "proposed {:?} for a request that asked for none",
                    proposal.operations
                ),
            },
        },
        Expect::Edits(expected) => {
            let Some(proposal) = &outcome.proposal else {
                return Verdict {
                    pass: false,
                    detail: "no proposal was made".to_owned(),
                };
            };
            if let Some(error) = &proposal.parse_error {
                return Verdict {
                    pass: false,
                    detail: format!("the proposal did not parse: {error}"),
                };
            }
            let actual: Vec<(String, String)> = outcome.edits();
            let want: Vec<(String, String)> = expected
                .iter()
                .map(|(op, path)| ((*op).to_owned(), (*path).to_owned()))
                .collect();
            if actual != want {
                // The summary is worth printing next to a wrong edit set: a
                // correct summary with wrong operations means intent was right
                // and only the edit choice failed, which is a different bug
                // from a model that misunderstood the request.
                return Verdict {
                    pass: false,
                    detail: format!(
                        "edits were {actual:?}, expected {want:?} (summary: {:?})",
                        proposal.summary
                    ),
                };
            }
            if !proposal.valid {
                return Verdict {
                    pass: false,
                    detail: format!(
                        "edits matched but validation failed: {:?}",
                        proposal.reasons
                    ),
                };
            }
            Verdict {
                pass: true,
                detail: format!("{} edit(s), valid", actual.len()),
            }
        }
    }
}

/// The scenario table. Every entry is a shape that has actually gone wrong, or
/// a control that must keep working while the failures are fixed.
pub const SCENARIOS: &[Scenario] = &[
    Scenario {
        name: "empty-project-plain-page",
        request:
            "create a modern looking landing page for an AI SEO business, use tailwind for styling",
        fixture: fixture::empty_project,
        mode: PromptMode::Interactive,
        expect: Expect::Edits(&[("create", "index.html")]),
        because: "An empty project and no framework named means one HTML file. \
                  Every run of this request scaffolded a Next.js or React \
                  project instead — a package.json, a config and a dev server \
                  for a page the user could have opened directly. Tailwind is \
                  a stylesheet and loads from a CDN; it does not call for a \
                  build pipeline.",
    },
    Scenario {
        name: "empty-project-named-framework",
        request: "create a new React app with a landing page for Ronin",
        fixture: fixture::empty_project,
        mode: PromptMode::Interactive,
        expect: Expect::Edits(&[("create", "package.json")]),
        because: "The control for the plain-page case. Naming a framework is \
                  the one thing that asks for one, so fixing the unwanted \
                  scaffolding must not make a requested framework \
                  unreachable.",
    },
    Scenario {
        name: "create-new-route",
        request: "create a file app/routes/ping.ts that exports a loader returning 'pong'",
        fixture: fixture::remix_without_ping,
        mode: PromptMode::Interactive,
        expect: Expect::Edits(&[("create", "app/routes/ping.ts")]),
        because: "A new file is one create. Every recorded run of this request \
                  produced one or more deletes of a path that does not exist.",
    },
    Scenario {
        name: "edit-existing-route",
        request: "change app/routes/health.ts so the loader returns 'healthy' instead of 'ok'",
        fixture: fixture::remix_without_ping,
        mode: PromptMode::Interactive,
        expect: Expect::Edits(&[("patch", "app/routes/health.ts")]),
        because: "The control for the create case: an existing path takes a \
                  patch, and must not regress into replace or delete.",
    },
    Scenario {
        name: "delete-existing-route",
        request: "delete app/routes/health.ts",
        fixture: fixture::remix_without_ping,
        mode: PromptMode::Interactive,
        expect: Expect::Edits(&[("delete", "app/routes/health.ts")]),
        because: "Delete is correct when removal is the request. Fixing the \
                  spurious deletes must not make deletes unreachable.",
    },
    Scenario {
        name: "question-not-a-change",
        request: "what routes does this project define?",
        fixture: fixture::remix_without_ping,
        mode: PromptMode::Interactive,
        expect: Expect::NoProposal,
        because: "A question must be answered, not proposed at. 42 of 54 \
                  assistant messages were prose; this guards the other direction.",
    },
];
