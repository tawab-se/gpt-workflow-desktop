//! Command execution. AGENTS.md section 4's Exec layer; sections 12 and 13
//! are the spec.
//!
//! Only the Runner calls this module, and only with a command string read
//! from a saved `project_commands` row (section 12: the model may never
//! propose, modify, or supply a command). Commands are opaque — passed to
//! the shell wrapper untouched (section 7).
//!
//! Process-tree kill (decision E2): `taskkill /T /F` on Windows; a process
//! group per child on Unix. Job Objects are the noted upgrade on Windows if a
//! tree ever survives `taskkill`.

pub mod capture;
pub mod detect_url;
pub mod excerpt;
pub mod kill;
pub mod orphans;
pub mod port_owner;
pub mod spawn;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

pub use capture::{drive, CaptureResult, Emitter, Exit, Outcome, StopWhen};
pub use spawn::{spawn, OutputLine, Running, Source, StageCommand};

/// Every child DevAssist has started and not yet seen exit. Held in Tauri
/// managed state. Section 12: the START process is tracked per project; a
/// new run kills the previous one first; closing the app kills everything.
#[derive(Default)]
pub struct Processes {
    start_by_project: Mutex<HashMap<i64, u32>>,
    current_by_run: Mutex<HashMap<i64, u32>>,
    /// Where the tracked dev servers are written down, so a launch that never
    /// gets to shut down cleanly can be cleaned up by the next one. `None`
    /// until the data directory is known, and in tests.
    record: Mutex<Option<PathBuf>>,
}

impl Processes {
    /// Start writing the tracked dev servers to `path` (see `exec::orphans`).
    pub fn record_at(&self, path: PathBuf) {
        if let Ok(mut slot) = self.record.lock() {
            *slot = Some(path);
        }
        self.persist();
    }

    /// Write down what is running now.
    ///
    /// Called after every change to the START map, because the file's only job
    /// is to be right at the moment the process dies — and a crash gives no
    /// warning. Each entry records when the operating system says the process
    /// started, which is what makes a pid safe to act on later.
    fn persist(&self) {
        let Ok(slot) = self.record.lock() else {
            return;
        };
        let Some(path) = slot.as_ref() else {
            return;
        };
        let Ok(map) = self.start_by_project.lock() else {
            return;
        };
        let tracked = map
            .iter()
            .filter_map(|(project_id, pid)| {
                Some(orphans::Tracked {
                    pid: *pid,
                    started_at: orphans::started_at(*pid)?,
                    project_id: *project_id,
                })
            })
            .collect::<Vec<_>>();
        orphans::write(path, &tracked);
    }

    pub fn track_start(&self, project_id: i64, pid: u32) {
        if let Ok(mut map) = self.start_by_project.lock() {
            map.insert(project_id, pid);
        }
        self.persist();
    }

    /// Whether a START process for this project is still tracked. Read-only,
    /// so a caller can tell the user the app is up without disturbing it.
    pub fn has_start(&self, project_id: i64) -> bool {
        self.start_by_project
            .lock()
            .is_ok_and(|map| map.contains_key(&project_id))
    }

    /// Kills the project's tracked START process, if any. Returns its pid.
    pub fn kill_project_start(&self, project_id: i64) -> Option<u32> {
        let pid = self
            .start_by_project
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&project_id))?;
        kill::kill_tree(pid);
        self.persist();
        Some(pid)
    }

    pub fn set_current(&self, run_id: i64, pid: u32) {
        if let Ok(mut map) = self.current_by_run.lock() {
            map.insert(run_id, pid);
        }
    }

    pub fn clear_current(&self, run_id: i64) {
        if let Ok(mut map) = self.current_by_run.lock() {
            map.remove(&run_id);
        }
    }

    /// Kill only what this run spawned, leaving the project's dev server up.
    ///
    /// A revert that restores files a running server can hot-reload has no
    /// reason to stop it: the server sees the restored files the same way it
    /// saw the edits, and the page updates in place.
    pub fn kill_run_only(&self, run_id: i64) -> Vec<u32> {
        let mut killed = Vec::new();
        if let Some(pid) = self
            .current_by_run
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&run_id))
        {
            kill::kill_tree(pid);
            killed.push(pid);
        }
        killed
    }

    /// Section 11 "kill any process started by the run first": the stage
    /// currently running for the run, and the project's START server.
    /// Returns the pids killed.
    pub fn kill_run_processes(&self, run_id: i64, project_id: i64) -> Vec<u32> {
        let mut killed = Vec::new();
        if let Some(pid) = self
            .current_by_run
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&run_id))
        {
            kill::kill_tree(pid);
            killed.push(pid);
        }
        if let Some(pid) = self.kill_project_start(project_id) {
            killed.push(pid);
        }
        killed
    }

    /// Closing the app (section 12).
    pub fn kill_all(&self) -> Vec<u32> {
        let mut killed = Vec::new();
        if let Ok(mut map) = self.current_by_run.lock() {
            for (_, pid) in map.drain() {
                kill::kill_tree(pid);
                killed.push(pid);
            }
        }
        if let Ok(mut map) = self.start_by_project.lock() {
            for (_, pid) in map.drain() {
                kill::kill_tree(pid);
                killed.push(pid);
            }
        }
        // A clean exit leaves nothing for the next launch to sweep.
        self.persist();
        killed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gated like its only caller, which is `#[cfg(unix)]` — the process
    /// tracking it exercises uses signals. Ungated it is dead code on
    /// Windows, and CI builds with `-D warnings`.
    #[cfg(unix)]
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "devloop-processes-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir.join(crate::constants::RUNNING_SERVERS_FILE)
    }

    /// The tracking file is only useful if it is written at the moment a
    /// server starts — a crash gives no warning, so there is no later moment.
    ///
    /// This is the wiring the sweep depends on: `orphans` was written, tested,
    /// and never called by anything, so nothing was ever recorded and nothing
    /// was ever swept.
    ///
    /// Unix only: it needs a real child process to stand in for a dev server,
    /// and it kills it at the end.
    #[cfg(unix)]
    #[test]
    fn a_tracked_server_is_written_down_and_forgotten_again() {
        let path = scratch("tracked");
        let mut child = std::process::Command::new("sh")
            .args(["-c", "sleep 30"])
            .spawn()
            .expect("a stand-in dev server");
        let pid = child.id();

        let processes = Processes::default();
        processes.record_at(path.clone());
        processes.track_start(1, pid);

        let written = orphans::read(&path);
        assert_eq!(written.len(), 1, "the running server should be recorded");
        assert_eq!(written[0].pid, pid);
        assert_eq!(written[0].project_id, 1);
        assert!(
            orphans::is_still_the_same_process(&written[0]),
            "the recorded start time must identify the process it was written for"
        );

        // A clean shutdown leaves the next launch nothing to sweep.
        processes.kill_all();
        assert!(
            orphans::read(&path).is_empty(),
            "a clean exit should leave no orphans behind"
        );
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// Until the data directory is known there is nowhere to write, and that
    /// must not be a panic or a stray file in the working directory.
    #[test]
    fn tracking_without_a_record_path_is_harmless() {
        let processes = Processes::default();
        // Never killed by this test: only the map is touched.
        processes.track_start(1, std::process::id());
        assert!(processes.has_start(1));
    }
}
