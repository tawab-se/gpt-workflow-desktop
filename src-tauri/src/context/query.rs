//! Query construction (AGENTS.md section 15 mode 2; Phase 6 F3).
//! Deterministic and local: identifiers, quoted strings, path-like tokens
//! and extensions from the message; stopwords and short tokens dropped;
//! deduplicated; first-occurrence order; capped at `MAX_TERMS`.

const MAX_TERMS: usize = 12;
const MIN_TERM_CHARS: usize = 3;

const STOPWORDS: &[&str] = &[
    "the",
    "and",
    "for",
    "that",
    "this",
    "with",
    "from",
    "into",
    "when",
    "then",
    "than",
    "them",
    "they",
    "their",
    "there",
    "here",
    "have",
    "has",
    "had",
    "not",
    "but",
    "are",
    "was",
    "were",
    "will",
    "would",
    "should",
    "could",
    "can",
    "does",
    "did",
    "make",
    "made",
    "add",
    "adds",
    "added",
    "use",
    "uses",
    "used",
    "using",
    "please",
    "want",
    "need",
    "needs",
    "like",
    "just",
    "also",
    "some",
    "any",
    "all",
    "each",
    "every",
    "new",
    "old",
    "file",
    "files",
    "code",
    "change",
    "changes",
    "update",
    "updates",
    "fix",
    "fixes",
    "show",
    "shows",
    "get",
    "gets",
    "set",
    "sets",
    "our",
    "your",
    "its",
    "it's",
    "you",
    "let",
    "lets",
    "how",
    "what",
    "which",
    "where",
    "why",
    "who",
    "one",
    "two",
    "too",
    "very",
    "more",
    "most",
    "less",
    "only",
    "about",
    "after",
    "before",
    "above",
    "below",
    "over",
    "under",
    "again",
    "still",
    "same",
    "error",
    "errors",
    "message",
    "messages",
    "function",
    "functions",
    "method",
    "methods",
    "class",
    "classes",
    "line",
    "lines",
    "the",
    "instead",
    "rather",
    "such",
    "these",
    "those",
];

/// Terms from a user message, in first-seen order.
pub fn build(message: &str) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    let mut push = |t: String| {
        if t.chars().count() >= MIN_TERM_CHARS
            && !STOPWORDS.contains(&t.as_str())
            && !terms.iter().any(|x| x == &t)
            && terms.len() < MAX_TERMS
        {
            terms.push(t);
        }
    };

    // Quoted strings and path-like tokens first — they are the strongest
    // signals the user gave.
    for quoted in quoted_strings(message) {
        for token in split_identifier(&quoted) {
            push(token);
        }
    }
    for raw in message.split(|c: char| c.is_whitespace() || ",;()[]{}<>!?".contains(c)) {
        let token =
            raw.trim_matches(|c: char| !c.is_alphanumeric() && c != '_' && c != '.' && c != '/');
        if token.is_empty() {
            continue;
        }
        if token.contains('/') || token.contains('\\') {
            // A path: the file stem and the extension are both useful.
            let name = token.rsplit(['/', '\\']).next().unwrap_or(token);
            for piece in split_identifier(name) {
                push(piece);
            }
            continue;
        }
        for piece in split_identifier(token) {
            push(piece);
        }
    }
    terms
}

/// Repair queries lead with the paths the error named, then the error
/// lines' identifiers, then the original request's terms.
pub fn for_repair(excerpt: &str, error_paths: &[String], original_request: &str) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    let mut push = |t: String| {
        if !terms.iter().any(|x| x == &t) && terms.len() < MAX_TERMS {
            terms.push(t);
        }
    };
    for path in error_paths {
        let name = path.rsplit('/').next().unwrap_or(path);
        if let Some(stem) = name.split('.').next() {
            if stem.chars().count() >= MIN_TERM_CHARS {
                push(stem.to_owned());
            }
        }
    }
    let error_lines: Vec<&str> = excerpt
        .lines()
        .filter(|l| crate::exec::excerpt::is_error_line(l))
        .take(20)
        .collect();
    for term in build(&error_lines.join("\n")) {
        push(term);
    }
    for term in build(original_request) {
        push(term);
    }
    terms
}

/// Probe's default mode is frequency search with stemming; space-separated
/// terms are what it expects.
pub fn join(terms: &[String]) -> String {
    terms.join(" ")
}

fn quoted_strings(message: &str) -> Vec<String> {
    let mut out = Vec::new();
    for quote in ['"', '`', '\''] {
        let mut parts = message.split(quote);
        parts.next();
        while let (Some(inner), Some(_)) = (parts.next(), parts.next()) {
            let inner = inner.trim();
            if !inner.is_empty() && inner.len() <= 80 {
                out.push(inner.to_owned());
            }
        }
    }
    out
}

/// `camelCase`, `PascalCase`, `snake_case`, and dotted names are kept whole
/// (lower-cased) *and* split into their parts, so `getUserName` matches both
/// itself and `user`.
fn split_identifier(token: &str) -> Vec<String> {
    let cleaned: String = token
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '.' || *c == '-')
        .collect();
    if cleaned.is_empty() {
        return Vec::new();
    }
    let mut out = vec![cleaned.to_lowercase()];
    let mut current = String::new();
    let mut prev_lower = false;
    for c in cleaned.chars() {
        let boundary = c == '_' || c == '.' || c == '-' || (c.is_uppercase() && prev_lower);
        if boundary && !current.is_empty() {
            out.push(current.to_lowercase());
            current.clear();
        }
        if c.is_alphanumeric() {
            current.push(c);
        }
        prev_lower = c.is_lowercase() || c.is_ascii_digit();
    }
    if !current.is_empty() {
        out.push(current.to_lowercase());
    }
    out.dedup();
    out
}
