//! Serving a project that has no dev server of its own.
//!
//! A hand-written HTML and CSS project is opened by double-clicking
//! `index.html`. It has no start command, so it never announces an address and
//! the preview has nothing to point at. `file://` is not the answer — the
//! webview will not frame it, and a page's relative asset paths would not
//! resolve — so the app serves the project itself.
//!
//! Bound to `127.0.0.1` on a port the operating system picks, so the project's
//! files are reachable from this machine and nowhere else, and only for as long
//! as a preview of that project is open.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tokio_util::sync::CancellationToken;

/// Where a hand-written site keeps its entry point, in the order tried. The
/// project root comes first, because that is where a bare HTML page lives.
/// Where a project's `index.html` is looked for, in order.
///
/// The project root is last, not first: a built or public directory holds only
/// what the project means to publish, while the root holds everything it has.
/// Preferring the narrower directory means the broad case is the fallback
/// rather than the default.
const SITE_DIRS: [&str; 5] = ["dist", "build", "public", "src", ""];

/// A directory this project is being served from, and the means to stop it.
struct Serving {
    url: String,
    root: PathBuf,
    stop: CancellationToken,
}

/// Dropping the record stops the server, so removing or replacing a map entry
/// is all it takes to shut one down.
impl Drop for Serving {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

/// The static servers running right now, one per project at most.
#[derive(Default)]
pub struct PreviewServers {
    serving: Mutex<HashMap<i64, Serving>>,
}

impl PreviewServers {
    /// Serve `root` for this project, returning the address to preview.
    ///
    /// Serving the same directory twice is a no-op that returns the running
    /// server's address, so reopening the pane does not churn ports. A project
    /// whose root has moved gets a new server and the old one stops.
    pub async fn serve(&self, project_id: i64, root: &Path) -> io::Result<String> {
        if let Some(url) = self.running(project_id, root) {
            return Ok(url);
        }

        let stop = CancellationToken::new();
        let port = bind(root, stop.clone()).await?;
        let url = format!("http://localhost:{port}");

        let mut serving = self.serving.lock().map_err(|_| poisoned())?;
        // Another call may have bound one while this was awaiting. Keep the
        // established server and let this one's token cancel it on drop.
        if let Some(existing) = serving.get(&project_id) {
            if existing.root == root {
                return Ok(existing.url.clone());
            }
        }
        serving.insert(
            project_id,
            Serving {
                url: url.clone(),
                root: root.to_path_buf(),
                stop,
            },
        );
        Ok(url)
    }

    /// Stop this project's server, if it has one.
    pub fn stop(&self, project_id: i64) {
        if let Ok(mut serving) = self.serving.lock() {
            serving.remove(&project_id);
        }
    }

    fn running(&self, project_id: i64, root: &Path) -> Option<String> {
        let serving = self.serving.lock().ok()?;
        let existing = serving.get(&project_id)?;
        (existing.root == root).then(|| existing.url.clone())
    }
}

fn poisoned() -> io::Error {
    io::Error::other("the preview server registry was poisoned")
}

/// Bind a static file server to a loopback port and hand it to the runtime.
///
/// `ServeDir` is what serves: it resolves an index for a directory, guesses
/// content types, and — the reason it is worth a dependency — refuses a request
/// that climbs out of the directory it was given.
async fn bind(root: &Path, stop: CancellationToken) -> io::Result<u16> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();

    let files = tower_http::services::ServeDir::new(root).append_index_html_on_directories(true);
    let app = axum::Router::new()
        .fallback_service(files)
        // The document root can be the project root itself, so the same
        // denylist that keeps `.env` and `.git` from the model keeps them off
        // the wire. Without it, a page this server frames could fetch its own
        // project's secrets, which is the read the denylist exists to prevent.
        .layer(axum::middleware::from_fn(refuse_denylisted));

    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move { stop.cancelled().await })
            .await;
    });

    Ok(port)
}

/// Refuse a request for a path the secret denylist covers.
///
/// Matched on the requested path rather than the resolved file, so a hit is
/// refused before `ServeDir` opens anything. A leading `/` is stripped because
/// the denylist speaks in project-relative paths, and a percent-encoded
/// request is decoded first so `%2e%2egit` cannot slip past — `ServeDir` is
/// what blocks traversal, this is only about which names may be served.
async fn refuse_denylisted(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let path = request.uri().path();
    let decoded = percent_decode(path);
    let relative = decoded.trim_start_matches('/');
    if crate::context::denylist::is_denylisted(relative)
        || relative
            .split('/')
            .any(|part| part.starts_with('.') && part != "." && part != "..")
    {
        return axum::response::Response::builder()
            .status(axum::http::StatusCode::NOT_FOUND)
            .body(axum::body::Body::empty())
            .unwrap_or_default();
    }
    next.run(request).await
}

