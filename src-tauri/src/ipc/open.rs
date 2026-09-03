//! Handing a URL or a path to the OS shell.
//!
//! Section 22: "Never open a URL whose scheme is not `http` or `https`." The
//! check is here rather than in the UI, and the opener plugin is invoked from
//! Rust, so the webview keeps the minimum capability set and cannot reach the
//! shell with a string of its own. Paths (Phase 5 W6) are accepted only under
//! DevAssist's own data directory or a registered project root.

use std::path::Path;

use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use super::error::IpcError;
use crate::logging;
use crate::platform;
use crate::store::logs::Level;
use crate::store::projects;
use crate::store::Db;

/// Open the running application in the user's default browser.
///
/// Wired to the Open App button, which only becomes enabled after a successful
/// run (Phase 5).
#[tauri::command]
pub fn open_app_url(app: AppHandle, db: State<'_, Db>, url: String) -> Result<(), IpcError> {
    let url = url.trim();
    if !is_http_url(url) {
        return Err(IpcError::InvalidInput(
            "Only http:// and https:// addresses can be opened.".into(),
        ));
    }

    app.opener().open_url(url, None::<&str>)?;

    let details = serde_json::json!({ "url": url }).to_string();
    logging::audit(
        &db,
        Level::Info,
        "app",
        "opened an address in the default browser",
        Some(&details),
    );
    Ok(())
}

/// Whether anything is listening at the project's app URL.
///
/// A TCP connect, not a request. The canvas needs to know whether a server is
/// up, and asking a dev server for a page is a poor way to find out: `next dev`
/// compiles the route on the first request, which routinely outlasts any
/// timeout short enough to keep the pane responsive — so a GET reports a
/// healthy server as down. A connect answers in milliseconds and makes the
/// server do no work at all.
///
/// It cannot be learned from the iframe either: a cross-origin frame reports
/// `load` even for a 404 and its location cannot be read.
///
/// `localhost` resolves to both `::1` and `127.0.0.1`, and every resolved
/// address is tried in turn, so a server bound to only one of the two is still
/// found.
///
/// Deliberately unlogged: the canvas checks this while it is open, and section
/// 18 keeps the activity log meaningful.
#[tauri::command]
pub async fn check_app_url(url: String) -> Result<bool, IpcError> {
    let url = url.trim().to_owned();
    if !is_http_url(&url) {
        return Err(IpcError::InvalidInput(
            "Only http:// and https:// addresses can be checked.".into(),
        ));
    }
    let Some(address) = listen_address(&url) else {
        return Err(IpcError::InvalidInput(
            "That address names no host to connect to.".into(),
        ));
    };
    let probe = tokio::net::TcpStream::connect(address);
    Ok(
        tokio::time::timeout(std::time::Duration::from_secs(2), probe)
            .await
            .is_ok_and(|attempt| attempt.is_ok()),
    )
}

/// Whether the server at this address lets the preview frame its pages.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Framing {
    pub allowed: bool,
    /// The header that refused, so the pane can say why rather than showing an
    /// empty rectangle.
    pub refused_by: Option<String>,
}

/// Ask the server whether it may be framed, by reading the two headers that
/// say otherwise.
///
/// Without this the pane mounts an iframe, the engine refuses to render it, and
/// the user sees a blank rectangle with no explanation — the default outcome
/// for any project that sets security headers, which is most production-shaped
/// Next.js ones.
///
/// Any `frame-ancestors` that is not `*` counts as a refusal. The preview is
/// framed by the app's own webview origin, which no project's allow-list will
/// ever name, so an origin list refuses us just as `'none'` does.
///
/// Inconclusive means allowed. This runs once when the pane opens, and a dev
/// server slow enough to time out here is not one to keep a working preview
/// from — the frame will show whatever it shows.
#[tauri::command]
pub async fn check_app_framing(url: String) -> Result<Framing, IpcError> {
    let url = url.trim().to_owned();
    if !is_http_url(&url) {
        return Err(IpcError::InvalidInput(
            "Only http:// and https:// addresses can be checked.".into(),
        ));
    }
    let allowed = Framing {
        allowed: true,
        refused_by: None,
    };
    let Ok(client) = reqwest::Client::builder()
        // Long enough for a dev server compiling the route on its first
        // request, which is what the liveness check deliberately avoids.
        .timeout(std::time::Duration::from_secs(10))
        .build()
    else {
        return Ok(allowed);
    };
    // The body is never read: dropping the response leaves it undownloaded.
    let Ok(response) = client.get(&url).send().await else {
        return Ok(allowed);
    };
    Ok(refusal(|name| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
    }))
}

