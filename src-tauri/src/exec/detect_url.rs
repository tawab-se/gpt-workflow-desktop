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

/// Strip ANSI SGR sequences. Vite colours its banner, so the raw bytes contain
/// `\x1b[32m` around the arrow and `\x1b[1m` around the URL.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            out.push(ch);
            continue;
        }
        // Consume up to and including the terminating byte of the sequence.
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
/// `0.0.0.0` means "every interface" and is not itself connectable on Windows,
/// so it is rewritten to `localhost`. A LAN address is a real address but it is
/// the *other* line servers print ("On Your Network"), and preferring it would
/// point the preview outside the machine.
fn normalise_host(host: &str) -> Option<&'static str> {
    match host {
        "localhost" | "127.0.0.1" | "[::1]" | "::1" => Some("localhost"),
        "0.0.0.0" | "[::]" => Some("localhost"),
        _ => None,
    }
}

/// Pull the first loopback `http(s)://host:port` out of one line.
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
                        url: format!("{scheme}://{host}:{port}"),
                    });
                }
            }
        }

        search = &search[at + 4..];
    }
    None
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
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let lower = line.to_lowercase();

        // These name an address on the LAN, not one to preview.
        if lower.contains("network")
            || lower.contains("external")
            || lower.contains("remote")
            || lower.contains("public")
        {
            continue;
        }

        let Some(found) = url_in_line(line) else {
            continue;
        };

        // An explicit "local" label is the server naming its own address, which
        // beats an incidental URL in a log line.
        if lower.contains("local") || lower.contains("listening") || lower.contains("ready") {
            return Some(found);
        }
        if fallback.is_none() {
            fallback = Some(found);
        }
    }

    fallback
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
    fn rewrites_wildcard_host_to_localhost() {
        // 0.0.0.0 is not connectable on Windows.
        let out = "Listening on http://0.0.0.0:8080";
        assert_eq!(url_of(out).as_deref(), Some("http://localhost:8080"));
    }

    #[test]
    fn reads_ipv6_loopback() {
        let out = "  Local:  http://[::1]:5000/";
        assert_eq!(url_of(out).as_deref(), Some("http://localhost:5000"));
    }

    #[test]
    fn keeps_https() {
        let out = "  Local:  https://localhost:3443/";
        assert_eq!(url_of(out).as_deref(), Some("https://localhost:3443"));
    }

    #[test]
    fn strips_path_and_trailing_slash() {
        let out = "  Local:  http://localhost:3000/dashboard?x=1";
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
}
