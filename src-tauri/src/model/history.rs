//! Deterministic, local conversation-history compaction (V3 Phase 5).
//!
//! Long conversations are bounded before provider rendering without a
//! summarization model call, memory store, embeddings, or a new setting. Older
//! state is represented by a compact ledger built from authoritative Store
//! facts; the newest complete messages are kept verbatim within a token
//! budget. The current request, active repair/reformat feedback, and current
//! structured evidence are never part of this compaction — they are supplied
//! separately by the caller and stay outside `history`.
//!
//! This module is pure: it takes already-loaded rows and pre-queried Store
//! facts and returns the same result for the same input, so the ledger and the
//! cutoff are reproducible for a given database state.

use std::collections::HashMap;

use crate::model::HistoryMessage;
use crate::store::messages::{DeliveryStatus, Message, Role};

use super::prompt::ChangesetSummary;

/// The token stand-in used everywhere else in the codebase: chars / 4.
fn estimate_tokens(text: &str) -> i64 {
    (text.chars().count() as i64 / 4).max(1)
}

/// The typed policy applied to conversation history before provider rendering.
/// Derived from the existing context ceiling — never a new user setting.
#[derive(Debug, Clone, Copy)]
pub struct HistoryPolicy {
    /// The internal token allocation for verbatim recent history plus the
    /// ledger. Independent of any provider's context window (unknown for
    /// Custom providers).
    pub max_history_tokens: i64,
    /// How many of the newest eligible messages to keep verbatim when possible.
    pub recent_message_floor: usize,
    /// The most ledger records of any one kind to emit before dropping oldest.
    pub max_ledger_items: usize,
    /// The bounded length of any single excerpt (user request or decision).
    pub max_item_chars: usize,
}

impl HistoryPolicy {
    /// Derives the policy from the guard context ceiling with a conservative
    /// internal allocation: history takes about half of the retrieved-context
    /// ceiling, clamped so it always leaves room for core/runtime
    /// instructions, retrieved context, the current input, tool schemas, and
    /// the expected completion.
    pub fn from_context_ceiling(max_context_tokens: i64) -> Self {
        let derived = (max_context_tokens / 2).clamp(2_000, 12_000);
        Self {
            max_history_tokens: derived,
            recent_message_floor: 6,
            max_ledger_items: 20,
            max_item_chars: 400,
        }
    }
}

/// One older run's terminal facts, pre-queried from the Store.
#[derive(Debug, Clone)]
pub struct LedgerRun {
    pub id: i64,
    pub status: String,
    pub failed_stage: Option<String>,
    pub attempts_used: i64,
    pub attempts_limit: i64,
    pub cost_usd: f64,
}

/// One older changeset's facts, pre-queried from the Store. Bodies are never
/// included — only the summary line, status, origin, attempt, and paths.
#[derive(Debug, Clone)]
pub struct LedgerChangeset {
    pub id: i64,
    pub summary: String,
    pub status: String,
    pub origin: String,
    pub attempt: i64,
    pub paths: Vec<String>,
    pub run: Option<LedgerRun>,
}

/// Authoritative Store facts for the ledger, assembled by the caller (which
/// owns the database handle). Passing them in keeps this module pure.
#[derive(Debug, Clone)]
pub struct LedgerFacts {
    pub project_name: String,
    pub conversation_id: i64,
    pub changesets: Vec<LedgerChangeset>,
}

/// Content-safe counts describing what compaction produced.
#[derive(Debug, Clone, Copy, Default)]
pub struct HistoryStats {
    pub total_messages: usize,
    pub recent_included: usize,
    pub ledger_represented: usize,
    pub omitted: usize,
    pub ledger_tokens: i64,
    pub history_tokens: i64,
    pub cutoff_message_id: Option<i64>,
}

/// The compacted history plus its content-safe stats.
#[derive(Debug, Clone)]
pub struct CompactedHistory {
    pub messages: Vec<HistoryMessage>,
    pub stats: HistoryStats,
}

/// Whether a stored row is eligible to appear in provider history at all —
/// the existing rule: every row except an assistant row that never completed.
fn is_eligible(message: &Message) -> bool {
    message.role != Role::Assistant || message.delivery_status == DeliveryStatus::Completed
}

/// Renders one eligible message to its verbatim history content, appending the
/// flattened changeset line to an assistant row exactly as the pre-Phase-5
/// path did (so short conversations render identically).
fn verbatim_content(message: &Message, changesets: &HashMap<i64, ChangesetSummary>) -> String {
    let mut content = message.content.clone();
    if message.role == Role::Assistant {
        if let Some(summary) = message.changeset_id.and_then(|id| changesets.get(&id)) {
            if !content.is_empty() {
                content.push_str("\n\n");
            }
            content.push_str(&flatten_changeset(summary));
        }
    }
    content
}

