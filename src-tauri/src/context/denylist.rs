//! The secret denylist. AGENTS.md section 15: applied unconditionally, in
//! every mode, including for pinned files. Decision C4: ships now, as a pure
//! pattern check, so pinning cannot leak a credential (risk R6). Phase 6
//! extends this with the heuristic (high-entropy / connection-string) rules
//! for `appsettings.*.json`; this phase implements the literal glob list.
//!
//! The list lives here, in one place — not scattered across callers.

/// Filename globs, matched against the file's base name.
const FILENAME_PATTERNS: &[&str] = &[
    ".env",
    ".env.*",
    "*.pem",
    "*.key",
    "*.pfx",
    "*.p12",
    "*.keystore",
    "*.jks",
    "id_rsa",
    "id_ed25519",
    "id_ecdsa",
    "*.secrets.json",
    "secrets.*",
    "credentials",
    "credentials.*",
    ".npmrc",
    ".pypirc",
    ".netrc",
];

/// Directory names that deny everything beneath them, matched against any
/// path component.
const DIRECTORY_PATTERNS: &[&str] = &[
    ".git",
    "node_modules",
    "bin",
    "obj",
    "target",
    "dist",
    ".vs",
    ".idea",
];

/// The result of checking one project-relative path against the denylist.
/// `None` means the path is not denied.
pub fn matching_pattern(project_relative_path: &str) -> Option<&'static str> {
    let path = project_relative_path.replace('\\', "/");
    let components: Vec<&str> = path.split('/').filter(|c| !c.is_empty()).collect();

    for dir in DIRECTORY_PATTERNS {
        if components.iter().any(|c| c == dir) {
            return Some(dir);
        }
    }

    let filename = components.last().copied().unwrap_or(&path);
    FILENAME_PATTERNS
        .iter()
        .find(|pattern| glob_match(pattern, filename))
        .copied()
}

pub fn is_denylisted(project_relative_path: &str) -> bool {
    matching_pattern(project_relative_path).is_some()
}

/// User-added deny patterns. Patterns containing `/` match the normalized
/// project-relative path; filename-only patterns match the basename.
pub fn matching_custom_pattern<'a>(
    project_relative_path: &str,
    patterns: &'a [String],
) -> Option<&'a str> {
    let path = project_relative_path.replace('\\', "/");
    let filename = path.rsplit('/').next().unwrap_or(&path);
    patterns.iter().find_map(|original| {
        let pattern = original.trim().replace('\\', "/");
        let target = if pattern.contains('/') {
            path.as_str()
        } else {
            filename
        };
        (glob_match(&pattern, target)
            || path == pattern.trim_end_matches('/')
            || path.starts_with(&format!("{}/", pattern.trim_end_matches('/'))))
        .then_some(original.as_str())
    })
}

/// Config-like files whose string values get the entropy test (Phase 6 F8).
/// Source files carry hashes and fixtures legitimately; config files carry
/// keys, so the entropy rule is scoped to them. The connection-string and
/// private-key-block rules below apply to every file.
const CONFIG_EXTENSIONS: &[&str] = &[
    "json",
    "yaml",
    "yml",
    "toml",
    "ini",
    "cfg",
    "conf",
    "env",
    "properties",
    "xml",
    "txt",
];

/// Substrings that mark a credential wherever they appear (case-insensitive
/// where noted). Kept alongside the glob list — one place (section 15).
const SECRET_MARKERS: &[(&str, bool)] = &[
    ("-----BEGIN ", true),
    ("password=", false),
    ("pwd=", false),
    ("accountkey=", false),
    ("sharedaccesskey=", false),
    ("sk-", true),
    ("AKIA", true),
    ("xoxb-", true),
    ("ghp_", true),
];

const ENTROPY_MIN_CHARS: usize = 20;
const ENTROPY_THRESHOLD_BITS: f64 = 4.5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptDenial {
    UserExcluded,
    Secret(String),
}

