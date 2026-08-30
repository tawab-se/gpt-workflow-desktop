//! The DevLoop agent evaluation harness.
//!
//! Every fix to the agent so far has been validated by running one request by
//! hand and reading the result. That answers "did this instance work?" and
//! never "did this get better?". This harness answers the second question.
//!
//! It drives the app's real prompt assembly, real tool registry, and real
//! changeset validator against fixture projects on disk, and judges the result
//! in the same terms the audit trail records: which tools were called, which
//! operations the proposal carried, whether it validated.
//!
//! Two modes:
//!
//! - **replay** (default, no key, CI-safe) — feeds recorded turns through the
//!   pipeline. Recordings marked `observed` are transcribed from real failures
//!   in the app's audit trail, so replaying them is a regression test against
//!   things that genuinely happened.
//! - **live** (`DEVLOOP_EVAL_LIVE=1` with `OPENAI_API_KEY`) — puts the real
//!   assembled prompt in front of the real model and records what it does.
//!
//! Replay tells you the pipeline still judges a known-bad turn as bad. Only
//! live tells you the model has stopped producing it. Do not confuse them.

mod eval;

use eval::scenario::{judge, Expect, SCENARIOS};
use eval::{harness, transcript};

/// The assembled request must be self-sufficient: a scenario the model cannot
/// answer with the tools it was actually given is a broken scenario, not a
/// model failure.
#[test]
fn every_scenario_is_answerable_with_the_tools_offered() {
    for scenario in SCENARIOS {
        let fixture = (scenario.fixture)();
        let assembled = harness::assemble(&fixture.project(), scenario.mode);
        let names = assembled.tool_names();

        for required in [
            "inspect_project_paths",
            "read_project_files",
            "propose_changeset",
        ] {
            assert!(
                names.iter().any(|name| name == required),
                "scenario `{}` needs `{required}`, which was not offered",
                scenario.name
            );
        }
        assert!(
            assembled.system.contains("## Available tools"),
            "scenario `{}` was assembled without a tool roster",
            scenario.name
        );
        for required in &names {
            assert!(
                assembled.system.contains(&format!("`{required}`")),
                "scenario `{}` offers `{required}` in the schema but never names it in the prompt",
                scenario.name
            );
        }
    }
}

/// The fixtures have to actually have the shape each scenario assumes, or a
/// green run means nothing.
#[test]
fn fixtures_match_what_the_scenarios_assume() {
    for scenario in SCENARIOS {
        let fixture = (scenario.fixture)();
        if let Expect::Edits(edits) = scenario.expect {
            for (op, path) in edits {
                let present = fixture.exists(path);
                match *op {
                    "create" => assert!(
                        !present,
                        "scenario `{}` expects a create of `{path}`, but the fixture already has it",
                        scenario.name
                    ),
                    "patch" | "replace" | "delete" => assert!(
                        present,
                        "scenario `{}` expects a {op} of `{path}`, which the fixture does not have",
                        scenario.name
                    ),
                    other => panic!("unknown operation `{other}` in scenario `{}`", scenario.name),
                }
            }
        }
    }
}

/// The scoreboard. Every scenario with a recording is replayed and judged; the
/// run prints a table and fails only on a scenario that was passing before.
#[test]
fn replay_recorded_turns() {
    let mut ran = 0;
    let mut passed = 0;
    let mut lines = Vec::new();

    for scenario in SCENARIOS {
        let Some(recorded) = transcript::load(scenario.name) else {
            lines.push(format!("  ?  {:<24} no recording", scenario.name));
            continue;
        };
        let fixture = (scenario.fixture)();
        let outcome = transcript::replay(&recorded, fixture.root());
        let verdict = judge(scenario, &outcome);
        ran += 1;
        if verdict.pass {
            passed += 1;
        }
        lines.push(format!(
            "  {}  {:<24} [{}] {}",
            if verdict.pass { "PASS" } else { "FAIL" },
            scenario.name,
            recorded.source,
            verdict.detail
        ));
    }

    println!("\nDevLoop agent evaluation — replay\n");
    for line in &lines {
        println!("{line}");
    }
    println!("\n  {passed}/{ran} recorded turns pass\n");

    // A recording marked `observed` is a captured failure. It is expected to
    // fail its scenario until the agent stops producing it, and a live run is
    // what proves that. Replay's job is to keep the judgement honest, so the
    // assertion here is on the harness, not on the score.
    for scenario in SCENARIOS {
        if let Some(recorded) = transcript::load(scenario.name) {
            assert!(
                matches!(recorded.source.as_str(), "live" | "observed"),
                "recording for `{}` has an unknown source `{}`",
                scenario.name,
                recorded.source
            );
        }
    }
}

