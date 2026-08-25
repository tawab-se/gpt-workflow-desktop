//! Path validation, Git detection, and command suggestion for project
//! registration. AGENTS.md section 7; this file's decisions are recorded as
//! P1-P6 in `prompts/phase-1-projects.md`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::store::projects::Stage;

#[derive(Debug, thiserror::Error)]
pub enum DetectError {
    #[error("`{0}` does not exist")]
    NotFound(String),

    #[error("`{0}` is not a directory")]
    NotADirectory(String),

    #[error("could not resolve `{path}`: {source}")]
    Canonicalize {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("a project root cannot contain DevLoop's own data directory")]
    ContainsAppData,
}

/// One suggested command, with the file that produced it so the UI can show
/// "from package.json" (P3).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestedCommand {
    pub stage: Stage,
    pub command: String,
    pub source: String,
}

/// Confirms the path exists, is a directory, and canonicalises it.
///
/// Rejects a root that is, or is an ancestor of, `app_data_dir` — registering
/// DevLoop's own data directory (or a parent of it) as a project would let a
/// later run write over the database and run logs it depends on.
pub fn validate_root(path: &str, app_data_dir: &Path) -> Result<PathBuf, DetectError> {
    let raw = Path::new(path);
    if !raw.exists() {
        return Err(DetectError::NotFound(path.to_owned()));
    }
    if !raw.is_dir() {
        return Err(DetectError::NotADirectory(path.to_owned()));
    }

    let canonical = raw
        .canonicalize()
        .map_err(|source| DetectError::Canonicalize {
            path: path.to_owned(),
            source,
        })?;

    if let Ok(app_data_canonical) = app_data_dir.canonicalize() {
        if app_data_canonical.starts_with(&canonical) {
            return Err(DetectError::ContainsAppData);
        }
    }

    Ok(canonical)
}

/// True only when `root` is itself the Git worktree root — a folder inside
/// someone else's repository is not itself a Git project (P6/W3).
pub fn detect_git(root: &Path) -> bool {
    match git2::Repository::discover(root) {
        Ok(repo) => repo.workdir().map(|wd| wd == root).unwrap_or(false),
        Err(_) => false,
    }
}

/// `git2::Repository::init`, called only after the user has ticked the
/// consent checkbox (AGENTS.md section 7 item 3).
pub fn git_init(root: &Path) -> Result<(), git2::Error> {
    git2::Repository::init(root)?;
    Ok(())
}

/// Inspects `package.json`, `.csproj` / `.sln`, and `pom.xml` for build/start/
/// test command suggestions (P3). Returns at most one suggestion per stage —
/// the first toolchain match wins, since a folder mixing all three is not a
/// case this phase needs to resolve.
pub fn suggest_commands(root: &Path) -> Vec<SuggestedCommand> {
    if let Some(commands) = suggest_from_package_json(root) {
        return commands;
    }
    if let Some(commands) = suggest_from_dotnet(root) {
        return commands;
    }
    if let Some(commands) = suggest_from_maven(root) {
        return commands;
    }
    Vec::new()
}

/// P4: the package manager is chosen from the lockfile present, because a
/// wrong suggestion is worse than none.
fn suggest_from_package_json(root: &Path) -> Option<Vec<SuggestedCommand>> {
    let manifest_path = root.join("package.json");
    let raw = fs::read_to_string(&manifest_path).ok()?;
    let manifest: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let scripts = manifest.get("scripts")?.as_object()?;

    let runner = if root.join("pnpm-lock.yaml").is_file() {
        "pnpm"
    } else if root.join("yarn.lock").is_file() {
        "yarn"
    } else {
        "npm"
    };

    let run = |script: &str| -> Option<String> {
        scripts.get(script)?;
        Some(match runner {
            "npm" => format!("npm run {script}"),
            other => format!("{other} {script}"),
        })
    };

    // `test` maps to `npm test` / `pnpm test` / `yarn test` without `run`,
    // matching each tool's own convention.
    let test = scripts.get("test").map(|_| match runner {
        "npm" => "npm test".to_owned(),
        other => format!("{other} test"),
    });

    let mut commands = Vec::new();
    if let Some(command) = run("build") {
        commands.push(SuggestedCommand {
            stage: Stage::Build,
            command,
            source: "package.json".to_owned(),
        });
    }
    if let Some(command) = run("dev").or_else(|| run("start")) {
        commands.push(SuggestedCommand {
            stage: Stage::Start,
            command,
            source: "package.json".to_owned(),
        });
    }
    if let Some(command) = test {
        commands.push(SuggestedCommand {
            stage: Stage::Test,
            command,
            source: "package.json".to_owned(),
        });
    }

    if commands.is_empty() {
        None
    } else {
        Some(commands)
    }
}

fn suggest_from_dotnet(root: &Path) -> Option<Vec<SuggestedCommand>> {
    let has_dotnet = fs::read_dir(root)
        .ok()?
        .filter_map(|e| e.ok())
        .any(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.ends_with(".csproj") || name.ends_with(".sln")
        });
    if !has_dotnet {
        return None;
    }

    let source = if fs::read_dir(root)
        .ok()?
        .filter_map(|e| e.ok())
        .any(|e| e.file_name().to_string_lossy().ends_with(".sln"))
    {
        "*.sln"
    } else {
        "*.csproj"
    };

    Some(vec![
        SuggestedCommand {
            stage: Stage::Build,
            command: "dotnet build".to_owned(),
            source: source.to_owned(),
        },
        SuggestedCommand {
            stage: Stage::Start,
            command: "dotnet run".to_owned(),
            source: source.to_owned(),
        },
        SuggestedCommand {
            stage: Stage::Test,
            command: "dotnet test".to_owned(),
            source: source.to_owned(),
        },
    ])
}

/// P3: Maven, added beyond section 7's two named toolchains because the
/// client's own example project is Maven + Vite.
fn suggest_from_maven(root: &Path) -> Option<Vec<SuggestedCommand>> {
    if !root.join("pom.xml").is_file() {
        return None;
    }
    Some(vec![
        SuggestedCommand {
            stage: Stage::Build,
            command: "mvn -q package".to_owned(),
            source: "pom.xml".to_owned(),
        },
        SuggestedCommand {
            stage: Stage::Start,
            command: "mvn spring-boot:run".to_owned(),
            source: "pom.xml".to_owned(),
        },
        SuggestedCommand {
            stage: Stage::Test,
            command: "mvn test".to_owned(),
            source: "pom.xml".to_owned(),
        },
    ])
}
