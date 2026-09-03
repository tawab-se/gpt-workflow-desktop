//! Fixture projects, built on disk at test time rather than checked in.
//!
//! A fixture is a real Git repository with real files, because the thing under
//! test is a decision about paths that exist or do not: a mocked filesystem
//! would let a wrong answer pass. Each one is removed when its handle drops.

use std::fs;
use std::path::{Path, PathBuf};

use devloop_lib::store::projects::Project;

pub struct Fixture {
    root: PathBuf,
    name: &'static str,
}

impl Fixture {
    /// A committed Git project containing `files`, each `(path, content)`.
    pub fn git(name: &'static str, files: &[(&str, &str)]) -> Self {
        let root = std::env::temp_dir().join(format!(
            "devloop-eval-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("fixture root");

        let repo = git2::Repository::init(&root).expect("git init");
        {
            let mut config = repo.config().unwrap();
            config.set_str("user.name", "DevLoop Eval").unwrap();
            config.set_str("user.email", "eval@local").unwrap();
        }
        for (relative, content) in files {
            let target = root.join(relative);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(target, content).unwrap();
        }
        {
            let mut index = repo.index().unwrap();
            index
                .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
                .unwrap();
            index.write().unwrap();
            let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
            let signature = repo.signature().unwrap();
            repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[])
                .unwrap();
        }
        Fixture { root, name }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn exists(&self, relative: &str) -> bool {
        self.root.join(relative).exists()
    }

    /// The registered project as the app would hold it.
    pub fn project(&self) -> Project {
        Project {
            id: 1,
            name: self.name.to_owned(),
            root_path: self.root.display().to_string(),
            app_url: None,
            instructions: String::new(),
            is_git: true,
            discovery_enabled: true,
            archived: false,
            created_at: "2026-01-01T00:00:00.000Z".to_owned(),
            updated_at: "2026-01-01T00:00:00.000Z".to_owned(),
            last_opened_at: None,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// A project with no files at all — a folder the user has just registered.
///
/// The shape that produced the scaffolding failure: asked for a landing page
/// here, the model created a whole Next.js or React project, because nothing
/// told it the project was empty or that the request alone decides the stack.
pub fn empty_project() -> Fixture {
    Fixture::git("empty", &[])
}

/// A small Remix-shaped app with no `app/routes/ping.ts` — the shape every
/// delete-instead-of-create failure was reproduced against.
pub fn remix_without_ping() -> Fixture {
    Fixture::git(
        "remix",
        &[
            (
                "package.json",
                "{\n  \"name\": \"fixture\",\n  \"private\": true\n}\n",
            ),
            (
                "app/root.tsx",
                "export default function App() {\n  return null;\n}\n",
            ),
            (
                "app/routes/health.ts",
                "export const loader = () => new Response('ok');\n",
            ),
        ],
    )
}
