//! Check that dependencies a proposal adds actually exist on the registry.
//!
//! A model asked for "shadecn" wrote `@shadecn/ui` into `package.json`. The
//! changeset was valid — well-formed JSON at a legal path — and applied
//! cleanly, so the app reported success. The failure surfaced minutes later in
//! the user's own terminal as `404 Not Found`, with `npm install` refusing to
//! install anything at all: one invented name blocks every real dependency
//! beside it.
//!
//! Nothing in validation could catch that, because whether a package exists is
//! not a property of the file. So it is checked here instead, against the
//! registry, and reported as a warning on the proposal rather than an error:
//! the edit is legitimate and the user may have meant a private or
//! yet-unpublished package. The point is that they find out before they run
//! the install, not after.

use std::collections::BTreeSet;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::changeset::schema::{Changeset, Edit};

/// How long to wait on the registry before giving up on a name.
///
/// Short on purpose: this runs while the user is looking at a proposal, and a
/// slow registry must not hold the interface. A timeout is reported as
/// "unknown", never as missing.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(4);

/// At most this many names are looked up, so a manifest with a hundred
/// dependencies cannot turn one proposal into a hundred requests.
const MAX_LOOKUPS: usize = 24;

/// A dependency the registry does not have under that name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingDependency {
    /// The manifest the name was written into.
    pub path: String,
    /// The name exactly as written, so the user can see the typo.
    pub name: String,
    /// A published name close enough to be worth suggesting, when there is one.
    pub suggestion: Option<String>,
}

/// Every dependency name a changeset adds to a `package.json`.
///
/// Reads the proposed content, not the file on disk, because the point is to
/// judge the proposal before it is applied. Only the four dependency maps npm
/// installs from are read.
pub fn added_dependencies(changeset: &Changeset) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for edit in &changeset.edits {
        let (path, content) = match edit {
            Edit::Create { path, content } | Edit::Replace { path, content } => (path, content),
            // A patch's content is a fragment, not a manifest, so a name can
            // only be read reliably from a whole-file write.
            Edit::Patch { .. } | Edit::Delete { .. } => continue,
        };
        if !path.ends_with("package.json") {
            continue;
        }
        let Ok(manifest) = serde_json::from_str::<Value>(content) else {
            continue;
        };
        for group in [
            "dependencies",
            "devDependencies",
            "peerDependencies",
            "optionalDependencies",
        ] {
            let Some(entries) = manifest.get(group).and_then(Value::as_object) else {
                continue;
            };
            for name in entries.keys() {
                found.push((path.clone(), name.clone()));
            }
        }
    }
    found
}

/// Which of a changeset's added dependencies the registry does not have.
///
/// Names are de-duplicated across manifests, and anything that cannot be
/// resolved — an offline machine, a timeout, a private registry — is treated
/// as present. A warning the user cannot act on is worse than none, and a
/// false "this does not exist" would undermine every true one.
pub async fn missing(changeset: &Changeset) -> Vec<MissingDependency> {
    let added = added_dependencies(changeset);
    if added.is_empty() {
        return Vec::new();
    }

    let client = match reqwest::Client::builder().timeout(LOOKUP_TIMEOUT).build() {
        Ok(client) => client,
        Err(_) => return Vec::new(),
    };

    let mut checked: BTreeSet<&str> = BTreeSet::new();
    let mut missing = Vec::new();
    for (path, name) in &added {
        if missing.len() >= MAX_LOOKUPS || checked.len() >= MAX_LOOKUPS {
            break;
        }
        // A local path or a git URL is not a registry name.
        if !is_registry_name(name) || !checked.insert(name.as_str()) {
            continue;
        }
        if let Published::No = published(&client, name).await {
            missing.push(MissingDependency {
                path: path.clone(),
                name: name.clone(),
                suggestion: suggest(name),
            });
        }
    }
    missing
}

/// Whether the registry has a package, with "cannot tell" kept distinct from
/// "no" so an unreachable network never produces a warning.
enum Published {
    Yes,
    No,
    Unknown,
}

async fn published(client: &reqwest::Client, name: &str) -> Published {
    // The registry encodes a scope's slash, and a HEAD is enough: only the
    // status matters, so the packument is never downloaded.
    let url = format!("https://registry.npmjs.org/{}", name.replace('/', "%2f"));
    match client.head(&url).send().await {
        Ok(response) if response.status().as_u16() == 404 => Published::No,
        Ok(response) if response.status().is_success() => Published::Yes,
        // Any other status is the registry declining to answer, not an answer.
        Ok(_) => Published::Unknown,
        Err(_) => Published::Unknown,
    }
}

/// Whether a version specifier names a registry package at all.
fn is_registry_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 214 {
        return false;
    }
    // npm's own rules, enough to skip what is obviously not a package name.
    let body = name.strip_prefix('@').map_or(name, |rest| rest);
    !body.starts_with('.')
        && !body.starts_with('_')
        && !name.contains("://")
        && !name.contains('\\')
        && name.chars().filter(|c| *c == '/').count() <= 1
}

