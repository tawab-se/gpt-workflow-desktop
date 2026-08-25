//! The section 13 excerpt: what the model is told about a failed stage.
//!
//! Head 40 lines, every error-matched line ±3 lines of context, tail 120
//! lines — deduplicated, in original order, elided regions marked
//! `... N lines omitted ...`, under a hard character ceiling. If it still
//! overflows, keep the error regions and the tail and drop the head.
//! Decision E4: one pattern list, here, nowhere else.

const HEAD_LINES: usize = 40;
const TAIL_LINES: usize = 120;
const CONTEXT_LINES: usize = 3;

/// Case-sensitive prefixes are conventions (`ERR!`, `error TS`); the bare
/// words are matched case-insensitively.
const ERROR_PATTERNS_CASE_SENSITIVE: &[&str] = &[
    "Error:",
    "ERR!",
    "FAIL",
    "FAILED",
    "Traceback",
    "warning:",
    "error TS",
    "error CS",
    "[ERROR]",
    "npm ERR!",
    "error[E",
    "✕",
    "✖",
    "●",
];
const ERROR_PATTERNS_CASE_INSENSITIVE: &[&str] = &["error", "failed", "exception", "panic"];

pub fn is_error_line(line: &str) -> bool {
    if ERROR_PATTERNS_CASE_SENSITIVE
        .iter()
        .any(|p| line.contains(p))
    {
        return true;
    }
    let lower = line.to_ascii_lowercase();
    ERROR_PATTERNS_CASE_INSENSITIVE
        .iter()
        .any(|p| lower.contains(p))
}

pub fn excerpt(full: &str, ceiling: usize) -> String {
    let lines: Vec<&str> = full.lines().collect();
    let n = lines.len();
    if n == 0 {
        return String::new();
    }

    let mut head = vec![false; n];
    let mut errors = vec![false; n];
    let mut tail = vec![false; n];

    for (i, flag) in head.iter_mut().enumerate().take(HEAD_LINES.min(n)) {
        let _ = i;
        *flag = true;
    }
    for (i, line) in lines.iter().enumerate() {
        if is_error_line(line) {
            let lo = i.saturating_sub(CONTEXT_LINES);
            let hi = (i + CONTEXT_LINES).min(n - 1);
            for flag in errors.iter_mut().take(hi + 1).skip(lo) {
                *flag = true;
            }
        }
    }
    for flag in tail.iter_mut().skip(n.saturating_sub(TAIL_LINES)) {
        *flag = true;
    }

    let with_head = render(&lines, |i| head[i] || errors[i] || tail[i]);
    if with_head.len() <= ceiling {
        return with_head;
    }
    // Overflow: drop the head, keep errors and tail (section 13).
    let without_head = render(&lines, |i| errors[i] || tail[i]);
    if without_head.len() <= ceiling {
        return without_head;
    }
    // Still over: hard-cut from the front so the tail — where the failure
    // usually is — survives.
    let cut = without_head.len() - ceiling;
    let mut start = cut;
    while start < without_head.len() && !without_head.is_char_boundary(start) {
        start += 1;
    }
    format!("... truncated ...\n{}", &without_head[start..])
}

fn render(lines: &[&str], keep: impl Fn(usize) -> bool) -> String {
    let mut out = String::new();
    let mut omitted = 0usize;
    for (i, line) in lines.iter().enumerate() {
        if keep(i) {
            if omitted > 0 {
                out.push_str(&format!("... {omitted} lines omitted ...\n"));
                omitted = 0;
            }
            out.push_str(line);
            out.push('\n');
        } else {
            omitted += 1;
        }
    }
    if omitted > 0 {
        out.push_str(&format!("... {omitted} lines omitted ...\n"));
    }
    out
}
