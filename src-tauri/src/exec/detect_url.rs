//! Reading the dev server's own announcement of the address it bound to.
//!
//! The port a dev server ends up on is not knowable in advance. Next.js and
//! Vite both take the configured port only if it is free, and silently move to
//! the next one when it is not, so a hand-typed app URL goes stale the first
//! time two projects run at once. Every mainstream dev server prints the bound
//! address on startup, and the START stage already captures that output, so the
//! address is read from there rather than asked of the user.
//!
//! Formats this must handle, all seen in the wild:
//!
//! ```text
//!   - Local:        http://localhost:3000          (Next.js 14)
//!   ▲ Next.js 15.0.0
//!   - Local:        http://localhost:3000
//!   ➜  Local:   http://localhost:5173/             (Vite, ANSI-wrapped)
//!   Local:   http://127.0.0.1:4321/                (Astro)
//!   On Your Network:  http://192.168.1.5:3000      (CRA — must NOT win)
//!   Listening on http://0.0.0.0:8080               (generic)
//! ```

/// A loopback address a dev server reported for itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedUrl {
    pub url: String,
}

/// Strip ANSI escape sequences. Vite colours its banner, so the raw bytes
/// contain `\x1b[32m` around the arrow and `\x1b[1m` around the URL.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            out.push(ch);
            continue;
        }
        if chars.peek() == Some(&']') {
            // An operating system command — the terminal title, which npm and
            // several dev servers set. It runs to a BEL or a string terminator
            // and its payload is arbitrary text, so the rule below would stop
            // at the title's first letter and leave the rest in the line.
            while let Some(next) = chars.next() {
                if next == '\x07' {
                    break;
                }
                if next == '\x1b' {
                    if chars.peek() == Some(&'\\') {
                        chars.next();
                    }
                    break;
                }
            }
            continue;
        }
        // Everything else ends at a final byte in the ASCII letter range.
        for next in chars.by_ref() {
            if next.is_ascii_alphabetic() {
                break;
            }
        }
    }
    out
}

/// Whether a host is one this machine can actually open in the preview.
///
/// A LAN address is a real address but it is the *other* line servers print
/// ("On Your Network"), and preferring it would point the preview outside the
/// machine.
///
/// A literal the server printed is kept as the literal. Rewriting `127.0.0.1`
/// to `localhost` discarded the one thing the server had told us — which
/// address family it is listening on — and on Windows that loses the page:
/// `localhost` resolves to `::1` first there, so a server bound only to IPv4
/// was asked for on IPv6 and refused. The preview frames the address in an
/// iframe, which does not retry the other family the way a browser does, so
/// the result is a blank panel rather than a fallback. Linux resolves the
/// other way round and never showed it.
///
/// The wildcards are the exception: `0.0.0.0` and `[::]` mean "every
/// interface" and are not themselves connectable on Windows, so each becomes
/// the loopback literal of its own family.
fn normalise_host(host: &str) -> Option<&'static str> {
    match host {
        "localhost" => Some("localhost"),
        "127.0.0.1" | "0.0.0.0" => Some("127.0.0.1"),
        "[::1]" | "::1" | "[::]" => Some("[::1]"),
        _ => None,
    }
}

/// The path the server prints after its address, which is where it actually
/// serves. Vite's `base`, Next's `basePath` and Storybook's mount point all
/// appear here, and the root of such a project is a 404 — so dropping the path
/// would point the preview at nothing.
///
/// A bare `/` and a trailing one are dropped, so the ordinary case stays clean.
/// The query and fragment go too: they address a page within the app, not the
/// app.
fn base_path(tail: &str) -> &str {
    if !tail.starts_with('/') {
        return "";
    }
    let end = tail
        .find(|c: char| c == '?' || c == '#' || c.is_whitespace())
        .unwrap_or(tail.len());
    tail[..end].trim_end_matches('/')
}

