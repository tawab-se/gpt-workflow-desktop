//! The Probe sidecar client. AGENTS.md section 15 "Engine"; Phase 6 F1/F2.
//!
//! Probe is a child process, never a library. Every call is bounded by
//! `discovery_timeout_seconds` and ended by process-tree kill on timeout
//! (section 12's rule, `exec::kill`). Output is JSON; every path it returns
//! is re-validated by the caller (`assemble`) — the engine is trusted for
//! ranking, never for path safety (F9).
//!
//! Verified against the pinned tag (`scripts/sidecar.json`, `v0.6.0-rc331`,
//! `--version` → `probe-code 0.6.0`):
//!
//! - `probe search <pattern> <path> --format json --max-results N --timeout S`
//!   → `{ "results": [ { "file", "lines": [start, end], "code",
//!   "bm25_score", "node_type", … } ], "limits": { … } }`
//! - `probe extract <file[:line]>… --format json`
//!   → `{ "results": [ { "file", "lines": [start, end], "code", "node_type" } ] }`
//! - `probe symbols <file>… --format json`
//!   → `[ { "file", "symbols": [ { "name", "kind", "signature", "line",
//!   "end_line" } ] } ]` — files only; a directory argument is refused.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use tokio::process::Command;

use crate::exec::kill::kill_tree;

/// The name Tauri gives the bundled external binary next to the app.
const BUNDLED_NAME: &str = "probe";

#[derive(Debug, thiserror::Error)]
pub enum DiscoveryError {
    #[error("the discovery engine is not installed: {0}")]
    Missing(String),

    #[error("the discovery engine did not answer within {0} seconds")]
    Timeout(u64),

    #[error("the discovery engine failed (exit {code:?}): {stderr}")]
    Exit { code: Option<i32>, stderr: String },

    #[error("the discovery engine's output could not be read: {0}")]
    Parse(String),