/// A published name close enough to be worth naming in the warning.
///
/// Deliberately a small table rather than a fuzzy search: a wrong suggestion
/// costs more than none, and these are the confusions that actually occur.
/// Each entry is a name the registry really serves, and the shadcn case is
/// here because it is the one that prompted this check — the library is added
/// by its own CLI, so no manifest entry is right.
fn suggest(name: &str) -> Option<String> {
    let lower = name.to_lowercase();
    const NEAR: &[(&str, &str)] = &[
        ("shadecn", "shadcn"),
        ("shadcn/ui", "shadcn"),
        ("tailwind", "tailwindcss"),
        ("react-dom/client", "react-dom"),
        ("vite-plugin-react", "@vitejs/plugin-react"),
    ];
    for (wrong, right) in NEAR {
        if lower.contains(wrong) {
            return Some((*right).to_owned());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(body: &str) -> Changeset {
        Changeset {
            summary: "scaffold".into(),
            edits: vec![Edit::Create {
                path: "package.json".into(),
                content: body.to_owned(),
            }],
        }
    }

    #[test]
    fn every_dependency_group_is_read() {
        let changeset = manifest(
            r#"{"dependencies":{"react":"^18"},
                "devDependencies":{"vite":"^5"},
                "peerDependencies":{"typescript":"^5"},
                "optionalDependencies":{"fsevents":"^2"}}"#,
        );
        let names: Vec<String> = added_dependencies(&changeset)
            .into_iter()
            .map(|(_, name)| name)
            .collect();
        assert_eq!(names, vec!["react", "vite", "typescript", "fsevents"]);
    }

    #[test]
    fn a_manifest_that_is_not_json_is_skipped_rather_than_failing() {
        assert!(added_dependencies(&manifest("not json at all")).is_empty());
    }

    /// A patch carries a fragment, so a name read from it could be a
    /// coincidence in surrounding context.
    #[test]
    fn only_whole_file_writes_are_read() {
        let changeset = Changeset {
            summary: "s".into(),
            edits: vec![Edit::Patch {
                path: "package.json".into(),
                blocks: vec![],
            }],
        };
        assert!(added_dependencies(&changeset).is_empty());
    }

    #[test]
    fn a_file_that_is_not_a_manifest_is_ignored() {
        let changeset = Changeset {
            summary: "s".into(),
            edits: vec![Edit::Create {
                path: "src/data.json".into(),
                content: r#"{"dependencies":{"nope":"^1"}}"#.into(),
            }],
        };
        assert!(added_dependencies(&changeset).is_empty());
    }

    #[test]
    fn a_nested_manifest_is_still_read() {
        let changeset = Changeset {
            summary: "s".into(),
            edits: vec![Edit::Create {
                path: "apps/web/package.json".into(),
                content: r#"{"dependencies":{"react":"^18"}}"#.into(),
            }],
        };
        assert_eq!(added_dependencies(&changeset).len(), 1);
    }

    #[test]
    fn a_local_or_git_specifier_is_not_looked_up() {
        assert!(!is_registry_name("./local/thing"));
        assert!(!is_registry_name("https://example.com/pkg.tgz"));
        assert!(is_registry_name("react"));
        assert!(is_registry_name("@scope/pkg"));
    }

    /// The exact name that caused the reported failure.
    #[test]
    fn the_reported_typo_gets_the_real_package_suggested() {
        assert_eq!(suggest("@shadecn/ui").as_deref(), Some("shadcn"));
    }

    #[test]
    fn an_unknown_name_gets_no_invented_suggestion() {
        assert_eq!(suggest("some-genuinely-unknown-package"), None);
    }
}

/// Against the real registry, using the manifest that actually failed.
/// Ignored by default so the suite stays offline and deterministic; run with
/// `cargo test -- --ignored registry` to check the behaviour end to end.
#[cfg(test)]
mod registry_tests {
    use super::*;

    fn scaffolded() -> Changeset {
        Changeset {
            summary: "initial React project".into(),
            edits: vec![Edit::Create {
                path: "package.json".into(),
                content: r#"{
                    "dependencies": {
                        "react": "^18.0.0",
                        "react-dom": "^18.0.0",
                        "@shadecn/ui": "latest"
                    },
                    "devDependencies": {
                        "typescript": "^5.0.0",
                        "vite": "^4.0.0",
                        "@vitejs/plugin-react": "^4.0.0",
                        "tailwindcss": "^3.0.0"
                    }
                }"#
                .into(),
            }],
        }
    }

    #[tokio::test]
    #[ignore = "needs the network"]
    async fn the_invented_package_is_the_only_one_reported() {
        let found = missing(&scaffolded()).await;
        assert_eq!(
            found.len(),
            1,
            "only the invented name is missing: {found:?}"
        );
        assert_eq!(found[0].name, "@shadecn/ui");
        assert_eq!(found[0].path, "package.json");
        assert_eq!(found[0].suggestion.as_deref(), Some("shadcn"));
    }

    #[tokio::test]
    #[ignore = "needs the network"]
    async fn a_manifest_of_real_packages_reports_nothing() {
        let changeset = Changeset {
            summary: "real".into(),
            edits: vec![Edit::Create {
                path: "package.json".into(),
                content: r#"{"dependencies":{"react":"^18","react-dom":"^18"},
                             "devDependencies":{"vite":"^5","tailwindcss":"^3"}}"#
                    .into(),
            }],
        };
        assert!(missing(&changeset).await.is_empty());
    }
}
