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
pub mod port_owner;
pub mod spawn;

use std::collections::HashMap;
use std::sync::Mutex;

pub use capture::{drive, CaptureResult, Emitter, Exit, Outcome, StopWhen};
pub use spawn::{spawn, OutputLine, Running, Source, StageCommand};

/// Every child DevLoop has started and not yet seen exit. Held in Tauri
/// managed state. Section 12: the START process is tracked per project; a
/// new run kills the previous one first; closing the app kills everything.
#[derive(Default)]
pub struct Processes {
    start_by_project: Mutex<HashMap<i64, u32>>,
    current_by_run: Mutex<HashMap<i64, u32>>,
}

impl Processes {
    pub fn track_start(&self, project_id: i64, pid: u32) {
        if let Ok(mut map) = self.start_by_project.lock() {
            map.insert(project_id, pid);
        }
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
        killed
    }
}