/// Read a refusal out of the two headers that can carry one.
fn refusal<'a>(header: impl Fn(&str) -> Option<&'a str>) -> Framing {
    if let Some(value) = header("x-frame-options") {
        // Every defined value refuses a cross-origin framer. `SAMEORIGIN` does
        // too: the preview's origin is the app's webview, not the server's.
        if !value.trim().is_empty() {
            return Framing {
                allowed: false,
                refused_by: Some("X-Frame-Options".into()),
            };
        }
    }
    if let Some(policy) = header("content-security-policy") {
        for directive in policy.split(';') {
            let mut parts = directive.split_whitespace();
            let Some(name) = parts.next() else {
                continue;
            };
            if !name.eq_ignore_ascii_case("frame-ancestors") {
                continue;
            }
            if parts.any(|value| value == "*") {
                continue;
            }
            return Framing {
                allowed: false,
                refused_by: Some("Content-Security-Policy: frame-ancestors".into()),
            };
        }
    }
    Framing {
        allowed: true,
        refused_by: None,
    }
}

/// The `host:port` to connect to for an http(s) URL, with the scheme's default
/// port when the URL gives none.
///
/// An IPv6 literal keeps its brackets, which is the form the resolver wants,
/// and its colons are not mistaken for a port separator. Userinfo is dropped:
/// it addresses no host.
pub(crate) fn listen_address(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = rest[..end].rsplit('@').next()?;
    if authority.is_empty() {
        return None;
    }
    let default = if scheme.eq_ignore_ascii_case("https") {
        443
    } else {
        80
    };

    // A port follows the last colon — but only one outside an IPv6 literal.
    let split = if authority.starts_with('[') {
        let close = authority.find(']')?;
        Some((&authority[..=close], &authority[close + 1..]))
    } else {
        authority
            .rfind(':')
            .map(|at| (&authority[..at], &authority[at..]))
    };

    let (host, tail) = split.unwrap_or((authority, ""));
    if host.is_empty() {
        return None;
    }
    match tail.strip_prefix(':').filter(|port| !port.is_empty()) {
        Some(port) => {
            let port: u16 = port.parse().ok()?;
            (port > 0).then(|| format!("{host}:{port}"))
        }
        // A bracketed host with anything but a port after it is malformed.
        None if !tail.is_empty() => None,
        None => Some(format!("{host}:{default}")),
    }
}

/// Reveal a file DevAssist produced — a stage's full log under the runs
/// directory — or a file inside a registered project. Anything else is
/// refused (section 22).
#[tauri::command]
pub fn open_path(app: AppHandle, db: State<'_, Db>, path: String) -> Result<(), IpcError> {
    let requested = Path::new(path.trim());
    let canonical = requested
        .canonicalize()
        .map_err(|_| IpcError::PathRejected(format!("`{path}` does not exist")))?;

    let data_dir = platform::data_dir(&app)?
        .canonicalize()
        .map_err(|e| IpcError::PathRejected(e.to_string()))?;
    let mut allowed = canonical.starts_with(&data_dir);
    if !allowed {
        for project in db.with(projects::list)? {
            if let Ok(root) = Path::new(&project.root_path).canonicalize() {
                if canonical.starts_with(&root) {
                    allowed = true;
                    break;
                }
            }
        }
    }
    if !allowed {
        return Err(IpcError::PathRejected(
            "Only files under DevAssist's data directory or a registered project can be opened."
                .into(),
        ));
    }

    app.opener().reveal_item_in_dir(&canonical).or_else(|_| {
        app.opener()
            .open_path(canonical.display().to_string(), None::<&str>)
    })?;
    logging::audit(
        &db,
        Level::Info,
        "app",
        "revealed a file",
        Some(&serde_json::json!({ "path": canonical.display().to_string() }).to_string()),
    );
    Ok(())
}

/// Open the folder holding the rolling `tracing` log files (section 19).
#[tauri::command]
pub fn open_log_file(app: AppHandle, db: State<'_, Db>) -> Result<(), IpcError> {
    let logs_dir = platform::logs_dir(&app)?;
    app.opener()
        .open_path(logs_dir.display().to_string(), None::<&str>)?;
    logging::audit(&db, Level::Info, "app", "opened the log folder", None);
    Ok(())
}