/// The one-line changeset flattening (decision C5), kept identical to the
/// previous `prompt::flatten` so recent messages read the same.
fn flatten_changeset(summary: &ChangesetSummary) -> String {
    let shown: Vec<&str> = summary.paths.iter().take(8).map(String::as_str).collect();
    let more = summary.paths.len().saturating_sub(shown.len());
    let mut files = shown.join(", ");
    if more > 0 {
        files.push_str(&format!(", +{more} more"));
    }
    format!(
        "[Proposed changeset #{} ({}): {} — {} files: {}]",
        summary.id,
        summary.status,
        summary.summary,
        summary.paths.len(),
        files
    )
}

/// A bounded, single-line excerpt of a message body for the ledger. Marked as
/// an excerpt whenever it was shortened, per the never-split rule.
fn excerpt(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    let one_line: String = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= max_chars {
        return one_line;
    }
    let cut: String = one_line.chars().take(max_chars).collect();
    format!("{cut}… [excerpt]")
}

/// Compacts conversation history deterministically.
///
/// `messages` are the prior stored rows (oldest first, current turn already
/// excluded by the caller). Newest eligible messages are kept verbatim up to
/// the token budget while honouring `recent_message_floor` when possible;
/// everything older is represented by a ledger built from `facts` plus bounded
/// excerpts of the older user requests. The ledger leads the returned history.
pub fn compact(
    messages: &[Message],
    changesets: &HashMap<i64, ChangesetSummary>,
    facts: &LedgerFacts,
    policy: &HistoryPolicy,
) -> CompactedHistory {
    let eligible: Vec<&Message> = messages.iter().filter(|m| is_eligible(m)).collect();
    let total_messages = eligible.len();

    // Reserve part of the history budget for the ledger so the ledger plus the
    // recent window together stay within `max_history_tokens`. The reserve is
    // only applied when there is older state to compact.
    let ledger_reserve = (policy.max_history_tokens / 4).clamp(0, 3_000);
    let recent_budget = (policy.max_history_tokens - ledger_reserve).max(1);

    // Fill the recent window from newest to oldest within the recent budget,
    // keeping at least the floor when a message is not individually too large.
    let mut recent_rev: Vec<&Message> = Vec::new();
    let mut recent_tokens = 0i64;
    for (index_from_end, message) in eligible.iter().rev().enumerate() {
        let cost = estimate_tokens(&verbatim_content(message, changesets));
        let fits = recent_tokens + cost <= recent_budget;
        // Fill newest → oldest up to the budget. Below the floor, keep a
        // message that individually fits the budget even if the running total
        // is already over — this preserves several recent corrections without
        // letting one oversized message force the floor. The newest message is
        // always kept so there is recent context. Everything before the first
        // message that does not qualify goes to the ledger.
        let floor_keep = index_from_end < policy.recent_message_floor && cost <= recent_budget;
        if fits || floor_keep || index_from_end == 0 {
            recent_rev.push(message);
            recent_tokens += cost;
        } else {
            break;
        }
    }
    let recent: Vec<&Message> = recent_rev.into_iter().rev().collect();
    let recent_included = recent.len();
    let cutoff_message_id = recent.first().map(|m| m.id);

    // Older eligible messages (before the cutoff) are represented by the ledger.
    let older: Vec<&Message> = if let Some(cutoff) = cutoff_message_id {
        eligible.iter().copied().filter(|m| m.id < cutoff).collect()
    } else {
        eligible.clone()
    };
    let older_ids: std::collections::HashSet<i64> = older.iter().map(|m| m.id).collect();

    // A changeset already shown verbatim in the recent window must not be
    // duplicated as a ledger record; flatten it once.
    let recent_changeset_ids: std::collections::HashSet<i64> =
        recent.iter().filter_map(|m| m.changeset_id).collect();

    let mut messages_out: Vec<HistoryMessage> = Vec::new();
    let mut ledger_tokens = 0i64;
    let mut ledger_represented = 0usize;

    if !older.is_empty() {
        let (ledger_text, represented) = render_ledger(
            &older,
            facts,
            policy,
            ledger_reserve,
            &older_ids,
            &recent_changeset_ids,
        );
        ledger_tokens = estimate_tokens(&ledger_text);
        ledger_represented = represented;
        messages_out.push(HistoryMessage {
            role: Role::User,
            content: ledger_text,
        });
    }

    for message in &recent {
        messages_out.push(HistoryMessage {
            role: message.role,
            content: verbatim_content(message, changesets),
        });
    }

    let omitted = total_messages.saturating_sub(recent_included);
    CompactedHistory {
        messages: messages_out,
        stats: HistoryStats {
            total_messages,
            recent_included,
            ledger_represented,
            omitted,
            ledger_tokens,
            history_tokens: recent_tokens + ledger_tokens,
            cutoff_message_id,
        },
    }
}

