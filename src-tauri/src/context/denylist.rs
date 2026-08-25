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
