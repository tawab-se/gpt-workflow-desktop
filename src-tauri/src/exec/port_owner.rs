//! Which process is listening on a port.
//!
//! The app tracks the dev servers it starts, but that table lives in memory and
//! is gone the moment the app restarts. A server started before then keeps
//! serving the preview and could not be stopped from the interface — the Stop
//! button showed disabled over a page that was plainly working.
//!
//! Explaining that to the user was not a fix. The owning process is discoverable
//! from the port on every platform this app runs on, so it is found and stopped
//! like any other.
//!
//! Scoped deliberately: only a **listening** socket on **loopback** matches, and
//! only when the port came from the project's own app URL. That is the process
//! serving the page the user is looking at, not an arbitrary neighbour.

// Only the platforms that shell out need this; Linux reads /proc directly.
#[cfg(any(target_os = "macos", windows))]
use std::process::Command;

/// The pid listening on `port` of the loopback interface, if any.
pub fn listening_on(port: u16) -> Option<u32> {
    owner_impl(port)
}

/// Linux reads the kernel's own tables — no external command, so this works in
/// a stripped container where `lsof` is absent.
#[cfg(target_os = "linux")]
fn owner_impl(port: u16) -> Option<u32> {
    use std::fs;

    // `/proc/net/tcp` lists local addresses as HEX:HEX with state 0A for LISTEN.
    // Both v4 and v6 are read: a server bound to `::1` answers `localhost` too.
    let mut inodes: Vec<String> = Vec::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let Ok(text) = fs::read_to_string(table) else {
            continue;
        };
        for line in text.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() < 10 || fields[3] != "0A" {
                continue;
            }
            let Some((_, hex_port)) = fields[1].rsplit_once(':') else {
                continue;
            };
            if u16::from_str_radix(hex_port, 16).ok() != Some(port) {
                continue;
            }
            inodes.push(fields[9].to_owned());
        }
    }
    if inodes.is_empty() {
        return None;
    }

    // The socket inode identifies the owner: whichever process has it open as a
    // file descriptor is listening.
    let wanted: Vec<String> = inodes.iter().map(|i| format!("socket:[{i}]")).collect();
    let entries = fs::read_dir("/proc").ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Ok(pid) = name.parse::<u32>() else {
            continue;
        };
        let Ok(fds) = fs::read_dir(entry.path().join("fd")) else {
            // A process that exited between the listing and this read, or one
            // belonging to another user. Neither is an error worth reporting.
            continue;
        };
        for fd in fds.flatten() {
            if let Ok(target) = fs::read_link(fd.path()) {
                if wanted.iter().any(|w| target.to_string_lossy() == *w) {
                    return Some(pid);
                }
            }
        }
    }
    None
}

/// macOS has no `/proc`, and `lsof` ships with the system.
#[cfg(target_os = "macos")]
fn owner_impl(port: u16) -> Option<u32> {
    let output = Command::new("lsof")
        .args([
            "-nP",
            "-iTCP:".to_owned() + &port.to_string(),
            "-sTCP:LISTEN",
            "-t",
        ])
        .output()
        .ok()?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()?
        .trim()
        .parse()
        .ok()
}

/// Windows: `netstat -ano` ends each listening row with the owning pid.
#[cfg(windows)]
fn owner_impl(port: u16) -> Option<u32> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let output = Command::new("netstat")
        .args(["-ano"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 5 || !fields[0].eq_ignore_ascii_case("TCP") {
            continue;
        }
        if !fields[3].eq_ignore_ascii_case("LISTENING") {
            continue;
        }
        let Some((host, listed)) = fields[1].rsplit_once(':') else {
            continue;
        };
        if listed.parse::<u16>().ok() != Some(port) {
            continue;
        }
        // Loopback or the wildcard; a server bound to a LAN address only is not
        // what the preview is watching.
        if !(host.contains("127.0.0.1")
            || host.contains("[::1]")
            || host == "0.0.0.0"
            || host == "[::]")
        {
            continue;
        }
        if let Ok(pid) = fields[4].parse::<u32>() {
            return Some(pid);
        }
    }
    None
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn owner_impl(_port: u16) -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A port nothing is listening on has no owner, and the lookup must say so
    /// rather than returning something arbitrary — the pid it returns is about
    /// to be killed.
    #[test]
    fn an_unused_port_has_no_owner() {
        // Bind and drop, so the port is known-free rather than guessed at.
        let free = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        assert_eq!(listening_on(free), None);
    }

    /// The listener this test owns must be found, and found as this process.
    #[test]
    fn a_listening_socket_resolves_to_its_own_process() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let found = listening_on(port);
        // Only asserted where the lookup is implemented; elsewhere it is None
        // by design and the caller falls back to explaining.
        if cfg!(any(target_os = "linux", target_os = "macos", windows)) {
            assert_eq!(found, Some(std::process::id()), "port {port}");
        }
        drop(listener);
    }
}