    #[error("the discovery engine could not be started: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone)]
pub struct Sidecar {
    path: PathBuf,
}

/// One ranked block from `search`.
#[derive(Debug, Clone)]
pub struct SearchHit {
    /// Absolute, as Probe printed it. Re-validated by the caller.
    pub file: String,
    pub start: i64,
    pub end: i64,
    pub code: String,
    pub score: f64,
}

/// One block from `extract`.
#[derive(Debug, Clone)]
pub struct ExtractHit {
    pub file: String,
    pub start: i64,
    pub end: i64,
    pub code: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Symbol {
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub signature: String,
    pub line: i64,
    #[serde(default)]
    pub end_line: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FileSymbols {
    pub file: String,
    #[serde(default)]
    pub symbols: Vec<Symbol>,
}

impl Sidecar {
    /// The bundled binary beside the executable (a built app), else the
    /// development location `src-tauri/binaries/probe-<triple>` — the same
    /// file `pnpm verify:sidecar` checks.
    pub fn locate() -> Result<Self, DiscoveryError> {
        let exe_name = if cfg!(windows) {
            format!("{BUNDLED_NAME}.exe")
        } else {
            BUNDLED_NAME.to_owned()
        };
        let mut tried = Vec::new();

        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let candidate = dir.join(&exe_name);
                if candidate.is_file() {
                    return Ok(Self { path: candidate });
                }
                tried.push(candidate.display().to_string());
            }
        }

        if let Ok(triple) = tauri::utils::platform::target_triple() {
            let suffix = if cfg!(windows) { ".exe" } else { "" };
            let candidate = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("binaries")
                .join(format!("{BUNDLED_NAME}-{triple}{suffix}"));
            if candidate.is_file() {
                return Ok(Self { path: candidate });
            }
            tried.push(candidate.display().to_string());
        }

        Err(DiscoveryError::Missing(format!(
            "looked for {}",
            tried.join(", ")
        )))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub async fn search(
        &self,
        root: &Path,
        query: &str,
        max_results: usize,
        timeout: Duration,
    ) -> Result<Vec<SearchHit>, DiscoveryError> {
        let secs = timeout.as_secs().max(1).to_string();
        let max = max_results.max(1).to_string();
        let args = [
            "search",
            query,
            ".",
            "--format",
            "json",
            "--max-results",
            &max,
            "--timeout",
            &secs,
        ];
        let stdout = self.run(root, &args, timeout).await?;
        let parsed: SearchResponse = serde_json::from_str(&stdout)
            .map_err(|e| DiscoveryError::Parse(format!("search: {e}")))?;
        Ok(parsed
            .results
            .into_iter()
            .filter_map(|r| {
                let (start, end) = lines_pair(&r.lines)?;
                Some(SearchHit {
                    file: r.file,
                    start,
                    end,
                    code: r.code,
                    score: r.bm25_score.or(r.score).unwrap_or(0.0),
                })
            })
            .collect())
    }

    /// `targets` are `path` or `path:line`, absolute or root-relative.
    pub async fn extract(
        &self,
        root: &Path,
        targets: &[String],
        timeout: Duration,
    ) -> Result<Vec<ExtractHit>, DiscoveryError> {
        if targets.is_empty() {
            return Ok(Vec::new());
        }
        let mut args: Vec<&str> = vec!["extract"];
        args.extend(targets.iter().map(String::as_str));
        args.extend(["--format", "json"]);
        let stdout = self.run(root, &args, timeout).await?;
        let parsed: ExtractResponse = serde_json::from_str(&stdout)
            .map_err(|e| DiscoveryError::Parse(format!("extract: {e}")))?;
        Ok(parsed
            .results
            .into_iter()
            .filter_map(|r| {
                let (start, end) = lines_pair(&r.lines)?;
                Some(ExtractHit {
                    file: r.file,
                    start,
                    end,
                    code: r.code,
                })
            })
            .collect())
    }

    /// Files only (a directory is refused by the tool).
    pub async fn symbols(
        &self,
        root: &Path,
        files: &[String],
        timeout: Duration,
    ) -> Result<Vec<FileSymbols>, DiscoveryError> {
        if files.is_empty() {
            return Ok(Vec::new());
        }
        let mut args: Vec<&str> = vec!["symbols"];
        args.extend(files.iter().map(String::as_str));
        args.extend(["--format", "json"]);
        let stdout = self.run(root, &args, timeout).await?;
        serde_json::from_str(&stdout).map_err(|e| DiscoveryError::Parse(format!("symbols: {e}")))
    }

    async fn run(
        &self,
        root: &Path,
        args: &[&str],
        timeout: Duration,
    ) -> Result<String, DiscoveryError> {
        let mut command = Command::new(&self.path);
        command
            .args(args)
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }

        let child = command.spawn()?;
        let pid = child.id();

        match tokio::time::timeout(timeout, child.wait_with_output()).await {
            Ok(Ok(output)) => {
                if !output.status.success() {
                    return Err(DiscoveryError::Exit {
                        code: output.status.code(),
                        stderr: String::from_utf8_lossy(&output.stderr)
                            .trim()
                            .chars()
                            .take(500)
                            .collect(),
                    });
                }
                Ok(String::from_utf8_lossy(&output.stdout).into_owned())
            }
            Ok(Err(e)) => Err(DiscoveryError::Io(e)),
            Err(_) => {
                // The child handle was dropped with the future (kill_on_drop);
                // the tree it may have spawned goes too (section 12).
                if let Some(pid) = pid {
                    kill_tree(pid);
                }
                Err(DiscoveryError::Timeout(timeout.as_secs()))
            }
        }
    }
}

fn lines_pair(lines: &[i64]) -> Option<(i64, i64)> {
    match lines {
        [start, end, ..] => Some((*start, *end)),
        [only] => Some((*only, *only)),
        _ => None,
    }
}

#[derive(Debug, Deserialize)]
struct SearchResponse {
    #[serde(default)]
    results: Vec<SearchResult>,
}

#[derive(Debug, Deserialize)]
struct SearchResult {
    file: String,
    #[serde(default)]
    lines: Vec<i64>,
    #[serde(default)]
    code: String,
    #[serde(default)]
    bm25_score: Option<f64>,
    #[serde(default)]
    score: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct ExtractResponse {
    #[serde(default)]
    results: Vec<ExtractResult>,
}

#[derive(Debug, Deserialize)]
struct ExtractResult {
    file: String,
    #[serde(default)]
    lines: Vec<i64>,
    #[serde(default)]
    code: String,
}
