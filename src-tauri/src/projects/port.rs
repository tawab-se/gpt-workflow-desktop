//! Making the project's app URL decide the port its dev server runs on.
//!
//! The app URL is an instruction, not an observation: setting it to `:4100`
//! means "serve there", and the launcher's job is to make that true. Detection
//! then only fills the field in when it is blank, so nothing the user typed is
//! ever argued with.
//!
//! Two mechanisms are needed, because neither works everywhere:
//!
//! - **The flag.** An explicit port flag beats every environment variable, and
//!   for the tools that read one at all, a later flag beats an earlier one. So
//!   appending `-- --port 4100` overrides a port hardcoded inside a package
//!   script, which is the common case and the one an env var cannot touch.
//! - **The environment.** Create React App has no port flag at all and reads
//!   `PORT` only, so the flag alone would miss it.
//!
//! Verified against the installed tools rather than documentation: Next.js
//! registers `-p` with Commander, whose precedence is flag over env over
//! default, and Vite and Astro never read `PORT`.

use std::path::Path;

/// The port a URL names, or `None` when it names none.
///
/// Deliberately not `listen_address`, which fills in 80 or 443 from the scheme:
/// a URL with no port must mean "leave the port alone", not "serve on 80".
pub fn url_port(url: &str) -> Option<u16> {
    let (_, rest) = url.split_once("://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = rest[..end].rsplit('@').next()?;
    // The port follows the last colon, but only one outside an IPv6 literal.
    let after_host = if authority.starts_with('[') {
        let close = authority.find(']')?;
        &authority[close + 1..]
    } else {
        authority
    };
    let port = after_host.rsplit_once(':')?.1;
    if port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    port.parse::<u16>().ok().filter(|value| *value > 0)
}

/// How a project's dev server is told which port to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortFlag {
    /// The flag itself, e.g. `--port`.
    pub flag: &'static str,
    /// Whether the value is a separate argument (`--port 4100`) or joined by
    /// `=`. Separate is accepted everywhere the flag exists.
    pub separate: bool,
}

/// The framework a start command belongs to, as far as the port is concerned.
///
/// Read from the command text rather than the project's dependencies, because
/// the command is what actually runs: a repository holding both a Vite app and
/// a Django service has two start commands and two answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runtime {
    Next,
    Vite,
    Angular,
    Nuxt,
    Astro,
    Remix,
    Storybook,
    Django,
    Flask,
    Uvicorn,
    Rails,
    Laravel,
    /// Create React App: `PORT` only, no flag exists.
    CreateReactApp,
    /// Nothing recognised. The environment is still set, which is all that can
    /// honestly be done.
    Unknown,
}

impl Runtime {
    /// The port flag to append, when the runtime has one.
    pub fn port_flag(self) -> Option<PortFlag> {
        let separate = |flag| {
            Some(PortFlag {
                flag,
                separate: true,
            })
        };
        match self {
            Runtime::Next | Runtime::Storybook | Runtime::Rails => separate("-p"),
            Runtime::Vite
            | Runtime::Angular
            | Runtime::Nuxt
            | Runtime::Astro
            | Runtime::Remix
            | Runtime::Flask
            | Runtime::Uvicorn
            | Runtime::Laravel => separate("--port"),
            // Django's port is positional (`runserver 0.0.0.0:4100`), and CRA
            // has no flag at all. Both are handled by the caller.
            Runtime::Django | Runtime::CreateReactApp | Runtime::Unknown => None,
        }
    }

    /// The environment variables this runtime reads for its port. Set even
    /// when a flag is appended: the flag wins, and the variables cost nothing
    /// while covering a script that forwards no arguments.
    pub fn port_env(self) -> &'static [&'static str] {
        match self {
            Runtime::Nuxt => &["NUXT_PORT", "NITRO_PORT", "PORT"],
            Runtime::Storybook => &["SBCONFIG_PORT", "PORT"],
            Runtime::Flask => &["FLASK_RUN_PORT", "PORT"],
            Runtime::Uvicorn => &["UVICORN_PORT", "PORT"],
            Runtime::Laravel => &["SERVER_PORT", "PORT"],
            // Vite, Angular and Astro read none of these, but `PORT` is
            // harmless and is what a plain Node server usually honours.
            _ => &["PORT"],
        }
    }
}