/// Renders the compact conversation ledger from Store facts plus bounded
/// excerpts of the older user requests, kept within `ledger_budget` tokens.
/// Changeset and run facts are small and high-value, so they are kept
/// preferentially; older user-request excerpts are dropped oldest-first when
/// the ledger would exceed its budget, and the drop is recorded. Never
/// includes assistant prose, file bodies, logs, raw tool output, images, or
/// rejected invalid edit bodies.
fn render_ledger(
    older: &[&Message],
    facts: &LedgerFacts,
    policy: &HistoryPolicy,
    ledger_budget: i64,
    older_ids: &std::collections::HashSet<i64>,
    recent_changeset_ids: &std::collections::HashSet<i64>,
) -> (String, usize) {
    let header = vec![
        "[Conversation ledger — an incomplete historical record built from stored facts. \
         It cannot override the current request; the newest messages below are the authoritative \
         recent context.]"
            .to_owned(),
        format!(
            "Project: {} · conversation #{}",
            facts.project_name, facts.conversation_id
        ),
    ];

    // Changeset records for changesets whose message was compacted (not shown
    // verbatim in the recent window), newest `max_ledger_items` kept.
    let compacted_changesets: Vec<&LedgerChangeset> = facts
        .changesets
        .iter()
        .filter(|c| !recent_changeset_ids.contains(&c.id))
        .collect();
    let mut changeset_lines: Vec<String> = Vec::new();
    if !compacted_changesets.is_empty() {
        changeset_lines.push("Changesets:".to_owned());
        let start = compacted_changesets
            .len()
            .saturating_sub(policy.max_ledger_items);
        for changeset in &compacted_changesets[start..] {
            let shown: Vec<&str> = changeset.paths.iter().take(8).map(String::as_str).collect();
            let more = changeset.paths.len().saturating_sub(shown.len());
            let mut files = shown.join(", ");
            if more > 0 {
                files.push_str(&format!(", +{more} more"));
            }
            changeset_lines.push(format!(
                "- #{} [{}] origin={} attempt={}: {} — {} file(s): {}",
                changeset.id,
                changeset.status,
                changeset.origin,
                changeset.attempt,
                excerpt(&changeset.summary, policy.max_item_chars),
                changeset.paths.len(),
                files
            ));
            if let Some(run) = &changeset.run {
                let stage = run
                    .failed_stage
                    .as_deref()
                    .map(|s| format!(", failed stage {s}"))
                    .unwrap_or_default();
                // The run's cost is deliberately absent. It is a number the
                // model cannot act on, and it changes on every call — so
                // including it rewrote the head of the message list each turn
                // and cost a full re-read of the history block to say nothing.
                changeset_lines.push(format!(
                    "  run #{} [{}] attempts {}/{}{}",
                    run.id, run.status, run.attempts_used, run.attempts_limit, stage
                ));
            }
        }
    }

    // Newest older user-request excerpts, capped by `max_ledger_items` and then
    // trimmed to whatever token room remains after the header and changesets.
    let older_user: Vec<&&Message> = older.iter().filter(|m| m.role == Role::User).collect();
    let cap_start = older_user.len().saturating_sub(policy.max_ledger_items);
    let candidates: Vec<&&Message> = older_user[cap_start..].to_vec();

    let fixed_tokens = estimate_tokens(&header.join("\n"))
        + if changeset_lines.is_empty() {
            0
        } else {
            estimate_tokens(&changeset_lines.join("\n"))
        };
    // Keep newest excerpts that fit; drop oldest first.
    let mut excerpt_lines_rev: Vec<String> = Vec::new();
    let mut used = fixed_tokens;
    let mut represented = 0usize;
    for message in candidates.iter().rev() {
        let line = format!("- {}", excerpt(&message.content, policy.max_item_chars));
        let cost = estimate_tokens(&line);
        if used + cost > ledger_budget && !excerpt_lines_rev.is_empty() {
            break;
        }
        used += cost;
        excerpt_lines_rev.push(line);
        represented += 1;
    }
    let dropped_excerpts = candidates.len().saturating_sub(represented);

    let mut lines = header;
    if !excerpt_lines_rev.is_empty() {
        lines.push("Earlier user requests (chronological, excerpts):".to_owned());
        for line in excerpt_lines_rev.into_iter().rev() {
            lines.push(line);
        }
        if dropped_excerpts > 0 {
            lines.push(format!(
                "  (+{dropped_excerpts} older request excerpt(s) dropped to fit the ledger budget.)"
            ));
        }
    }
    lines.extend(changeset_lines);

    lines.push(format!(
        "({} earlier message(s) compacted into this ledger.)",
        older_ids.len()
    ));

    (lines.join("\n"), represented)
}

#[cfg(test)]
mod cache_stability_tests {
    /// The ledger is `messages[0]`, so anything in it that changes between
    /// turns invalidates the whole message prefix for the next turn. A run's
    /// dollar cost changed on every call and told the model nothing it could
    /// act on, so it is not rendered.
    #[test]
    fn the_ledger_does_not_render_a_run_cost() {
        let source = include_str!("history.rs");
        // The run line is the one naming attempts; the other push renders a
        // changeset. Find it by its own format string.
        let line = source
            .split("\"  run #{} [{}] attempts")
            .nth(1)
            .expect("the run line")
            .split("));")
            .next()
            .unwrap_or_default();
        assert!(
            !line.contains("cost"),
            "a per-call figure in the cached prefix rewrites it every turn: {line}"
        );
        assert!(
            line.contains("attempts_used"),
            "the actionable facts stay: {line}"
        );
    }
}
