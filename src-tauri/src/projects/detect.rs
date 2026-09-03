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

    #[error("a project root cannot contain DevAssist's own data directory")]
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
/// DevAssist's own data directory (or a parent of it) as a project would let a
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

/// The address a project serves on, read from its start command and manifest.
///
/// A React project arrives with `http://localhost:3000` and a Vite one with
/// `:5173`, so the field is already right for the common case and the user
/// only touches it to choose something else. An unrecognised stack gets
/// nothing: the first run will report its own address.
///
/// Shared by folder import and by the check that runs after an apply, so a
/// project the agent scaffolds is set up exactly like one the user imported.
pub fn suggested_app_url(root: &Path, commands: &[SuggestedCommand]) -> Option<String> {
    let start = commands
        .iter()
        .find(|command| command.stage == Stage::Start)?;
    // Precedence, most specific first: a port written into the command, then
    // one written into the package script that command runs, then the
    // framework default. The middle step matters because the detected command
    // is usually `npm run dev`, which hides the `--port` the script itself
    // carries — without it the preview would point at the framework default
    // while the server listened somewhere else.
    let runtime = crate::projects::port::runtime_of(&start.command, root);
    let port = command_port(&start.command)
        .or_else(|| script_port(root, &start.command))
        .or_else(|| crate::projects::port::default_port(runtime))?;
    Some(format!("http://localhost:{port}"))
}

/// The port written into the `package.json` script a runner command invokes.
///
/// `npm run dev` says nothing about the port, but the `dev` script it runs may
/// say `vite --port 4321`. Only the named script is read, so an unrelated
/// script's port is never borrowed.
fn script_port(root: &Path, command: &str) -> Option<u16> {
    let mut tokens = command.split_whitespace();
    let runner = tokens.next()?;
    if !matches!(runner, "npm" | "pnpm" | "yarn" | "bun") {
        return None;
    }
    // `npm run dev` names the script third, `pnpm dev` second.
    let script = match tokens.next()? {
        "run" => tokens.next()?,
        other => other,
    };
    let raw = fs::read_to_string(root.join("package.json")).ok()?;
    let manifest: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let body = manifest.get("scripts")?.get(script)?.as_str()?;
    command_port(body)
}

/// A port written explicitly into a command, e.g. `next dev -p 4100`.
pub fn command_port(command: &str) -> Option<u16> {
    let tokens: Vec<&str> = command.split_whitespace().collect();
    for (index, token) in tokens.iter().enumerate() {
        let value = match *token {
            "-p" | "--port" => tokens.get(index + 1).copied(),
            other => other
                .strip_prefix("--port=")
                .or_else(|| other.strip_prefix("-p=")),
        };
        if let Some(port) = value.and_then(|text| text.parse::<u16>().ok()) {
            if port > 0 {
                return Some(port);
            }
        }
    }
    None
}

#[cfg(test)]
mod detected_stacks {
    use super::*;

    /// Detection is driven by the project's own manifest, not a hardcoded
    /// framework list, so every stack that declares its scripts is covered.
    /// Written as a table because the requirement is explicitly "any stack":
    /// React, Next, Angular, Remix, Vue, Tauri, or anything else.
    fn write(root: &Path, name: &str, body: &str) {
        std::fs::create_dir_all(root).unwrap();
        std::fs::write(root.join(name), body).unwrap();
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("detect_stack_{tag}"));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn every_node_stack_gets_a_start_command_from_its_own_scripts() {
        let cases: &[(&str, &str, &str)] = &[
            (
                "vite_react",
                r#"{"scripts":{"dev":"vite","build":"vite build"}}"#,
                "npm run dev",
            ),
            (
                "next",
                r#"{"scripts":{"dev":"next dev","build":"next build"}}"#,
                "npm run dev",
            ),
            (
                "angular",
                r#"{"scripts":{"start":"ng serve","build":"ng build"}}"#,
                "npm run start",
            ),
            (
                "remix",
                r#"{"scripts":{"dev":"remix vite:dev"}}"#,
                "npm run dev",
            ),
            (
                "tauri",
                r#"{"scripts":{"dev":"vite","tauri":"tauri"}}"#,
                "npm run dev",
            ),
        ];
        for (tag, manifest, expected_start) in cases {
            let root = scratch(tag);
            write(&root, "package.json", manifest);
            let commands = suggest_commands(&root);
            let start = commands
                .iter()
                .find(|c| c.stage == Stage::Start)
                .unwrap_or_else(|| panic!("{tag}: a start command must be detected"));
            assert_eq!(&start.command, expected_start, "{tag}");
        }
    }

    /// The lockfile chooses the runner, so a pnpm project is not told to use
    /// npm — and the app URL follows the port written into the command.
    #[test]
    fn the_runner_and_the_port_come_from_the_project() {
        let root = scratch("pnpm_vue");
        // A real Vite project declares the dependency, which is how the
        // runtime is recognised behind a bare `pnpm dev`.
        write(
            &root,
            "package.json",
            r#"{"scripts":{"dev":"vite --port 4321"},"devDependencies":{"vite":"^5"}}"#,
        );
        write(&root, "pnpm-lock.yaml", "");
        let commands = suggest_commands(&root);
        let start = commands.iter().find(|c| c.stage == Stage::Start).unwrap();
        assert_eq!(start.command, "pnpm dev");
        assert_eq!(
            suggested_app_url(&root, &commands).as_deref(),
            Some("http://localhost:4321"),
            "a port in the command beats the framework default",
        );
    }

    /// Not every project is Node, and a .NET or Java project must be set up
    /// too rather than falling through to nothing.
    #[test]
    fn a_dotnet_project_is_detected_without_a_package_json() {
        let root = scratch("dotnet");
        write(
            &root,
            "app.csproj",
            "<Project Sdk=\"Microsoft.NET.Sdk\"></Project>",
        );
        let commands = suggest_commands(&root);
        assert!(
            commands.iter().any(|c| c.stage == Stage::Start),
            "expected a start command, got {commands:?}",
        );
    }

    /// An empty folder is the state a project is registered in before the
    /// agent scaffolds it: nothing is guessed, which is why detection has to
    /// run again after the apply.
    #[test]
    fn an_empty_folder_yields_nothing_to_guess() {
        let root = scratch("empty");
        assert!(suggest_commands(&root).is_empty());
    }
}
