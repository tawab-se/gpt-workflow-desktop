//! Dev servers that outlived the app.
//!
//! `WindowEvent::Destroyed` kills every tracked process on a clean exit, but a
//! crash — or a kill from outside — skips it, and the project's `next dev` or
//! `vite` keeps running with nothing tracking it. It holds its port, so the
//! next launch binds a different one, and it holds memory until the machine is
//! rebooted.
//!
//! The pids are written to a file as they are tracked, and swept at the next
//! launch. **A pid on its own is not an identity**: the operating system reuses
//! the number, and a stale entry could name a process that has nothing to do
//! with this app. Killing a stranger's process would be much worse than leaving
//! a dev server running, so each entry also records when the operating system
//! says that process started. The pair is unique — a reused pid necessarily
//! started later — and a mismatch means the entry is stale and is skipped.

use std::path::Path;

use serde::{Deserialize, Serialize};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

/// One dev server this app started, identified well enough to kill safely.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tracked {
    pub pid: u32,
    /// Seconds since the epoch, as the operating system reports the process's
    /// own start — the half of the identity that survives pid reuse.
    pub started_at: u64,
    pub project_id: i64,
}

/// When the operating system says this process started, or `None` if no such
/// process is running.
pub fn started_at(pid: u32) -> Option<u64> {
    let mut system = System::new();
    let id = Pid::from_u32(pid);
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[id]),
        true,
        ProcessRefreshKind::nothing(),
    );
    system.process(id).map(|process| process.start_time())
}

/// Record what is running now, replacing whatever was recorded before.
///
/// Silent on failure: not being able to write the file costs a later sweep, and
/// that is not worth failing a run the user asked for.
pub fn write(path: &Path, tracked: &[Tracked]) {
    if tracked.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    if let Ok(text) = serde_json::to_string(tracked) {
        let _ = std::fs::write(path, text);
    }
}

/// Read what a previous launch left behind.
pub fn read(path: &Path) -> Vec<Tracked> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Whether this entry still names the process it was written for.
///
/// The whole safety of the sweep is here. A pid that is gone, or one now held
/// by a process that started at a different moment, is a stale entry — not
/// something to kill.
pub fn is_still_the_same_process(entry: &Tracked) -> bool {
    started_at(entry.pid) == Some(entry.started_at)
}

/// Kill the dev servers a previous launch left running, and forget them.
///
/// Returns the pids actually killed, for the audit row.
pub fn sweep(path: &Path) -> Vec<u32> {
    let left = read(path);
    let _ = std::fs::remove_file(path);

    left.into_iter()
        .filter(is_still_the_same_process)
        .filter(|entry| super::kill::kill_tree(entry.pid))
        .map(|entry| entry.pid)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("devloop-orphans-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir.join("running-servers.json")
    }

    /// This test process is certainly running, so its own pid and start time
    /// are a pair that must verify.
    #[test]
    fn a_live_process_verifies_against_its_own_start_time() {
        let pid = std::process::id();
        let started = started_at(pid).expect("this process is running");
        assert!(is_still_the_same_process(&Tracked {
            pid,
            started_at: started,
            project_id: 1,
        }));
    }

    /// The case the whole design exists for: the pid is live but it is not the
    /// process the entry was written for, so it must not be killed.
    #[test]
    fn a_reused_pid_is_not_mistaken_for_the_original() {
        let pid = std::process::id();
        let started = started_at(pid).expect("this process is running");
        let stale = Tracked {
            pid,
            // Whatever is at this pid now started at a different moment.
            started_at: started.saturating_sub(1_000),
            project_id: 1,
        };
        assert!(
            !is_still_the_same_process(&stale),
            "a pid alone must never be treated as an identity"
        );
    }

    #[test]
    fn a_process_that_is_gone_does_not_verify() {
        // Nothing is running as pid 0 on either platform.
        assert!(!is_still_the_same_process(&Tracked {
            pid: 0,
            started_at: 1,
            project_id: 1,
        }));
    }

    #[test]
    fn what_is_written_is_what_comes_back() {
        let path = scratch("roundtrip");
        let tracked = vec![
            Tracked {
                pid: 11,
                started_at: 900,
                project_id: 1,
            },
            Tracked {
                pid: 12,
                started_at: 901,
                project_id: 2,
            },
        ];
        write(&path, &tracked);
        assert_eq!(read(&path), tracked);

        // Nothing running means no file left behind to sweep next time.
        write(&path, &[]);
        assert!(!path.exists());
        assert!(read(&path).is_empty());

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A sweep consumes the file, so the same entries are never considered
    /// twice — by this launch or the next one.
    #[test]
    fn a_sweep_forgets_what_it_swept() {
        let path = scratch("consumed");
        write(
            &path,
            &[Tracked {
                pid: 0,
                started_at: 1,
                project_id: 1,
            }],
        );
        let killed = sweep(&path);
        assert!(
            killed.is_empty(),
            "a dead pid must not be reported as killed"
        );
        assert!(!path.exists(), "the sweep must consume the file");

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