/// The single security decision for any file content about to enter a model
/// prompt, regardless of whether it came from discovery, an agent tool, an
/// explicit selection, or repair context.
pub fn prompt_denial(
    path: &str,
    content: &str,
    excludes: &[String],
    custom_denies: &[String],
) -> Option<PromptDenial> {
    if excludes.iter().any(|pattern| {
        path == pattern.trim_end_matches('/')
            || path.starts_with(&format!("{}/", pattern.trim_end_matches('/')))
    }) {
        return Some(PromptDenial::UserExcluded);
    }
    if let Some(pattern) = matching_pattern(path) {
        return Some(PromptDenial::Secret(pattern.to_owned()));
    }
    if let Some(pattern) = matching_custom_pattern(path, custom_denies) {
        return Some(PromptDenial::Secret(pattern.to_owned()));
    }
    heuristic_withhold(path, content).map(|pattern| PromptDenial::Secret(pattern.to_owned()))
}

/// The heuristic second gate (section 15: `appsettings.*.json` with a
/// high-entropy or connection-string value). Returns the rule name.
pub fn heuristic_withhold(project_relative_path: &str, content: &str) -> Option<&'static str> {
    let lower = content.to_ascii_lowercase();
    if content.contains("-----BEGIN ") && content.contains("PRIVATE KEY") {
        return Some("private_key_block");
    }
    for (marker, case_sensitive) in SECRET_MARKERS {
        let hit = if *case_sensitive {
            marker_with_secret_after(content, marker)
        } else {
            marker_with_secret_after(&lower, marker)
        };
        if hit {
            return Some("connection_string");
        }
    }

    let ext = project_relative_path
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_config = CONFIG_EXTENSIONS.contains(&ext.as_str())
        || project_relative_path
            .rsplit('/')
            .next()
            .is_some_and(|n| n.starts_with(".env") || n.starts_with("appsettings"));
    if is_config && quoted_values(content).any(|v| shannon_bits(&v) >= ENTROPY_THRESHOLD_BITS) {
        return Some("high_entropy");
    }
    None
}

/// `marker` followed by a run of at least 12 non-space characters — a
/// value, not prose mentioning the word.
fn marker_with_secret_after(haystack: &str, marker: &str) -> bool {
    let mut from = 0;
    while let Some(index) = haystack[from..].find(marker) {
        let start = from + index + marker.len();
        let value: String = haystack[start..]
            .chars()
            .take_while(|c| !c.is_whitespace() && !"\"';,)".contains(*c))
            .collect();
        if value.len() >= 12 {
            return true;
        }
        from = start;
    }
    false
}

/// Double-quoted values of at least `ENTROPY_MIN_CHARS` with no spaces.
fn quoted_values(content: &str) -> impl Iterator<Item = String> + '_ {
    content.split('"').skip(1).step_by(2).filter_map(|v| {
        let v = v.trim();
        if v.len() >= ENTROPY_MIN_CHARS && !v.contains(' ') && !v.contains('/') && !v.contains('.')
        {
            Some(v.to_owned())
        } else {
            None
        }
    })
}

fn shannon_bits(value: &str) -> f64 {
    let mut counts = [0usize; 256];
    let bytes = value.as_bytes();
    for b in bytes {
        counts[*b as usize] += 1;
    }
    let n = bytes.len() as f64;
    counts
        .iter()
        .filter(|c| **c > 0)
        .map(|c| {
            let p = *c as f64 / n;
            -p * p.log2()
        })
        .sum()
}

/// A minimal `*`-only glob matcher — the built-in list needs nothing richer,
/// and pulling in a glob crate for eighteen literal patterns would be the
/// over-engineering section 26 warns against.
fn glob_match(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern.eq_ignore_ascii_case(name),
        Some((prefix, suffix)) => {
            name.len() >= prefix.len() + suffix.len()
                && name[..prefix.len()].eq_ignore_ascii_case(prefix)
                && name[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
        }
    }
}
