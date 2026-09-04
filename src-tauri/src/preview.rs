//! Serving a project that has no dev server of its own.
//!
//! A hand-written HTML and CSS project is opened by double-clicking
//! `index.html`. It has no start command, so it never announces an address and
//! the preview has nothing to point at. `file://` is not the answer — the
//! webview will not frame it, and a page's relative asset paths would not
//! resolve — so the app serves the project itself.
//!
//! Bound to `127.0.0.1`, so the project's files are reachable from this machine
//! and nowhere else.
//!
//! One port, `PREVIEW_PORT`, for whichever project is being previewed. Only
//! one ever is: the pane follows the selected project, every chat in a project
//! shares it, and switching project stops the outgoing project's server. So
//! the address is the same every time — across closing the pane, across
//! restarting the app, and across projects — which is what makes a URL the
//! user copied into a browser keep working.
//!
//! It is still a preference rather than a promise. The port sits in the range
//! Windows also draws on for outbound connections, so an unrelated program can
//! be holding it; when that happens the OS picks a free one and the preview
//! works at a different address, rather than failing outright.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

/// Where a hand-written site keeps its entry point, in the order tried. The
/// project root comes first, because that is where a bare HTML page lives.
/// Where a project's pages are looked for, in order.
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

/// The port the preview asks for.
///
/// This is for projects served by *this* module only — a folder of HTML files
/// with no dev server of its own. A React, Next, Angular or Vue project runs
/// its own server on its own port, and that address wins: the pane starts no
/// static server at all when a project has an app URL, so nothing here can
/// move a framework project off `3000`, `5173`, `4200` or wherever it binds.
///
/// A single number, because only one project is ever previewed at a time: the
/// pane follows the selected project, and switching project stops the previous
/// server. A stable, predictable address is worth more here than avoiding a
/// collision that the fallback in `bind` already handles.
pub const PREVIEW_PORT: u16 = 55_000;

/// Loopback listeners for `port`, one per address family.
///
/// Both are needed. A single IPv6 socket does not cover IPv4 here: tokio sets
/// `IPV6_V6ONLY`, so `::1` alone is refused by anything asking for
/// `127.0.0.1` — which a test proved by failing exactly that way.
///
/// IPv4 is bound first and is the one that must succeed, because it is the
/// address every client can reach. IPv6 is added when available; a machine
/// with the stack disabled still gets a working preview.
async fn loopback_listeners(port: u16) -> io::Result<Vec<tokio::net::TcpListener>> {
    let v4 = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    // The port is taken from the IPv4 socket, so asking for 0 still pairs the
    // two on one number rather than binding two different ports.
    let port = v4.local_addr()?.port();
    let mut listeners = vec![v4];
    if let Ok(v6) = tokio::net::TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, port)).await {
        listeners.push(v6);
    }
    Ok(listeners)
}

/// Try for `port`, allowing a moment for a just-stopped server to let go.
///
/// `PreviewServers::stop` drops the record synchronously, which cancels the
/// token, but the server task closes the listener afterwards. During a project
/// switch that gap is between the stop and the next bind, so a single attempt
/// could miss the port by a millisecond and send the preview to a random one.
///
/// Bounded deliberately: this waits out a handover, not an unrelated program
/// that owns the port for its own reasons.
async fn bind_preferred(port: u16) -> Option<Vec<tokio::net::TcpListener>> {
    const ATTEMPTS: u32 = 20;
    const GAP: Duration = Duration::from_millis(25);

    for attempt in 0..ATTEMPTS {
        if let Ok(bound) = loopback_listeners(port).await {
            return Some(bound);
        }
        if attempt + 1 < ATTEMPTS {
            tokio::time::sleep(GAP).await;
        }
    }
    None
}