/// Scheme test on the whole prefix, not a `starts_with` on the two literals.
/// `starts_with` would wave through `https:/@evil` and reject a perfectly
/// valid uppercase `HTTPS://`.
fn is_http_url(url: &str) -> bool {
    match url.split_once("://") {
        Some((scheme, rest)) => {
            !rest.is_empty() && matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{check_app_url, listen_address};

    fn address(url: &str) -> Option<String> {
        listen_address(url)
    }

    #[test]
    fn takes_the_port_the_url_gives() {
        assert_eq!(
            address("http://localhost:3000").as_deref(),
            Some("localhost:3000")
        );
        assert_eq!(
            address("http://localhost:5173/").as_deref(),
            Some("localhost:5173")
        );
    }

    #[test]
    fn fills_in_the_scheme_default_port() {
        assert_eq!(address("http://localhost").as_deref(), Some("localhost:80"));
        assert_eq!(
            address("https://example.test").as_deref(),
            Some("example.test:443")
        );
    }

    #[test]
    fn keeps_the_brackets_on_an_ipv6_literal() {
        // The resolver wants the bracketed form, and the address's own colons
        // must not be read as a port separator.
        assert_eq!(address("http://[::1]:4321").as_deref(), Some("[::1]:4321"));
        assert_eq!(address("http://[::1]/").as_deref(), Some("[::1]:80"));
    }

    #[test]
    fn stops_at_the_path_query_and_fragment() {
        assert_eq!(
            address("http://localhost:3000/dashboard?x=1#top").as_deref(),
            Some("localhost:3000")
        );
    }

    #[test]
    fn drops_userinfo() {
        assert_eq!(
            address("http://user:pw@localhost:8080").as_deref(),
            Some("localhost:8080")
        );
    }

    #[test]
    fn refuses_an_address_it_cannot_connect_to() {
        assert_eq!(address("http://localhost:abc"), None);
        assert_eq!(address("http://localhost:0"), None);
        assert_eq!(address("http://localhost:99999"), None);
        assert_eq!(address("http://"), None);
        assert_eq!(address("http://[::1]junk"), None);
        assert_eq!(address("localhost:3000"), None);
    }

    /// The whole point of the change from a GET to a connect: a listening
    /// server answers without being asked to serve a page.
    #[tokio::test]
    async fn a_listening_port_answers() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let up = check_app_url(format!("http://127.0.0.1:{port}/some/path")).await;
        assert_eq!(up.ok(), Some(true));
    }

    /// Port 1 is privileged and unused, so a connect to it is refused rather
    /// than answered. A port freed by this test would not do: the tests run in
    /// parallel and another can bind it in between.
    #[tokio::test]
    async fn a_closed_port_does_not() {
        let down = check_app_url("http://127.0.0.1:1".to_owned()).await;
        assert_eq!(down.ok(), Some(false));
    }

    #[tokio::test]
    async fn a_non_http_address_is_refused_rather_than_probed() {
        assert!(check_app_url("file:///etc/passwd".to_owned())
            .await
            .is_err());
    }

    fn framing(headers: &[(&str, &str)]) -> super::Framing {
        super::refusal(|name| {
            headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| *value)
        })
    }

    #[test]
    fn a_server_with_no_opinion_may_be_framed() {
        assert!(framing(&[]).allowed);
        assert!(framing(&[("content-security-policy", "default-src 'self'")]).allowed);
    }

    #[test]
    fn x_frame_options_refuses_however_it_is_spelt() {
        for value in [
            "DENY",
            "SAMEORIGIN",
            "sameorigin",
            "ALLOW-FROM https://x.test",
        ] {
            let result = framing(&[("x-frame-options", value)]);
            assert!(!result.allowed, "{value} should have refused");
            assert_eq!(result.refused_by.as_deref(), Some("X-Frame-Options"));
        }
    }

    #[test]
    fn frame_ancestors_refuses_unless_it_names_everyone() {
        for policy in [
            "frame-ancestors 'none'",
            "frame-ancestors 'self'",
            "default-src 'self'; frame-ancestors https://x.test",
            "frame-ancestors 'self';",
        ] {
            assert!(
                !framing(&[("content-security-policy", policy)]).allowed,
                "{policy}"
            );
        }
        assert!(framing(&[("content-security-policy", "frame-ancestors *")]).allowed);
    }

    /// A policy that never mentions framing says nothing about it.
    #[test]
    fn an_unrelated_directive_is_not_read_as_a_refusal() {
        let policy = "script-src 'self'; frame-src https://x.test; child-src 'none'";
        assert!(framing(&[("content-security-policy", policy)]).allowed);
    }
}