/// Pull the first loopback `http(s)://host:port/base` out of one line.
fn url_in_line(line: &str) -> Option<DetectedUrl> {
    let mut search = line;
    while let Some(at) = search.find("http") {
        let rest = &search[at..];
        let after_scheme = if let Some(r) = rest.strip_prefix("https://") {
            Some(("https", r))
        } else {
            rest.strip_prefix("http://").map(|r| ("http", r))
        };

        let Some((scheme, authority)) = after_scheme else {
            // `http` without `://` — step past it and keep looking.
            search = &search[at + 4..];
            continue;
        };

        // The authority ends at the first character that cannot be in one.
        let end = authority
            .find(|c: char| c == '/' || c == '?' || c == '#' || c.is_whitespace())
            .unwrap_or(authority.len());
        let base = base_path(&authority[end..]);
        let authority = &authority[..end];

        // Split host from port on the LAST colon, so `[::1]:3000` survives.
        if let Some(colon) = authority.rfind(':') {
            let (host, port) = authority.split_at(colon);
            let port = &port[1..];
            if !port.is_empty()
                && port.chars().all(|c| c.is_ascii_digit())
                && port.parse::<u32>().is_ok_and(|p| p > 0 && p <= 65_535)
            {
                if let Some(host) = normalise_host(host) {
                    return Some(DetectedUrl {
                        url: format!("{scheme}://{host}:{port}{base}"),
                    });
                }
            }
        }

        search = &search[at + 4..];
    }
    None
}

/// How strongly one line vouches for the address it carries.
///
/// A line that names its address — `Local:`, `listening on`, `Ready on` — is
/// the server announcing where it bound. A bare URL in a log line is only
/// evidence, and is used when nothing better turns up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Confidence {
    Announced,
    Incidental,
}

/// Read one line: the loopback address it carries, and how strongly it means
/// it. `None` for a line that names a LAN address, or carries no local URL.
///
/// Both `detect` and `announcement` go through here so the two cannot drift on
/// what counts as an announcement.
fn read_line(line: &str) -> Option<(Confidence, DetectedUrl)> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let lower = line.to_lowercase();

    // These name an address on the LAN, not one to preview.
    if lower.contains("network")
        || lower.contains("external")
        || lower.contains("remote")
        || lower.contains("public")
    {
        return None;
    }

    let found = url_in_line(line)?;
    let confidence =
        if lower.contains("local") || lower.contains("listening") || lower.contains("ready") {
            Confidence::Announced
        } else {
            Confidence::Incidental
        };
    Some((confidence, found))
}

/// The address the dev server bound to, or `None` if it never said.
///
/// Lines are weighted rather than taken first-come: servers print several URLs
/// and the local one is not always first. A line naming a network or external
/// address is skipped outright so the preview never points off-machine.
pub fn detect(output: &str) -> Option<DetectedUrl> {
    let clean = strip_ansi(output);
    let mut fallback: Option<DetectedUrl> = None;

    for raw in clean.lines() {
        match read_line(raw) {
            // An explicit label is the server naming its own address, which
            // beats an incidental URL in a log line.
            Some((Confidence::Announced, found)) => return Some(found),
            Some((Confidence::Incidental, found)) => fallback = fallback.or(Some(found)),
            None => {}
        }
    }

    fallback
}