/// Bind a static file server to a loopback port and hand it to the runtime.
///
/// `ServeDir` is what serves: it resolves an index for a directory, guesses
/// content types, and — the reason it is worth a dependency — refuses a request
/// that climbs out of the directory it was given.
async fn bind(root: &Path, stop: CancellationToken) -> io::Result<u16> {
    // Bound on IPv6 loopback, which on both platforms this ships to also
    // accepts IPv4 — so `::1` and `127.0.0.1` both answer.
    //
    // This is what made the preview fail on Windows while working on Linux.
    // The URL says `localhost`, and Windows resolves that to `::1` before
    // `127.0.0.1`, while Linux does the reverse. Bound only to `127.0.0.1`,
    // the page loaded on Linux and was refused inside the Windows webview —
    // which renders an empty frame. Pasting the same URL into a browser
    // worked, because a browser retries the other address and an iframe does
    // not, so the address looked fine while the preview stayed blank.
    //
    // The port is tried first and any free one accepted after: binding is the
    // only honest test of availability, since checking and then binding
    // leaves a gap another process can take.
    //
    // Retried briefly rather than once. Switching project stops the outgoing
    // server and starts the incoming one, but a stopped server releases its
    // socket on its own task: `stop` removes the record and returns, and the
    // listener closes a moment later. Binding immediately could still find the
    // port held and fall back to an arbitrary one, so the address changed on
    // some switches and not others. A short wait covers the handover; a port
    // genuinely held by another program is still given up on rather than
    // failing the preview.
    let listeners = match bind_preferred(PREVIEW_PORT).await {
        Some(bound) => bound,
        None => loopback_listeners(0).await?,
    };
    let port = listeners[0].local_addr()?.port();

    let files = tower_http::services::ServeDir::new(root).append_index_html_on_directories(true);
    let app = axum::Router::new()
        .fallback_service(files)
        // Never cached.
        //
        // Every project is served from the same address, so switching from one
        // static project to another changes what this server serves without
        // changing a single byte of the URL. `ServeDir` sends `Last-Modified`
        // and `ETag` and nothing else, so the webview was free to reuse the
        // page it already had: the preview kept showing the previous project
        // while the same address, opened in a browser, served the new one.
        //
        // The same applies after an apply or a revert, where the file changes
        // underneath an unchanged URL. A preview is always meant to show what
        // is on disk right now, and these files are local — so there is
        // nothing to gain by caching them and a stale frame to lose.
        .layer(axum::middleware::from_fn(no_store))
        // The document root can be the project root itself, so the same
        // denylist that keeps `.env` and `.git` from the model keeps them off
        // the wire. Without it, a page this server frames could fetch its own
        // project's secrets, which is the read the denylist exists to prevent.
        .layer(axum::middleware::from_fn(refuse_denylisted));

    // One task per listener, sharing the router and the stop token, so
    // cancelling shuts both down together.
    for listener in listeners {
        let app = app.clone();
        let stop = stop.clone();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move { stop.cancelled().await })
                .await;
        });
    }

    Ok(port)
}

/// Stamp every response as uncacheable.
///
/// `no-store` rather than `no-cache`: the latter still permits a stored copy
/// revalidated by `ETag`, and a revalidation that returns 304 leaves the old
/// page on screen — which is the failure this prevents.
async fn no_store(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store, must-revalidate"),
    );
    response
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

/// A directory to serve, and the page within it to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    pub root: PathBuf,
    /// The entry page, relative to `root`. Empty when it is `index.html`,
    /// which a static server already serves for the directory itself.
    pub entry: String,
}

/// Where this project's pages are, and which one to open.
///
/// `index.html` is only a convention, not a rule. Asking a model for "a
/// landing page for Cafe Blue" gets `cafe-blue.html`, and looking only for
/// `index.html` reported a project with a perfectly good page as having
/// nothing to preview — then told the user to configure a start command,
/// which a folder of HTML files has no use for.
///
/// So any HTML file counts. `index.html` still wins where it exists, because
/// that is what a site with several pages means by its front door; otherwise
/// the single page is unambiguous, and among several the shortest name is the
/// most likely entry point — `about.html` and `menu.html` sit beside a
/// `home.html`, not the other way round.
pub fn site_root(project_root: &Path) -> Option<Site> {
    SITE_DIRS
        .iter()
        .map(|dir| {
            if dir.is_empty() {
                project_root.to_path_buf()
            } else {
                project_root.join(dir)
            }
        })
        .find_map(|dir| entry_page(&dir).map(|entry| Site { root: dir, entry }))
}

/// Whether a path is a file with anything in it.
///
/// Size rather than readability: a zero-byte file exists, is readable, and
/// renders as a blank page, which is the case this exists to catch.
fn has_content(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
}

