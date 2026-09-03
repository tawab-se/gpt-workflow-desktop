//! Edit-path resolution. AGENTS.md section 9: relative, no `..`, not
//! absolute, and inside `root_path` after canonicalisation — a path that
//! escapes is `path_escape` and the whole changeset is rejected. Section 22
//! adds: never follow a symlink out of the root. Decision C8 adds: never
//! write inside `.git/`.

use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// Normalised, `/`-separated, project-relative.
    pub relative: String,
    /// The path to read and write, under the canonicalised root.
    pub absolute: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum PathEscape {
    #[error("the path is empty")]
    Empty,
    #[error("`{0}` is absolute; edit paths must be relative to the project root")]
    Absolute(String),
    #[error("`{0}` contains `..` and would leave the project root")]
    ParentComponent(String),
    #[error("`{0}` is inside `.git`, which DevAssist never writes")]
    GitInternal(String),
    #[error("`{0}` resolves outside the project root (a symlink points out of it)")]
    Symlink(String),
    #[error("the project root could not be resolved: {0}")]
    Root(String),
}

pub fn resolve(root: &Path, raw: &str) -> Result<Resolved, PathEscape> {
    let normalised = raw.trim().replace('\\', "/");
    if normalised.is_empty() {
        return Err(PathEscape::Empty);
    }

    let candidate = Path::new(&normalised);
    if candidate.is_absolute() || normalised.starts_with('/') || has_drive_prefix(&normalised) {
        return Err(PathEscape::Absolute(raw.to_owned()));
    }

    let mut parts: Vec<String> = Vec::new();
    for component in candidate.components() {
        match component {
            Component::Normal(part) => {
                let part = part.to_string_lossy();
                // Case-insensitively: NTFS and APFS resolve `.GIT` to the
                // same directory as `.git`, so an exact comparison let a
                // write reach `.GIT/hooks/post-commit` — a hook the app's own
                // next checkpoint commit would then execute, and one a revert
                // does not undo because it never touches `.git`.
                if part.eq_ignore_ascii_case(".git") {
                    return Err(PathEscape::GitInternal(raw.to_owned()));
                }
                parts.push(part.into_owned());
            }
            Component::CurDir => {}
            Component::ParentDir => return Err(PathEscape::ParentComponent(raw.to_owned())),
            Component::RootDir | Component::Prefix(_) => {
                return Err(PathEscape::Absolute(raw.to_owned()))
            }
        }
    }
    if parts.is_empty() {
        return Err(PathEscape::Empty);
    }

    let canonical_root = root
        .canonicalize()
        .map_err(|e| PathEscape::Root(e.to_string()))?;

    // Canonicalise the deepest ancestor that exists, so a symlinked
    // directory inside the project that points elsewhere is caught even
    // when the target file itself does not exist yet (a `create`).
    let mut index = parts.len();
    let (existing, remaining) = loop {
        let probe = parts[..index]
            .iter()
            .fold(canonical_root.clone(), |acc, p| acc.join(p));
        // `index == 0` probes the root itself, which exists.
        if index == 0 || probe.exists() {
            break (probe, &parts[index..]);
        }
        index -= 1;
    };

    let canonical_existing = existing
        .canonicalize()
        .map_err(|e| PathEscape::Root(e.to_string()))?;
    if !canonical_existing.starts_with(&canonical_root) {
        return Err(PathEscape::Symlink(raw.to_owned()));
    }

    let absolute = remaining
        .iter()
        .fold(canonical_existing, |acc, p| acc.join(p));

    Ok(Resolved {
        relative: parts.join("/"),
        absolute,
    })
}

/// `C:/...` on a Linux build is not `is_absolute`, but it is still not a
/// project-relative path and must not be joined onto the root.
fn has_drive_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NTFS and APFS resolve these to the same directory as `.git`, so an
    /// exact comparison let a write reach `.GIT/hooks/post-commit` — a hook
    /// the next checkpoint commit would execute, and one revert never undoes.
    #[test]
    fn a_git_directory_is_refused_whatever_its_case() {
        let root = std::env::temp_dir();
        for raw in [
            ".git/config",
            ".GIT/config",
            ".Git/hooks/post-commit",
            ".giT/HEAD",
            "src/.GIT/x",
        ] {
            assert!(
                matches!(resolve(&root, raw), Err(PathEscape::GitInternal(_))),
                "{raw} must be refused"
            );
        }
    }

    #[test]
    fn an_ordinary_path_is_still_allowed() {
        let root = std::env::temp_dir();
        assert!(resolve(&root, "src/app/page.tsx").is_ok());
        // A name that merely contains "git" is not the git directory.
        assert!(resolve(&root, "src/gitignore-helper.ts").is_ok());
        assert!(
            resolve(&root, ".gitignore").is_ok(),
            "a dotfile is not .git"
        );
    }
}
