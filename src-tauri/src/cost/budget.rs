//! Budget ceilings (AGENTS.md section 14: `run_budget_usd`,
//! `daily_budget_usd`; section 17). Checked **before** dispatch, with an
//! estimate; reconciled with actual usage after the call. Never discover an
//! overrun after spending the money.
//!
//! An unpriced model (decision G5) cannot be evaluated: the call proceeds and
//! the caller logs a warning — refusing would make every local model
//! unusable, which section 16's custom-base-URL promise forbids.

use rusqlite::Connection;

use super::{estimate_usd, Price, PriceTable};
use crate::store::settings::GuardSettings;
use crate::store::usage;
use crate::store::StoreError;

#[derive(Debug, Clone, PartialEq)]
pub enum Guard {
    /// `run.cost_usd_total + estimate` would exceed `run_budget_usd`.
    RunBudget {
        spent_usd: f64,
        estimate_usd: f64,
        limit_usd: f64,
    },
    /// Today's total + estimate would exceed `daily_budget_usd`.
    DailyBudget {
        spent_usd: f64,
        estimate_usd: f64,
        limit_usd: f64,
    },
}

impl Guard {
    pub fn message(&self) -> String {
        match self {
            Guard::RunBudget {
                spent_usd,
                estimate_usd,
                limit_usd,
            } => format!(
                "This run has spent ${spent_usd:.4}; the next call (~${estimate_usd:.4}) would pass the run budget of ${limit_usd:.2}."
            ),
            Guard::DailyBudget {
                spent_usd,
                estimate_usd,
                limit_usd,
            } => format!(
                "Today's spend is ${spent_usd:.4}; the next call (~${estimate_usd:.4}) would pass the daily budget of ${limit_usd:.2}."
            ),
        }
    }

    pub fn code(&self) -> &'static str {
        "budget_exceeded"
    }
}

/// What the pre-dispatch check decided.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// Priced and within both ceilings.
    Ok {
        estimate_usd: f64,
    },
    /// The model is not in the table; ceilings cannot apply (G5).
    Unpriced,
    Blocked(Guard),
}

/// The run-scoped check: daily first (it is the outer ceiling), then the run.
pub fn check_run(
    conn: &Connection,
    table: &PriceTable,
    model: &str,
    prompt_tokens: i64,
    run_id: i64,
    guards: &GuardSettings,
) -> Result<Verdict, StoreError> {
    let Some(price) = table.price_for(model) else {
        return Ok(Verdict::Unpriced);
    };
    let estimate = estimate_usd(prompt_tokens, &price);
    if let Some(guard) = daily_guard(conn, estimate, guards)? {
        return Ok(Verdict::Blocked(guard));
    }
    let spent = usage::cost_for_run(conn, run_id)?;
    if spent + estimate > guards.run_budget_usd {
        return Ok(Verdict::Blocked(Guard::RunBudget {
            spent_usd: spent,
            estimate_usd: estimate,
            limit_usd: guards.run_budget_usd,
        }));
    }
    Ok(Verdict::Ok {
        estimate_usd: estimate,
    })
}

/// The message-scoped check: a new send is refused when today's total plus
/// the estimate would pass the daily ceiling.
pub fn check_message(
    conn: &Connection,
    table: &PriceTable,
    model: &str,
    prompt_tokens: i64,
    guards: &GuardSettings,
) -> Result<Verdict, StoreError> {
    let Some(price) = table.price_for(model) else {
        return Ok(Verdict::Unpriced);
    };
    let estimate = estimate_usd(prompt_tokens, &price);
    if let Some(guard) = daily_guard(conn, estimate, guards)? {
        return Ok(Verdict::Blocked(guard));
    }
    Ok(Verdict::Ok {
        estimate_usd: estimate,
    })
}

fn daily_guard(
    conn: &Connection,
    estimate: f64,
    guards: &GuardSettings,
) -> Result<Option<Guard>, StoreError> {
    let spent = usage::cost_today(conn)?;
    if spent + estimate > guards.daily_budget_usd {
        return Ok(Some(Guard::DailyBudget {
            spent_usd: spent,
            estimate_usd: estimate,
            limit_usd: guards.daily_budget_usd,
        }));
    }
    Ok(None)
}

/// G4: the 80 % warning, once per local day. Returns the figures when it is
/// due; the caller logs, emits, and marks the day.
pub fn daily_warning_due(
    conn: &Connection,
    guards: &GuardSettings,
) -> Result<Option<(f64, f64)>, StoreError> {
    let spent = usage::cost_today(conn)?;
    let limit = guards.daily_budget_usd;
    if limit <= 0.0 || spent < limit * 0.8 {
        return Ok(None);
    }
    let today = usage::local_today(conn)?;
    let warned = crate::store::settings::budget_warning_day(conn)?;
    if warned.as_deref() == Some(today.as_str()) {
        return Ok(None);
    }
    crate::store::settings::set_budget_warning_day(conn, &today)?;
    Ok(Some((spent, limit)))
}

/// The price a call will be recorded at, if any.
pub fn price_for(table: &PriceTable, model: &str) -> Option<Price> {
    table.price_for(model)
}