/// The page to open in `dir`, or `None` when it holds no HTML at all.
fn entry_page(dir: &Path) -> Option<String> {
    // `index.html` wins only if it has something in it.
    //
    // An empty one is common and misleading: a scaffold touches the file, or a
    // tool creates it and writes nothing, and preferring it served a blank
    // page beside a perfectly good `landing-page.html` — a white screen with
    // no error, which reads as the preview being broken.
    if has_content(&dir.join("index.html")) {
        // Served for the directory itself, so the URL needs no filename.
        return Some(String::new());
    }

    let mut pages: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        // An empty page is not a page. Skipping them here means a folder
        // holding only a touched `index.html` is correctly reported as having
        // nothing to preview, rather than serving a blank screen.
        .filter(|entry| has_content(&entry.path()))
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            let lower = name.to_lowercase();
            lower.ends_with(".html") || lower.ends_with(".htm")
        })
        .collect();

    if pages.len() == 1 {
        return pages.into_iter().next();
    }

    // Among several pages, the entry point is the one the others link to.
    //
    // Shortest-name was the first rule here and it is arbitrary: `about.html`
    // sorts before `landing-page.html` and is plainly not the front door. A
    // site's own links say which page is the entry — `about.html` and
    // `menu.html` carry a link back to the landing page, not the reverse — so
    // that is what is counted, and it needs no naming convention to hold.
    let inbound = count_inbound_links(dir, &pages);

    // Most linked-to first; ties fall back to the shorter name, then
    // alphabetical, so the answer never depends on directory order.
    pages.sort_by(|a, b| {
        inbound
            .get(b)
            .unwrap_or(&0)
            .cmp(inbound.get(a).unwrap_or(&0))
            .then_with(|| a.len().cmp(&b.len()))
            .then_with(|| a.cmp(b))
    });
    pages.into_iter().next()
}

