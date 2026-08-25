//! The symbol map (AGENTS.md section 15 mode 1; Phase 6 F5): a compressed
//! outline — one line per symbol, grouped by file — built from Probe's
//! symbol listing, trimmed to `max_map_tokens` by dropping whole files from
//! the end, sent whole or not at all.
//!
//! Sent on the first message of a conversation and whenever the project's
//! file-set fingerprint (sorted relative paths + sizes, hashed) differs from
//! the one stored on the conversation.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::time::Duration;

use ignore::WalkBuilder;

use super::denylist;
use super::pins::estimate_tokens;
use super::sidecar::{DiscoveryError, Sidecar};

/// Files the map may list. Probe parses these; anything else adds noise.
const MAP_EXTENSIONS: &[&str] = &[
    "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "go", "c", "h", "cpp", "cc", "cxx", "hpp",
    "java", "rb", "php", "swift", "cs", "sol", "cr", "hs", "kt",
];

/// Argv is finite; a map is a sketch, not an index.
const MAX_MAP_FILES: usize = 300;
const SYMBOLS_BATCH: usize = 80;
const MAX_WALK_FILES: usize = 20_000;

#[derive(Debug, Clone)]
pub struct SymbolMap {
    pub text: String,
    pub tokens: i64,
    pub files: usize,
}

/// Sorted relative paths and sizes, hashed. Cheap enough to run per message.
pub fn fingerprint(root: &Path) -> String {
    let mut entries: Vec<(String, u64)> = walk(root);
    entries.sort();
    let mut hasher = DefaultHasher::new();
    for (path, size) in &entries {
        path.hash(&mut hasher);
        size.hash(&mut hasher);
    }
    format!("{:016x}", hasher.finish())
}

/// The files to list, search hits first (they are what this message is
/// about), then path order, capped.
pub fn candidate_files(root: &Path, search_hit_paths: &[String]) -> Vec<String> {
    let mut all: Vec<String> = walk(root)
        .into_iter()
        .map(|(path, _)| path)
        .filter(|p| has_map_extension(p))
        .collect();
    all.sort();
    let mut ordered: Vec<String> = Vec::new();
    for hit in search_hit_paths {
        if all.contains(hit) && !ordered.contains(hit) {
            ordered.push(hit.clone());
        }
    }
    for path in all {
        if ordered.len() >= MAX_MAP_FILES {
            break;
        }
        if !ordered.contains(&path) {
            ordered.push(path);
        }
    }
    ordered
}

/// Builds and trims. `Ok(None)` when nothing fits under `max_map_tokens`.
pub async fn build(
    sidecar: &Sidecar,
    root: &Path,
    ordered_files: &[String],
    max_map_tokens: i64,
    timeout: Duration,
) -> Result<Option<SymbolMap>, DiscoveryError> {
    if ordered_files.is_empty() || max_map_tokens <= 0 {
        return Ok(None);
    }

    let mut sections: Vec<(String, String)> = Vec::new();
    for batch in ordered_files.chunks(SYMBOLS_BATCH) {
        let listed = sidecar.symbols(root, batch, timeout).await?;
        for file in listed {
            if file.symbols.is_empty() {
                continue;
            }
            let relative = relative_to(root, &file.file).unwrap_or(file.file.clone());
            let mut section = format!("{relative}\n");
            for symbol in &file.symbols {
                let signature = if symbol.signature.trim().is_empty() {
                    format!("{} {}", symbol.kind, symbol.name)
                } else {
                    symbol.signature.trim().to_owned()
                };
                section.push_str(&format!("  {}: {}\n", symbol.line, signature));
            }
            sections.push((relative, section));
        }
    }
    // Keep the caller's order (hits first), not the sidecar's.
    sections.sort_by_key(|(path, _)| {
        ordered_files
            .iter()
            .position(|p| p == path)
            .unwrap_or(usize::MAX)
    });

    let mut text = String::new();
    let mut files = 0usize;
    for (_, section) in &sections {
        let candidate_tokens = estimate_tokens(&text) + estimate_tokens(section);
        if candidate_tokens > max_map_tokens {
            break;
        }
        text.push_str(section);
        files += 1;
    }
    if text.is_empty() {
        return Ok(None);
    }
    let tokens = estimate_tokens(&text);
    Ok(Some(SymbolMap {
        text,
        tokens,
        files,
    }))
}

fn has_map_extension(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    MAP_EXTENSIONS.contains(&ext.as_str())
}

fn relative_to(root: &Path, absolute: &str) -> Option<String> {
    let canonical_root = root.canonicalize().ok()?;
    let path = Path::new(absolute);
    let rel = path
        .strip_prefix(&canonical_root)
        .or_else(|_| path.strip_prefix(root))
        .ok()?;
    Some(rel.to_string_lossy().replace('\\', "/"))
}

/// Gitignore-aware, denylist-filtered, capped walk: `(relative path, size)`.
fn walk(root: &Path) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_exclude(true)
        .build();
    for entry in walker {
        if out.len() >= MAX_WALK_FILES {
            break;
        }
        let Ok(entry) = entry else { continue };
        if entry.file_type().is_none_or(|ft| !ft.is_file()) {
            continue;
        }
        let Ok(relative) = entry.path().strip_prefix(root) else {
            continue;
        };
        let path = relative.to_string_lossy().replace('\\', "/");
        if denylist::is_denylisted(&path) {
            continue;
        }
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        out.push((path, size));
    }
    out
}
