//! Pre-dispatch guards (AGENTS.md section 14): checked before every model
//! call the Runner makes. Phase 5 E11: the attempt ceiling and the
//! repeated-failure signature (E9). Phase 7 adds the budget ceilings here.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use crate::store::runs::Stage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guard {
    /// `attempts_used` has reached `max_repair_attempts` (section 8 →
    /// `attempts_exhausted`). A limit of 0 means "never repair".
    AttemptsExhausted,
}

pub fn before_dispatch(attempts_used: i64, max_repair_attempts: i64) -> Result<(), Guard> {
    if attempts_used >= max_repair_attempts {
        Err(Guard::AttemptsExhausted)
    } else {
        Ok(())
    }
}

/// E9: `(stage, exit code, hash of the excerpt with digits stripped)`. Two
/// attempts with the same signature are the same failure — line numbers and
/// timings vary, the shape does not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureSignature {
    pub stage: Stage,
    pub exit_code: Option<i64>,
    pub excerpt_hash: u64,
}

impl FailureSignature {
    pub fn new(stage: Stage, exit_code: Option<i64>, excerpt: &str) -> Self {
        let stripped: String = excerpt.chars().filter(|c| !c.is_ascii_digit()).collect();
        let mut hasher = DefaultHasher::new();
        stripped.hash(&mut hasher);
        Self {
            stage,
            exit_code,
            excerpt_hash: hasher.finish(),
        }
    }
}