/// Which runtime a start command drives.
///
/// Matched on the command text, longest-specific first: `next` before `react`,
/// because a Next project's dependencies contain both.
pub fn runtime_of(command: &str, root: &Path) -> Runtime {
    let lower = command.to_lowercase();
    let has = |needle: &str| lower.contains(needle);

    if has("next ") || has("next dev") || lower.ends_with("next") {
        return Runtime::Next;
    }
    if has("storybook") {
        return Runtime::Storybook;
    }
    if has("ng serve") || has("ng ") && has("serve") {
        return Runtime::Angular;
    }
    if has("nuxt") {
        return Runtime::Nuxt;
    }
    if has("astro") {
        return Runtime::Astro;
    }
    if has("remix vite:dev") || has("remix dev") {
        return Runtime::Remix;
    }
    if has("react-scripts") {
        return Runtime::CreateReactApp;
    }
    if has("vite") {
        return Runtime::Vite;
    }
    if has("manage.py") && has("runserver") {
        return Runtime::Django;
    }
    if has("uvicorn") {
        return Runtime::Uvicorn;
    }
    if has("flask") {
        return Runtime::Flask;
    }
    if has("rails") {
        return Runtime::Rails;
    }
    if has("artisan") && has("serve") {
        return Runtime::Laravel;
    }

    // A package script hides what it runs, so the manifest is the fallback:
    // `npm run dev` says nothing, but the project's own dependencies do.
    if has("npm ") || has("pnpm ") || has("yarn ") || has("bun ") {
        return runtime_from_manifest(root);
    }
    Runtime::Unknown
}

/// The runtime named by the project's `package.json`, for a command that only
/// says `npm run dev`. A substring scan, ordered so the more specific
/// framework wins over the library it is built on.
fn runtime_from_manifest(root: &Path) -> Runtime {
    let Ok(text) = std::fs::read_to_string(root.join("package.json")) else {
        return Runtime::Unknown;
    };
    let lower = text.to_lowercase();
    for (needle, runtime) in [
        ("\"next\"", Runtime::Next),
        ("storybook", Runtime::Storybook),
        ("@angular/core", Runtime::Angular),
        ("\"nuxt\"", Runtime::Nuxt),
        ("\"astro\"", Runtime::Astro),
        ("@remix-run", Runtime::Remix),
        ("react-scripts", Runtime::CreateReactApp),
        ("\"vite\"", Runtime::Vite),
    ] {
        if lower.contains(needle) {
            return runtime;
        }
    }
    Runtime::Unknown
}

/// The default port a runtime serves on, for pre-filling a new project's app
/// URL so the field is never blank on a stack whose answer is known.
pub fn default_port(runtime: Runtime) -> Option<u16> {
    match runtime {
        Runtime::Next | Runtime::CreateReactApp | Runtime::Remix => Some(3000),
        Runtime::Vite => Some(5173),
        Runtime::Angular => Some(4200),
        Runtime::Nuxt => Some(3000),
        Runtime::Astro => Some(4321),
        Runtime::Storybook => Some(6006),
        Runtime::Django | Runtime::Uvicorn => Some(8000),
        Runtime::Flask => Some(5000),
        Runtime::Rails => Some(3000),
        Runtime::Laravel => Some(8000),
        Runtime::Unknown => None,
    }
}

/// The command to run, with the port forced onto it.
///
/// Returns the command unchanged when the runtime has no flag, when it already
/// carries the wanted port, or when nothing can be appended safely. The
/// environment is the caller's other half of the job.
pub fn command_with_port(command: &str, runtime: Runtime, port: u16) -> String {
    // Django's port is a positional argument, so a flag would be rejected.
    if runtime == Runtime::Django {
        return if command.contains(&port.to_string()) {
            command.to_owned()
        } else {
            format!("{command} 0.0.0.0:{port}")
        };
    }

    let Some(PortFlag { flag, separate }) = runtime.port_flag() else {
        return command.to_owned();
    };

    let argument = if separate {
        format!("{flag} {port}")
    } else {
        format!("{flag}={port}")
    };

    // A package-manager script needs `--` before its own arguments, or the
    // manager consumes them instead of forwarding them.
    let via_script = ["npm ", "pnpm ", "yarn ", "bun "]
        .iter()
        .any(|prefix| command.trim_start().starts_with(prefix));
    if via_script && !command.contains(" -- ") {
        format!("{command} -- {argument}")
    } else {
        format!("{command} {argument}")
    }
}

