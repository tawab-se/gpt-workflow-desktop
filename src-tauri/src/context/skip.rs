//! Directories never worth walking.
//!
//! Every walk in this app — the symbol map, the file picker, the agent's own
//! listing — relied on `.gitignore` to keep it out of `node_modules`. That
//! holds for a repository someone set up properly and fails for everything
//! else: a folder that is not a Git project at all, one scaffolded moments ago,
//! or one whose ignore file simply does not mention it.
//!
//! Measured on a real Next.js project: 290 source files against 37,067 inside
//! `node_modules`. Walking it took 306ms rather than 57ms on Linux, and
//! several times that on Windows, to return exactly the same answer — the
//! dependency tree contains nothing the model should be reading. It is not the
//! user's code, it is enormous, and a file pulled from it into context costs
//! tokens for something the model already knows.
//!
//! So these are skipped by name, regardless of what any ignore file says.
//! Keeping the list explicit rather than inferring "large directory" means the
//! rule is predictable: a user can see why their folder was not read.

/// Directory names skipped anywhere in a project tree.
///
/// Dependency caches, build outputs, and version-control internals. Each is
/// either machine-generated or someone else's code; none is something the user
/// asked the model to look at.
pub const SKIP_DIRS: &[&str] = &[
    // JavaScript and friends
    "node_modules",
    ".yarn",
    ".pnpm-store",
    "bower_components",
    // Python
    ".venv",
    "venv",
    "__pycache__",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    // Rust, Java, Ruby, iOS
    "target",
    ".gradle",
    "Pods",
    ".bundle",
    // Build output and framework caches. `dist` and `build` are deliberately
    // absent: a hand-written site is served from them, so they can hold the
    // only page a project has.
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".turbo",
    ".parcel-cache",
    ".angular",
    ".cache",
    // Version control and tooling
    ".git",
    ".hg",
    ".svn",
    ".idea",
    ".vscode",
    ".DS_Store",
];

/// Whether a directory name is one to skip.
pub fn is_skipped_dir(name: &str) -> bool {
    SKIP_DIRS.contains(&name)
}

/// Whether a project-relative path passes through a skipped directory.
///
/// Checked per component so a nested cache is caught too — a monorepo has a
/// `node_modules` under every package, not only at the root.
pub fn is_skipped_path(relative: &str) -> bool {
    relative.split(['/', '\\']).any(is_skipped_dir)
}

/// Apply the skip list to a walker.
///
/// A `filter_entry` predicate, so a skipped directory is not descended into
/// rather than being walked and discarded — which is the whole point: the cost
/// is in visiting 46,000 entries, not in filtering them afterwards.
pub fn configure(builder: &mut ignore::WalkBuilder) -> &mut ignore::WalkBuilder {
    builder.filter_entry(|entry| {
        // Files are always kept; only directories prune.
        if entry.file_type().is_some_and(|ft| ft.is_file()) {
            return true;
        }
        entry
            .file_name()
            .to_str()
            .is_none_or(|name| !is_skipped_dir(name))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dependency_and_build_caches_are_skipped() {
        for name in ["node_modules", ".venv", "target", ".next", ".git"] {
            assert!(is_skipped_dir(name), "{name} should be skipped");
        }
    }

    /// `dist` and `build` hold the page a hand-written site is served from, so
    /// skipping them would make those projects unpreviewable.
    #[test]
    fn published_output_directories_are_kept() {
        for name in ["dist", "build", "public", "src", "app"] {
            assert!(!is_skipped_dir(name), "{name} must still be walked");
        }
    }

    /// A monorepo has a `node_modules` under every package, not only at the
    /// root, so the check is per component rather than a prefix.
    #[test]
    fn a_nested_cache_is_caught() {
        assert!(is_skipped_path("packages/web/node_modules/react/index.js"));
        assert!(is_skipped_path("node_modules/react/index.js"));
        assert!(is_skipped_path("apps\\api\\.venv\\lib\\x.py"));
        assert!(!is_skipped_path("src/components/Button.tsx"));
    }

    /// The paths a model would plausibly ask for by name, which pruning the
    /// walk alone does not stop.
    #[test]
    fn the_paths_a_model_might_name_directly_are_refused() {
        for path in [
            "node_modules/react/index.js",
            "node_modules/.pnpm/react@18/node_modules/react/cjs/react.production.min.js",
            "packages/ui/node_modules/lodash/lodash.js",
            ".next/server/app/page.js",
            "target/debug/build/x/out",
            ".venv/lib/python3.12/site-packages/flask/app.py",
        ] {
            assert!(is_skipped_path(path), "{path} should be refused");
        }
    }

    /// And the paths it legitimately needs must still be readable.
    #[test]
    fn a_projects_own_source_is_always_readable() {
        for path in [
            "package.json",
            "src/App.tsx",
            "app/page.tsx",
            "dist/index.html",
            "public/index.html",
            "tailwind.config.js",
            "vite.config.ts",
        ] {
            assert!(!is_skipped_path(path), "{path} must stay readable");
        }
    }

    /// A file whose *name* resembles a cache is still the user's own code.
    #[test]
    fn a_file_named_like_a_cache_is_not_skipped() {
        assert!(!is_skipped_path("src/node_modules.md"));
        assert!(!is_skipped_path("docs/target.txt"));
    }
}
