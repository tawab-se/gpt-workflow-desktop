//! Process-tree kill (AGENTS.md section 12, decision E2).
//!
//! Windows: `taskkill /PID <pid> /T /F` — the documented, dependency-free
//! way to end a tree. Unix: every child is spawned in its own process group
//! (`spawn.rs`), so killing `-pid` reaches the whole tree.

use std::process::Command;

/// Best effort: returns whether the kill command itself ran and reported
/// success. A `false` is logged by the caller; there is nothing further to
/// do about a process that will not die.
pub fn kill_tree(pid: u32) -> bool {
    kill_tree_impl(pid)
}

#[cfg(windows)]
fn kill_tree_impl(pid: u32) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(not(windows))]
fn kill_tree_impl(pid: u32) -> bool {
    let group = Command::new("kill")
        .args(["-9", "--", &format!("-{pid}")])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if group {
        return true;
    }
    // The process may not have become a group leader (should not happen with
    // `process_group(0)`, but the direct kill costs nothing).
    Command::new("kill")
        .args(["-9", &pid.to_string()])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}