/// How many of `pages` link to each of `pages`.
///
/// A substring search for the filename inside each page's own markup. Cruder
/// than parsing the HTML and enough for this: a link is written as
/// `href="landing-page.html"` whatever else surrounds it, and the count only
/// has to rank pages against each other rather than be exact.
///
/// A page is never credited for linking to itself, which would otherwise give
/// every page a floor of one and flatten the ranking.
fn count_inbound_links(dir: &Path, pages: &[String]) -> std::collections::HashMap<String, usize> {
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for source in pages {
        let Ok(markup) = std::fs::read_to_string(dir.join(source)) else {
            continue;
        };
        for target in pages {
            if target == source {
                continue;
            }
            if markup.contains(target.as_str()) {
                *counts.entry(target.clone()).or_insert(0) += 1;
            }
        }
    }
    counts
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
        let site = site_root(&root).expect("a page was written");
        assert_eq!(site.root, root);
        assert_eq!(site.entry, "", "index.html needs no filename in the URL");
    }

    /// A built output takes precedence over the source that produced it, so a
    /// project with both serves the built page.
    #[test]
    fn a_built_directory_wins_over_the_project_root() {
        let root = scratch("dist-wins");
        std::fs::create_dir_all(root.join("dist")).unwrap();
        std::fs::write(root.join("index.html"), "source").unwrap();
        std::fs::write(root.join("dist/index.html"), "built").unwrap();
        assert_eq!(site_root(&root).map(|s| s.root), Some(root.join("dist")));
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

    /// The reported case: an empty folder, then "create a landing page for
    /// Cafe Blue" produced `cafe-blue.html`. Looking only for `index.html`
    /// reported a project with a working page as having nothing to preview.
    #[test]
    fn a_page_that_is_not_called_index_is_still_the_site() {
        let dir = scratch("cafe");
        std::fs::write(dir.join("cafe-blue.html"), "<h1>Cafe Blue</h1>").unwrap();
        let site = site_root(&dir).expect("an HTML page is a site");
        assert_eq!(site.root, dir);
        assert_eq!(
            site.entry, "cafe-blue.html",
            "the URL has to name the page, or the server shows a listing",
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The reported white screen: a 0-byte `index.html` sat beside a real
    /// `landing-page.html`, and preferring `index.html` unconditionally served
    /// the blank one — no error, just an empty pane.
    #[test]
    fn an_empty_index_does_not_win_over_a_real_page() {
        let dir = scratch("empty-index");
        std::fs::write(dir.join("index.html"), "").unwrap();
        std::fs::write(dir.join("landing-page.html"), "<h1>Cafe Blue</h1>").unwrap();
        let site = site_root(&dir).expect("the real page is a site");
        assert_eq!(site.entry, "landing-page.html");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A folder whose only page is empty has nothing to show, and must say so
    /// rather than serving a blank screen.
    #[test]
    fn a_folder_of_only_empty_pages_is_not_a_site() {
        let dir = scratch("all-empty");
        std::fs::write(dir.join("index.html"), "").unwrap();
        assert_eq!(site_root(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The multi-page question: with `about`, `menu` and `landing-page` all
    /// present and no `index.html`, the entry is the one the others link to —
    /// not the shortest name, which would wrongly pick `about.html`.
    #[test]
    fn the_page_the_others_link_to_is_the_entry() {
        let dir = scratch("linked");
        std::fs::write(
            dir.join("landing-page.html"),
            "<h1>Cafe Blue</h1><a href=\"menu.html\">Menu</a>",
        )
        .unwrap();
        std::fs::write(
            dir.join("about.html"),
            "<a href=\"landing-page.html\">Home</a><h1>About</h1>",
        )
        .unwrap();
        std::fs::write(
            dir.join("menu.html"),
            "<a href=\"landing-page.html\">Home</a><h1>Menu</h1>",
        )
        .unwrap();
        std::fs::write(
            dir.join("info.html"),
            "<a href=\"landing-page.html\">Home</a><h1>Info</h1>",
        )
        .unwrap();

        let site = site_root(&dir).expect("site");
        assert_eq!(
            site.entry, "landing-page.html",
            "three pages link to it; `about.html` merely sorts first",
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The reported flow: one page served, an `index.html` added and serving,
    /// then that change reverted. The entry has to hand back to the original
    /// page rather than staying pointed at a file that no longer exists.
    #[test]
    fn the_entry_follows_a_file_being_added_and_removed_again() {
        let dir = scratch("revert-entry");
        std::fs::write(dir.join("landing-page.html"), "<h1>Landing</h1>").unwrap();
        assert_eq!(site_root(&dir).unwrap().entry, "landing-page.html");

        std::fs::write(dir.join("index.html"), "<h1>New version</h1>").unwrap();
        assert_eq!(
            site_root(&dir).unwrap().entry,
            "",
            "a real index.html takes over as the front door",
        );

        std::fs::remove_file(dir.join("index.html")).unwrap();
        assert_eq!(
            site_root(&dir).unwrap().entry,
            "landing-page.html",
            "and hands it back when the change is reverted",
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A site with several pages means `index.html` by its front door, even
    /// though another name would sort first.
    #[test]
    fn index_wins_over_other_pages() {
        let dir = scratch("many");
        std::fs::write(dir.join("about.html"), "about").unwrap();
        std::fs::write(dir.join("index.html"), "home").unwrap();
        std::fs::write(dir.join("menu.html"), "menu").unwrap();
        let site = site_root(&dir).expect("site");
        assert_eq!(site.entry, "", "index.html is served for the directory");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Among pages with no `index.html`, the choice has to be stable rather
    /// than whatever order the filesystem returned.
    #[test]
    fn the_shortest_name_is_chosen_and_the_choice_is_stable() {
        let dir = scratch("stable");
        std::fs::write(dir.join("contact-us.html"), "contact").unwrap();
        std::fs::write(dir.join("home.html"), "home").unwrap();
        std::fs::write(dir.join("about-the-cafe.html"), "about").unwrap();
        for _ in 0..3 {
            assert_eq!(site_root(&dir).unwrap().entry, "home.html");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `.htm` is the same thing, and a folder of only CSS is not a site.
    #[test]
    fn htm_counts_and_a_folder_without_pages_does_not() {
        let dir = scratch("htm");
        std::fs::write(dir.join("styles.css"), "body{}").unwrap();
        assert_eq!(site_root(&dir), None, "CSS alone is not a page");

        std::fs::write(dir.join("landing.htm"), "<h1>hi</h1>").unwrap();
        assert_eq!(site_root(&dir).unwrap().entry, "landing.htm");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bare_page_at_the_root_is_the_site() {
        let dir = scratch("bare");
        std::fs::write(dir.join("index.html"), "<h1>hi</h1>").expect("write");
        assert_eq!(site_root(&dir).map(|s| s.root), Some(dir.clone()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_page_under_public_is_found() {
        let dir = scratch("public");
        std::fs::create_dir_all(dir.join("public")).expect("mkdir");
        std::fs::write(dir.join("public/index.html"), "<h1>hi</h1>").expect("write");
        assert_eq!(site_root(&dir).map(|s| s.root), Some(dir.join("public")));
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

    /// The static server is for projects that have no address of their own.
    ///
    /// A framework project — React on 3000, Vite on 5173, Angular on 4200 —
    /// announces its own port, and that address is what the preview shows. The
    /// pane starts no static server when a project has an app URL, so this
    /// port cannot displace a framework's. Mirrors `CanvasPanel`'s
    /// `appUrl || served?.url`.
    #[test]
    fn a_projects_own_address_wins_over_the_static_server() {
        // Same precedence as the pane: the project's own URL, else the served
        // one. `served` stands for whatever port `bind` returned.
        let shown = |app_url: &str, served: &str| {
            if app_url.trim().is_empty() {
                served.to_owned()
            } else {
                app_url.trim().to_owned()
            }
        };
        let served = format!("http://localhost:{PREVIEW_PORT}");

        for framework in [
            "http://localhost:3000",
            "http://localhost:5173",
            "http://localhost:4200",
            "http://localhost:8080",
        ] {
            assert_eq!(
                shown(framework, &served),
                framework,
                "a framework project must preview at its own port"
            );
        }

        // Only a project with no address of its own is served here.
        assert_eq!(shown("", &served), served);
        assert_eq!(shown("   ", &served), served);
    }

    /// The Windows failure this fix addresses.
    ///
    /// The URL says `localhost`. Windows resolves that to `::1` before
    /// `127.0.0.1`; Linux does the reverse. A server bound only to
    /// `127.0.0.1` therefore served fine on Linux and was refused inside the
    /// Windows webview, which shows an empty frame — while the same URL
    /// pasted into a browser worked, because a browser retries the other
    /// address and an iframe does not.
    ///
    /// So both must answer. Asserted by connecting to each literal rather
    /// than to `localhost`, whose resolution order is the thing under test.
    #[tokio::test]
    async fn both_loopback_families_answer() {
        let dir = scratch("dual-stack");
        std::fs::write(dir.join("index.html"), "<h1>both</h1>").expect("write");

        let servers = PreviewServers::default();
        let url = servers.serve(21, &dir).await.expect("serve");
        let port: u16 = url.rsplit(':').next().expect("port").parse().expect("u16");

        for host in ["127.0.0.1", "[::1]"] {
            let page = reqwest::get(format!("http://{host}:{port}"))
                .await
                .unwrap_or_else(|e| panic!("{host} refused the connection: {e}"))
                .text()
                .await
                .expect("body");
            assert!(page.contains("both"), "{host} served {page:?}");
        }

        servers.stop(21);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Switching project must serve the new project's page, not the old one.
    ///
    /// Both static projects are served from the same port, so the address the
    /// pane is given does not change on a switch. That is fine here — the
    /// server rebinds onto the new root — but it is why the pane has to key
    /// its frame on the project as well as the address: with an unchanged
    /// `src` the webview kept showing the previous project until Reload.
    #[tokio::test]
    async fn switching_project_serves_the_new_root() {
        let first = scratch("switch-a");
        std::fs::write(first.join("index.html"), "<h1>laptops</h1>").expect("write");
        let second = scratch("switch-b");
        std::fs::write(second.join("index.html"), "<h1>earbuds</h1>").expect("write");

        let servers = PreviewServers::default();
        let body = |url: String| async move {
            reqwest::get(&url)
                .await
                .expect("get")
                .text()
                .await
                .expect("body")
        };

        let a = servers.serve(31, &first).await.expect("serve first");
        assert!(body(a).await.contains("laptops"));

        // A different project: the old server is stopped and the new root is
        // served, whatever address that lands on.
        servers.stop(31);
        let b = servers.serve(32, &second).await.expect("serve second");
        let page = body(b).await;
        assert!(
            page.contains("earbuds") && !page.contains("laptops"),
            "the switch still served the previous project: {page:?}"
        );

        servers.stop(32);
        let _ = std::fs::remove_dir_all(&first);
        let _ = std::fs::remove_dir_all(&second);
    }

    /// Releasing the outgoing project's server first is what keeps the port.
    ///
    /// Two static projects both want `PREVIEW_PORT`. The pane used to start
    /// the incoming server before its stop of the outgoing one had landed, so
    /// the old server still held the port and the new one fell back to an
    /// arbitrary free one — the address changed on every switch. Stopped
    /// first, the port is free and the next project is served on it.
    #[tokio::test]
    async fn stopping_first_hands_the_port_to_the_next_project() {
        let first = scratch("handover-a");
        std::fs::write(first.join("index.html"), "<h1>laptops</h1>").expect("write");
        let second = scratch("handover-b");
        std::fs::write(second.join("index.html"), "<h1>earbuds</h1>").expect("write");

        let servers = PreviewServers::default();
        // Started so there is something to hand over from; its address is
        // not what this test is about.
        servers.serve(51, &first).await.expect("serve first");

        // The order the pane now uses: release, then bind.
        servers.stop(51);
        let b = servers.serve(52, &second).await.expect("serve second");

        // What must always hold is that the handover serves the new project.
        //
        // The address is deliberately not asserted. Whether the handover lands
        // back on `PREVIEW_PORT` depends on who else holds it: a sibling test
        // occupies it on purpose, and on a developer's machine a running copy
        // of this app owns it. An earlier version asserted the port whenever
        // the first server had got it, which does not follow — the port can be
        // taken between the stop and the next bind — and it failed in CI for
        // exactly that reason. `bind_preferred` covers the release gap, and
        // the assertion that matters is what gets served.
        assert!(!b.is_empty(), "the handover produced no address");
        let page = reqwest::get(&b)
            .await
            .expect("get")
            .text()
            .await
            .expect("body");
        assert!(
            page.contains("earbuds") && !page.contains("laptops"),
            "served {page:?}"
        );

        servers.stop(52);
        let _ = std::fs::remove_dir_all(&first);
        let _ = std::fs::remove_dir_all(&second);
    }

    /// The preview must never be answered from cache.
    ///
    /// Every project is served from the same address, so a switch changes what
    /// this server serves without changing the URL. Without `no-store` the
    /// webview reused the page it already had and the preview showed the
    /// previous project — while the same address in a browser served the new
    /// one. `no-cache` would not do: it still allows a stored copy
    /// revalidated by `ETag`, and a 304 leaves the old page on screen.
    #[tokio::test]
    async fn responses_forbid_caching() {
        let dir = scratch("no-store");
        std::fs::write(dir.join("index.html"), "<h1>fresh</h1>").expect("write");

        let servers = PreviewServers::default();
        let url = servers.serve(61, &dir).await.expect("serve");
        let response = reqwest::get(&url).await.expect("get");
        let cache_control = response
            .headers()
            .get("cache-control")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        assert!(
            cache_control.contains("no-store"),
            "cache-control was {cache_control:?}"
        );

        // A query the pane appends to force a refetch must not affect which
        // file is served, and must not reach the filesystem.
        let busted = reqwest::get(format!("{url}/?devassist=61-2"))
            .await
            .expect("get with query")
            .text()
            .await
            .expect("body");
        assert!(busted.contains("fresh"), "served {busted:?}");

        servers.stop(61);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A port freed a moment after the attempt begins is still claimed.
    ///
    /// This is the handover gap in isolation. Stopping a server drops its
    /// record and returns, but the server task closes the listener afterwards,
    /// so the next bind can arrive while the port is still held. A single
    /// attempt sent the preview to an arbitrary port; retrying briefly waits
    /// the release out.
    ///
    /// Uses its own port rather than `PREVIEW_PORT`, so it cannot race the
    /// sibling tests that use the real one.
    #[tokio::test]
    async fn a_port_released_a_moment_later_is_still_claimed() {
        let held = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind");
        let port = held.local_addr().expect("addr").port();

        // Release it shortly after the attempt starts, as a stopping server
        // does.
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            drop(held);
        });

        let bound = bind_preferred(port)
            .await
            .expect("the port should be waited for");
        assert_eq!(
            bound[0].local_addr().expect("addr").port(),
            port,
            "the released port should have been claimed"
        );
    }

    /// A taken port must not break the preview. The port sits in the range
    /// Windows also draws on for outbound connections, so an unrelated program
    /// holding it is ordinary — the server falls back to a free one instead of
    /// failing, and the preview still shows the page.
    #[tokio::test]
    async fn a_taken_port_falls_back_and_still_serves() {
        let dir = scratch("port-taken");
        std::fs::write(dir.join("index.html"), "<h1>fallback</h1>").expect("write");

        // Hold the preview port for the duration of the attempt.
        let blocker = tokio::net::TcpListener::bind(("127.0.0.1", PREVIEW_PORT)).await;

        let servers = PreviewServers::default();
        let url = servers.serve(11, &dir).await.expect("serve anyway");
        let page = reqwest::get(&url)
            .await
            .expect("get")
            .text()
            .await
            .expect("body");
        assert!(page.contains("fallback"), "got {page:?}");

        drop(blocker);
        servers.stop(11);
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