/// Percent-decoding, enough for a path: only `%XX` hex escapes.
fn percent_decode(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
            if let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(byte);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The directory holding this project's `index.html`, or `None` when it has
/// none and there is nothing to serve.
pub fn site_root(project_root: &Path) -> Option<PathBuf> {
    SITE_DIRS
        .iter()
        .map(|dir| {
            if dir.is_empty() {
                project_root.to_path_buf()
            } else {
                project_root.join(dir)
            }
        })
        .find(|dir| dir.join("index.html").is_file())
}

#[cfg(test)]
mod tests {

    /// The case a hand-written project starts from: an empty folder, then one
    /// `index.html` written into its root. Nothing about it needs a build step
    /// or a start command, and the preview has to find it.
    #[test]
    fn an_index_written_into_an_empty_root_is_servable() {
        let root = scratch("bare-index");
        std::fs::create_dir_all(&root).unwrap();
        // Before the page exists there is nothing to serve, which is why the
        // answer has to be asked again after a change is applied.
        assert_eq!(site_root(&root), None);

        std::fs::write(root.join("index.html"), "<h1>hospital</h1>").unwrap();
        assert_eq!(site_root(&root).as_deref(), Some(root.as_path()));
    }

    /// A built output takes precedence over the source that produced it, so a
    /// project with both serves the built page.
    #[test]
    fn a_built_directory_wins_over_the_project_root() {
        let root = scratch("dist-wins");
        std::fs::create_dir_all(root.join("dist")).unwrap();
        std::fs::write(root.join("index.html"), "source").unwrap();
        std::fs::write(root.join("dist/index.html"), "built").unwrap();
        assert_eq!(
            site_root(&root).as_deref(),
            Some(root.join("dist").as_path())
        );
    }
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "devloop-preview-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn a_bare_page_at_the_root_is_the_site() {
        let dir = scratch("bare");
        std::fs::write(dir.join("index.html"), "<h1>hi</h1>").expect("write");
        assert_eq!(site_root(&dir).as_deref(), Some(dir.as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_page_under_public_is_found() {
        let dir = scratch("public");
        std::fs::create_dir_all(dir.join("public")).expect("mkdir");
        std::fs::write(dir.join("public/index.html"), "<h1>hi</h1>").expect("write");
        assert_eq!(site_root(&dir), Some(dir.join("public")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_project_with_no_page_has_no_site() {
        let dir = scratch("empty");
        std::fs::write(dir.join("notes.md"), "nothing to serve").expect("write");
        assert_eq!(site_root(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A directory, not a file, named `index.html` is not a page.
    #[test]
    fn a_directory_named_like_a_page_is_not_one() {
        let dir = scratch("dirname");
        std::fs::create_dir_all(dir.join("index.html")).expect("mkdir");
        assert_eq!(site_root(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn it_serves_the_page_and_stops_when_told() {
        let dir = scratch("serve");
        std::fs::write(dir.join("index.html"), "<h1>bare</h1>").expect("write");
        std::fs::write(dir.join("style.css"), "h1 { color: red }").expect("write");

        let servers = PreviewServers::default();
        let url = servers.serve(7, &dir).await.expect("serve");

        // The root resolves to the index, and a relative asset beside it is
        // reachable — the two things `file://` could not give a framed page.
        let page = reqwest::get(&url)
            .await
            .expect("get")
            .text()
            .await
            .expect("body");
        assert!(page.contains("bare"), "got {page:?}");
        let css = reqwest::get(format!("{url}/style.css"))
            .await
            .expect("get css");
        assert_eq!(css.status(), 200);

        // Asking again keeps the same server rather than binding a second.
        assert_eq!(servers.serve(7, &dir).await.expect("serve again"), url);

        servers.stop(7);
        // The port stops answering once the record is dropped.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(
            reqwest::get(&url).await.is_err(),
            "the server outlived its record"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The traversal `ServeDir` is trusted for: nothing outside the directory
    /// it was given is reachable, however the request is spelt.
    #[tokio::test]
    async fn it_refuses_to_climb_out_of_the_project() {
        let dir = scratch("escape");
        std::fs::write(dir.join("index.html"), "<h1>ok</h1>").expect("write");
        let secret = dir.join("secret.txt");
        std::fs::write(&secret, "not for the browser").expect("write");
        let site = dir.join("site");
        std::fs::create_dir_all(&site).expect("mkdir");
        std::fs::write(site.join("index.html"), "<h1>site</h1>").expect("write");

        let servers = PreviewServers::default();
        let url = servers.serve(9, &site).await.expect("serve");

        for attempt in ["/../secret.txt", "/..%2fsecret.txt", "/%2e%2e/secret.txt"] {
            let response = reqwest::get(format!("{url}{attempt}")).await.expect("get");
            assert_ne!(response.status(), 200, "{attempt} escaped the site root");
        }

        servers.stop(9);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