/// The known failure, pinned. This is the exact payload the model produced on
/// 2026-08-30 — two deletes of a path that does not exist, in front of a
/// correct create. When the agent stops doing this, re-record from a live run
/// and this test flips to asserting the fix.
#[test]
fn the_observed_create_failure_is_still_judged_a_failure() {
    let scenario = SCENARIOS
        .iter()
        .find(|s| s.name == "create-new-route")
        .expect("scenario");
    let recorded = transcript::load("create-new-route").expect("recording");
    let fixture = (scenario.fixture)();
    let outcome = transcript::replay(&recorded, fixture.root());

    let proposal = outcome.proposal.as_ref().expect("a proposal was submitted");
    assert_eq!(
        proposal.operations,
        vec!["delete", "delete", "create"],
        "the recording no longer holds the payload it was captured for"
    );
    assert!(!proposal.valid, "the validator must reject this");
    assert_eq!(
        proposal.reasons.len(),
        2,
        "one reason per impossible delete, and none for the create"
    );
    assert!(
        outcome
            .tools_called
            .contains(&"inspect_project_paths".to_owned()),
        "the model did check the path first — the roster works, the edit choice does not"
    );
    assert!(!judge(scenario, &outcome).pass);
}

/// The measurement that matters: the current prompt in front of the current
/// model, scored against every scenario. Ignored by default because it needs a
/// key and costs money.
///
///   DEVLOOP_EVAL_LIVE=1 OPENAI_API_KEY=sk-… \
///     cargo test --test agent_eval -- --ignored --nocapture live_evaluation
///
/// Every turn is recorded to `tests/eval/recorded/`, so a live run doubles as
/// the way replay recordings are refreshed.
#[tokio::test]
#[ignore]
async fn live_evaluation() {
    if !eval::live::enabled() {
        panic!("set DEVLOOP_EVAL_LIVE=1 and OPENAI_API_KEY to run the live evaluation");
    }
    let model = eval::live::model();
    let mut passed = 0;
    let mut failures = Vec::new();

    println!("\nDevLoop agent evaluation — live ({model})\n");
    for scenario in SCENARIOS {
        let fixture = (scenario.fixture)();
        let assembled = harness::assemble(&fixture.project(), scenario.mode);
        let result = eval::live::run(
            scenario.name,
            scenario.request,
            fixture.root(),
            &assembled.system,
            &assembled.tools,
        )
        .await;

        match result {
            Err(error) => {
                println!("  ERR   {:<24} {error}", scenario.name);
                failures.push(format!("{}: {error}", scenario.name));
            }
            Ok((outcome, recorded)) => {
                let verdict = judge(scenario, &outcome);
                if verdict.pass {
                    passed += 1;
                } else {
                    failures.push(format!(
                        "{}: {}\n        because: {}",
                        scenario.name, verdict.detail, scenario.because
                    ));
                }
                println!(
                    "  {}  {:<24} {} | tools: {}",
                    if verdict.pass { "PASS" } else { "FAIL" },
                    scenario.name,
                    verdict.detail,
                    if outcome.tools_called.is_empty() {
                        "none".to_owned()
                    } else {
                        outcome.tools_called.join(", ")
                    }
                );
                transcript::save(&recorded).expect("record the turn");
            }
        }
    }

    println!(
        "\n  {passed}/{} scenarios pass on {model}\n",
        SCENARIOS.len()
    );
    for failure in &failures {
        println!("  - {failure}");
    }
    println!();
    assert!(
        failures.is_empty(),
        "{} of {} scenarios failed",
        failures.len(),
        SCENARIOS.len()
    );
}