/// The environment entries that tell this runtime its port, skipping any name
/// the user has already set for themselves.
pub fn port_env_entries(
    runtime: Runtime,
    port: u16,
    existing: &[(String, String)],
) -> Vec<(String, String)> {
    let value = port.to_string();
    runtime
        .port_env()
        .iter()
        .filter(|name| !existing.iter().any(|(key, _)| key == *name))
        .map(|name| ((*name).to_owned(), value.clone()))
        .collect()
}

/// Force a project's configured port onto its start command.
///
/// Returns the command to run, or `None` when the app URL names no port and
/// the command should stand exactly as saved. `env` gains whatever variables
/// this runtime reads, leaving any the user set for themselves alone.
///
/// One copy, shared by every path that launches a start command, so the
/// preview's button and the run pipeline cannot disagree about the port.
/// Keep a dev server from opening a browser of its own.
///
/// A project can ask its dev server to open a browser on startup — Vite's
/// `server.open`, Create React App's default, `next dev --open`. That is right
/// for someone running the command in a terminal and wrong here: this app has
/// a preview pane, and the user pressed a button in it. Being thrown into a
/// browser instead reads as the app doing something it was not asked to.
///
/// `BROWSER=none` is the convention every one of those tools honours, and it
/// suppresses only the automatic open — the user's own "Open in browser"
/// button goes through the OS opener and is unaffected.
///
/// A value already set in the project's own environment is left alone: someone
/// who set `BROWSER` deliberately meant it.
pub fn suppress_auto_open(env: &mut Vec<(String, String)>) {
    if env.iter().any(|(key, _)| key == "BROWSER") {
        return;
    }
    env.push(("BROWSER".to_owned(), "none".to_owned()));
}

pub fn apply_to_command(
    app_url: Option<&str>,
    root: &Path,
    command: &str,
    env: &mut Vec<(String, String)>,
) -> Option<String> {
    let port = url_port(app_url?.trim())?;
    let runtime = runtime_of(command, root);
    let added = port_env_entries(runtime, port, env);
    env.extend(added);
    Some(command_with_port(command, runtime, port))
}

#[cfg(test)]
mod tests {

    /// A dev server told to open a browser would throw the user out of the
    /// preview they just pressed a button in. Verified against a real Vite
    /// project: it honours `server.open` in config but respects this.
    #[test]
    fn a_dev_server_is_told_not_to_open_a_browser() {
        let mut env = Vec::new();
        suppress_auto_open(&mut env);
        assert_eq!(env, vec![("BROWSER".to_owned(), "none".to_owned())]);
    }

    /// Someone who set `BROWSER` in the project's own environment meant it.
    #[test]
    fn a_browser_the_user_configured_is_left_alone() {
        let mut env = vec![("BROWSER".to_owned(), "firefox".to_owned())];
        suppress_auto_open(&mut env);
        assert_eq!(env, vec![("BROWSER".to_owned(), "firefox".to_owned())]);
    }
    use super::*;

    fn root() -> std::path::PathBuf {
        std::env::temp_dir()
    }

    #[test]
    fn a_url_without_a_port_names_no_port() {
        // `listen_address` would answer 80 here, which would serve on 80.
        assert_eq!(url_port("http://localhost"), None);
        assert_eq!(url_port("https://example.test/"), None);
    }

    #[test]
    fn a_url_with_a_port_names_it() {
        assert_eq!(url_port("http://localhost:4100"), Some(4100));
        assert_eq!(url_port("http://localhost:5173/"), Some(5173));
        assert_eq!(url_port("http://127.0.0.1:8000/app?x=1"), Some(8000));
    }

    #[test]
    fn an_ipv6_literal_does_not_confuse_the_port() {
        assert_eq!(url_port("http://[::1]:4321"), Some(4321));
        assert_eq!(url_port("http://[::1]/"), None);
    }