/// The address one line announces, for a caller reading output as it arrives.
///
/// `detect` needs the whole output in hand, and the START stage does not have
/// it: readiness is declared after a short grace period, and a server that
/// compiles before it announces — Create React App, `ng serve`, Next.js on a
/// cold start — has printed nothing by then. This is the streaming form, fed
/// one line at a time for as long as the server runs.
///
/// Only an announcement is reported. An incidental URL is not safe to act on
/// without hindsight, because a labelled line further down would have outranked
/// it and streaming cannot see one that has not arrived yet. Every announced
/// format prints its keyword and its URL on the same line, so a line is all
/// this needs.
pub fn announcement(line: &str) -> Option<DetectedUrl> {
    match read_line(&strip_ansi(line)) {
        Some((Confidence::Announced, found)) => Some(found),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url_of(text: &str) -> Option<String> {
        detect(text).map(|d| d.url)
    }

    #[test]
    fn reads_next_js_banner() {
        let out = "  ▲ Next.js 14.2.18\n  - Local:        http://localhost:3000\n\n ✓ Starting...";
        assert_eq!(url_of(out).as_deref(), Some("http://localhost:3000"));
    }

    #[test]
    fn reads_next_js_moved_port() {
        // The real reason this feature exists: 3000 was busy.
        let out = "  ▲ Next.js 14.2.18\n  - Local:        http://localhost:3001";
        assert_eq!(url_of(out).as_deref(), Some("http://localhost:3001"));
    }

    #[test]
    fn reads_vite_with_ansi_colour() {
        let out = "\n  \x1b[32mVITE v7.3.6\x1b[0m  ready in 373 ms\n\n  \x1b[32m➜\x1b[0m  \x1b[1mLocal\x1b[0m:   \x1b[36mhttp://localhost:4322/\x1b[0m";
        assert_eq!(url_of(out).as_deref(), Some("http://localhost:4322"));
    }

    #[test]
    fn prefers_local_over_network() {
        // CRA prints both; the LAN address must never win.
        let out = "  Local:            http://localhost:3000\n  On Your Network:  http://192.168.1.5:3000";
        assert_eq!(url_of(out).as_deref(), Some("http://localhost:3000"));
    }

    #[test]
    fn ignores_network_line_even_when_first() {
        let out = "  On Your Network:  http://192.168.1.5:8080\n  Local:  http://localhost:8080";
        assert_eq!(url_of(out).as_deref(), Some("http://localhost:8080"));
    }

    #[test]
    fn rewrites_wildcard_host_to_its_own_familys_loopback() {
        // Neither wildcard is connectable on Windows, and each stays in the
        // family the server actually bound.
        let out = "Listening on http://0.0.0.0:8080";
        assert_eq!(url_of(out).as_deref(), Some("http://127.0.0.1:8080"));
        let out = "Listening on http://[::]:8080";
        assert_eq!(url_of(out).as_deref(), Some("http://[::1]:8080"));
    }

    #[test]
    fn reads_ipv6_loopback() {
        let out = "  Local:  http://[::1]:5000/";
        assert_eq!(url_of(out).as_deref(), Some("http://[::1]:5000"));
    }

    /// The Windows failure in the framework path, mirroring the one fixed in
    /// the static preview server.
    ///
    /// Vite and friends print `127.0.0.1` when bound to IPv4 only. Rewriting
    /// that to `localhost` sent Windows to `::1` first, where nothing was
    /// listening, and the iframe showed a blank panel. Keeping the literal
    /// keeps the address the server said it was on.
    #[test]
    fn an_ipv4_literal_is_not_rewritten_to_localhost() {
        let out = "  ➜  Local:   http://127.0.0.1:5173/";
        assert_eq!(url_of(out).as_deref(), Some("http://127.0.0.1:5173"));
    }

    /// And a server that says `localhost` is left saying it: that is the
    /// server's own choice and it resolves to whichever family answers.
    #[test]
    fn a_localhost_host_is_left_alone() {
        let out = "  ➜  Local:   http://localhost:5173/";
        assert_eq!(url_of(out).as_deref(), Some("http://localhost:5173"));
    }

    #[test]
    fn keeps_https() {
        let out = "  Local:  https://localhost:3443/";
        assert_eq!(url_of(out).as_deref(), Some("https://localhost:3443"));
    }

    #[test]
    fn drops_a_bare_trailing_slash() {
        let out = "  Local:  http://localhost:3000/";
        assert_eq!(url_of(out).as_deref(), Some("http://localhost:3000"));
    }

    /// A project served under a prefix — Vite's `base`, Next's `basePath` —
    /// answers only there. Its root is a 404, so the path is the address.
    #[test]
    fn keeps_a_base_path() {
        let out = "  ➜  Local:   http://localhost:5173/app/";
        assert_eq!(url_of(out).as_deref(), Some("http://localhost:5173/app"));
    }

    #[test]
    fn drops_the_query_and_fragment() {
        let out = "  Local:  http://localhost:3000/dashboard?x=1#top";
        assert_eq!(
            url_of(out).as_deref(),
            Some("http://localhost:3000/dashboard")
        );
    }

    #[test]
    fn a_terminal_title_does_not_leak_into_the_line() {
        // npm sets the title; the payload is arbitrary text and must not be
        // read as part of the output.
        let out = "\x1b]0;my-network-app\x07  Local:   http://localhost:3000/";
        assert_eq!(url_of(out).as_deref(), Some("http://localhost:3000"));
    }

    #[test]
    fn ignores_lan_only_output() {
        // Nothing local was announced, so there is nothing safe to preview.
        let out = "  On Your Network:  http://192.168.1.5:3000";
        assert_eq!(url_of(out), None);
    }

    #[test]
    fn ignores_output_without_any_url() {
        let out = "webpack compiled successfully\nwatching for file changes";
        assert_eq!(url_of(out), None);
    }

    #[test]
    fn ignores_url_without_port() {
        // No port means nothing to preview locally.
        let out = "  Local:  http://localhost/";
        assert_eq!(url_of(out), None);
    }

    #[test]
    fn ignores_out_of_range_port() {
        let out = "  Local:  http://localhost:99999/";
        assert_eq!(url_of(out), None);
    }

    #[test]
    fn ignores_bare_word_http() {
        let out = "starting http server on nothing";
        assert_eq!(url_of(out), None);
    }

    #[test]
    fn takes_first_of_several_local_lines() {
        let out = "  Local:  http://localhost:3000\n  Local:  http://localhost:3001";
        assert_eq!(url_of(out).as_deref(), Some("http://localhost:3000"));
    }

    /// Bytes captured from a real `next dev` on this machine with port 3000
    /// already taken. This is the exact scenario the feature exists for.
    #[test]
    fn detects_real_captured_next_port_fallback() {
        let raw = " ⚠ Port 3000 is in use, trying 3001 instead.\n  ▲ Next.js 14.2.18\n  - Local:        http://localhost:3001\n\n ✓ Starting...\n\u{1b}[?25h\n";
        assert_eq!(url_of(raw).as_deref(), Some("http://localhost:3001"));
    }

    fn announced(line: &str) -> Option<String> {
        announcement(line).map(|d| d.url)
    }

    /// The reason the streaming form exists: react-scripts prints nothing for
    /// the first several seconds, long after START's grace period is over.
    #[test]
    fn announcement_reads_a_late_create_react_app_banner() {
        assert_eq!(
            announced("  Local:            http://localhost:3000").as_deref(),
            Some("http://localhost:3000")
        );
    }

    #[test]
    fn announcement_reads_the_angular_listening_line() {
        let line = "** Angular Live Development Server is listening on localhost:4200, open your browser on http://localhost:4200/ **";
        assert_eq!(announced(line).as_deref(), Some("http://localhost:4200"));
    }

    #[test]
    fn announcement_reads_a_colour_wrapped_vite_line() {
        let line =
            "  \x1b[32m➜\x1b[0m  \x1b[1mLocal\x1b[0m:   \x1b[36mhttp://localhost:5173/\x1b[0m";
        assert_eq!(announced(line).as_deref(), Some("http://localhost:5173"));
    }

    /// A bare URL might yet be outranked by a labelled line that has not
    /// arrived. Streaming cannot see one, so it does not act on this.
    #[test]
    fn announcement_holds_back_on_an_incidental_url() {
        assert_eq!(announced("  http://127.0.0.1:8080"), None);
        // ...while the whole-output form still uses it as a last resort.
        assert_eq!(
            url_of("Available on:\n  http://127.0.0.1:8080").as_deref(),
            Some("http://127.0.0.1:8080")
        );
    }

    #[test]
    fn announcement_ignores_a_network_line() {
        assert_eq!(
            announced("  On Your Network:  http://192.168.1.5:3000"),
            None
        );
    }

    #[test]
    fn announcement_ignores_a_line_with_no_url() {
        assert_eq!(announced(" ✓ Ready in 2.1s"), None);
    }

    /// Whatever `detect` returns from a single announced line, `announcement`
    /// must return from that same line, so the streaming and buffered paths
    /// cannot disagree about an address.
    #[test]
    fn the_two_forms_agree_on_an_announced_line() {
        for line in [
            "  - Local:        http://localhost:3001",
            "  ┃ Local    http://localhost:4321/",
            "Listening on http://0.0.0.0:8080",
            "> Ready on https://localhost:3443",
        ] {
            assert_eq!(announced(line), url_of(line), "disagreed on {line:?}");
        }
    }
}
