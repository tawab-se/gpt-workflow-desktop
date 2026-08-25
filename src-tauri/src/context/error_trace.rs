//! Error-trace extraction (AGENTS.md section 15 mode 3; Phase 6 F4).
//!
//! Pulls `path[:line]` references out of a build/start/test excerpt and
//! resolves them to project-relative paths. One table of shapes, here, in
//! the spirit of section 13's "keep the list in one place":
//!
//! | Toolchain      | Shape                                   | Example                                  |
//! |----------------|-----------------------------------------|------------------------------------------|
//! | tsc            | `path(line,col): error TS…`             | `src/x.ts(12,5): error TS2322`            |
//! | tsc (pretty)   | `path:line:col - error`                 | `src/x.ts:12:5 - error TS2322`            |
//! | Node stack     | `at fn (path:line:col)`                 | `at run (/app/src/x.js:12:5)`             |
//! | dotnet/MSBuild | `path(line,col): error CS…`             | `Program.cs(12,5): error CS1002`          |
//! | javac / Maven  | `path:[line,col]` or `path:line: error` | `src/Main.java:[12,5]`                    |
//! | rustc          | `--> path:line:col`                     | `--> src/main.rs:12:5`                    |
//! | Python         | `File "path", line N`                   | `File "app/x.py", line 12`                |
//! | Jest / Vitest  | `● path`, `at path:line`                | `● src/x.test.ts`                         |
//! | generic        | `path:line`                             | `lib/y.go:12`                             |
//!
//! No regex crate: tokens are scanned by hand. A path must end in a known
//! source extension or contain a separator; it is then resolved through
//! `changeset::paths::resolve`, and anything outside the root, denylisted,
//! or non-existent is dropped and counted.

use std::collections::BTreeMap;
use std::path::Path;

use crate::changeset::paths;
use crate::context::denylist;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathLine {
    /// Project-relative, `/`-separated.
    pub path: String,
    pub line: Option<i64>,
}

#[derive(Debug, Default)]
pub struct Parsed {
    /// First-seen order, one per path, lowest line kept.
    pub hits: Vec<PathLine>,
    pub dropped: usize,
}

const SOURCE_EXTENSIONS: &[&str] = &[
    "ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "cts", "json", "cs", "csproj", "java", "kt",
    "rs", "py", "go", "rb", "php", "swift", "c", "h", "cpp", "cc", "cxx", "hpp", "hxx", "vue",
    "svelte", "html", "css", "scss", "sass", "less", "yaml", "yml", "toml", "xml", "sql", "sh",
    "ps1", "md", "sol", "cr", "hs",
];

pub fn parse(excerpt: &str, root: &Path) -> Parsed {
    let mut order: Vec<String> = Vec::new();
    let mut best: BTreeMap<String, Option<i64>> = BTreeMap::new();
    let mut dropped = 0usize;
    let canonical_root = root.canonicalize().ok();

    let mut consider = |raw_path: &str, line: Option<i64>| {
        let Some(relative) = normalise(raw_path, root, canonical_root.as_deref()) else {
            dropped += 1;
            return;
        };
        match paths::resolve(root, &relative) {
            Ok(resolved) if resolved.absolute.is_file() => {
                if denylist::is_denylisted(&resolved.relative) {
                    dropped += 1;
                    return;
                }
                let entry = best.entry(resolved.relative.clone()).or_insert_with(|| {
                    order.push(resolved.relative.clone());
                    None
                });
                *entry = match (*entry, line) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (None, b) => b,
                    (a, None) => a,
                };
            }
            _ => dropped += 1,
        }
    };

    for line in excerpt.lines() {
        // Python: File "path", line N
        if let Some(rest) = line.trim_start().strip_prefix("File \"") {
            if let Some((path, after)) = rest.split_once('"') {
                let number = after
                    .trim_start_matches(',')
                    .trim()
                    .strip_prefix("line ")
                    .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next())
                    .and_then(|s| s.parse::<i64>().ok());
                consider(path, number);
                continue;
            }
        }

        for token in line.split(|c: char| {
            c.is_whitespace() || c == '(' || c == ')' || c == '"' || c == '\'' || c == '`'
        }) {
            let token = token.trim_matches(|c: char| ",;<>[]".contains(c));
            if token.is_empty() || !looks_like_path(token) {
                continue;
            }
            if let Some((path, number)) = split_path_line(token) {
                consider(path, number);
            }
        }

        // `path(line,col)` — the parenthesis split above separated them, so
        // re-scan for the shape `something.ext(` followed by digits.
        let mut rest = line;
        while let Some(open) = rest.find('(') {
            let before = &rest[..open];
            let after = &rest[open + 1..];
            let path = before
                .rsplit(|c: char| c.is_whitespace())
                .next()
                .unwrap_or("")
                .trim_matches(|c: char| ",;<>[]\"'`".contains(c));
            let number = after
                .split(|c: char| !c.is_ascii_digit())
                .next()
                .and_then(|s| s.parse::<i64>().ok());
            if !path.is_empty() && looks_like_path(path) && number.is_some() && !path.contains(':')
            {
                consider(path, number);
            }
            rest = after;
        }
    }

    Parsed {
        hits: order
            .into_iter()
            .map(|path| PathLine {
                line: best.get(&path).copied().flatten(),
                path,
            })
            .collect(),
        dropped,
    }
}

fn looks_like_path(token: &str) -> bool {
    let has_separator = token.contains('/') || token.contains('\\');
    let ext = token
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(token)
        .split([':', '('])
        .next()
        .unwrap_or("")
        .rsplit('.')
        .next()
        .unwrap_or("");
    let known_ext = SOURCE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str());
    known_ext && (has_separator || token.contains('.'))
}

/// `path:line[:col]`, `path:[line,col]`, or bare `path`.
fn split_path_line(token: &str) -> Option<(&str, Option<i64>)> {
    // Windows drive letter: `C:\x\y.ts:12` — the first colon is not a line.
    let body = if token.len() > 2
        && token.as_bytes()[1] == b':'
        && token.as_bytes()[0].is_ascii_alphabetic()
    {
        &token[2..]
    } else {
        token
    };
    let Some(colon) = body.find(':') else {
        return Some((token, None));
    };
    let path_len = token.len() - body.len() + colon;
    let path = &token[..path_len];
    let after = &body[colon + 1..];
    let after = after.trim_start_matches('[');
    let number = after
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .and_then(|s| s.parse::<i64>().ok());
    if path.is_empty() {
        return None;
    }
    Some((path, number))
}

/// Absolute paths under the root become relative; `file://` is stripped;
/// backslashes become `/`. Anything absolute *outside* the root is `None`.
fn normalise(raw: &str, root: &Path, canonical_root: Option<&Path>) -> Option<String> {
    let mut s = raw.trim().trim_start_matches("file://").replace('\\', "/");
    if s.starts_with("./") {
        s = s[2..].to_owned();
    }
    let is_abs = s.starts_with('/') || (s.len() > 2 && s.as_bytes()[1] == b':');
    if is_abs {
        let candidates = [Some(root), canonical_root];
        for base in candidates.into_iter().flatten() {
            let base_str = base.display().to_string().replace('\\', "/");
            let base_str = base_str.trim_end_matches('/');
            if let Some(rest) = s.strip_prefix(base_str) {
                let rest = rest.trim_start_matches('/');
                if !rest.is_empty() {
                    return Some(rest.to_owned());
                }
            }
        }
        return None;
    }
    Some(s)
}