    #[test]
    fn a_nonsense_port_names_none() {
        assert_eq!(url_port("http://localhost:abc"), None);
        assert_eq!(url_port("http://localhost:0"), None);
        assert_eq!(url_port("http://localhost:99999"), None);
        assert_eq!(url_port("not a url"), None);
    }

    /// The recorded failure: `npm run dev` hid `next dev -p 3000`, so the app
    /// URL said 4500 and the server served 3000. The appended flag is what
    /// overrides a port baked into the script.
    #[test]
    fn a_package_script_gets_its_port_after_a_separator() {
        let out = command_with_port("npm run dev", Runtime::Next, 4100);
        assert_eq!(out, "npm run dev -- -p 4100");
    }

    #[test]
    fn a_direct_command_needs_no_separator() {
        assert_eq!(
            command_with_port("next dev", Runtime::Next, 4100),
            "next dev -p 4100"
        );
        assert_eq!(
            command_with_port("vite", Runtime::Vite, 5000),
            "vite --port 5000"
        );
    }

    #[test]
    fn django_takes_a_positional_address() {
        let out = command_with_port("python manage.py runserver", Runtime::Django, 8080);
        assert_eq!(out, "python manage.py runserver 0.0.0.0:8080");
    }

    #[test]
    fn a_runtime_with_no_flag_is_left_alone() {
        // Create React App reads PORT and has no flag to append.
        let out = command_with_port("npm start", Runtime::CreateReactApp, 4100);
        assert_eq!(out, "npm start", "the environment carries it instead");
        assert!(Runtime::CreateReactApp.port_env().contains(&"PORT"));
    }

    #[test]
    fn the_command_names_the_runtime_when_it_can() {
        let r = root();
        assert_eq!(runtime_of("next dev -p 3000", &r), Runtime::Next);
        assert_eq!(runtime_of("ng serve", &r), Runtime::Angular);
        assert_eq!(runtime_of("vite --host", &r), Runtime::Vite);
        assert_eq!(runtime_of("astro dev", &r), Runtime::Astro);
        assert_eq!(runtime_of("php artisan serve", &r), Runtime::Laravel);
        assert_eq!(
            runtime_of("python manage.py runserver", &r),
            Runtime::Django
        );
        assert_eq!(runtime_of("bin/rails server", &r), Runtime::Rails);
        assert_eq!(
            runtime_of("react-scripts start", &r),
            Runtime::CreateReactApp
        );
    }

    #[test]
    fn next_is_recognised_before_react() {
        // A Next project depends on React too; the more specific answer wins.
        let dir = std::env::temp_dir().join("devassist-port-next");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("package.json"),
            r#"{"dependencies":{"next":"14","react":"18"}}"#,
        )
        .unwrap();
        assert_eq!(runtime_of("npm run dev", &dir), Runtime::Next);
        assert_eq!(default_port(Runtime::Next), Some(3000));
    }

    #[test]
    fn a_vite_manifest_is_recognised_behind_a_script() {
        let dir = std::env::temp_dir().join("devassist-port-vite");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("package.json"),
            r#"{"devDependencies":{"vite":"5","react":"18"}}"#,
        )
        .unwrap();
        assert_eq!(runtime_of("npm run dev", &dir), Runtime::Vite);
        assert_eq!(default_port(Runtime::Vite), Some(5173));
    }

    #[test]
    fn an_unknown_stack_still_gets_the_environment() {
        let out = command_with_port("./serve.sh", Runtime::Unknown, 9000);
        assert_eq!(out, "./serve.sh", "nothing is appended blindly");
        let env = port_env_entries(Runtime::Unknown, 9000, &[]);
        assert_eq!(env, vec![("PORT".to_owned(), "9000".to_owned())]);
    }

    #[test]
    fn a_port_the_user_set_in_the_environment_is_left_alone() {
        let existing = vec![("PORT".to_owned(), "7000".to_owned())];
        let env = port_env_entries(Runtime::Next, 4100, &existing);
        assert!(env.is_empty(), "their own value stands: {env:?}");
    }

    #[test]
    fn nuxt_gets_every_name_it_reads() {
        let env = port_env_entries(Runtime::Nuxt, 4100, &[]);
        let names: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
        assert!(names.contains(&"NUXT_PORT"), "{names:?}");
        assert!(names.contains(&"PORT"), "{names:?}");
    }
}
