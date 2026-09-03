//! Driving a spawned stage: capture, log file, timeout, cancel, readiness.
//! AGENTS.md section 12 (interleaved capture with source markers, streamed
//! read-only, timeout → tree kill) and section 8 stage 4 (readiness).
//!
//! Decision E3: one writer appends `[out] `/`[err] ` lines to
//! `runs/<run_id>/<attempt>-<stage>.log` in arrival order and hands batches
//! to `emit` (≤ 50 ms or ≤ 64 lines, whichever first).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, Notify};
use tokio_util::sync::CancellationToken;

use super::kill::kill_tree;
use super::spawn::{OutputLine, Running, Source};

/// Where batches go — the Runner wraps a Tauri `run:output` emit.
pub type Emitter = Arc<dyn Fn(&[OutputLine]) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Code(i32),
    /// Ended by a signal (Unix) with no code.
    Signal,
    Timeout,
    Cancelled,
}

impl Exit {
    pub fn code(self) -> Option<i64> {
        match self {
            Exit::Code(c) => Some(i64::from(c)),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct CaptureResult {
    pub exit: Exit,
    pub full_text: String,
    pub log_path: PathBuf,
}

/// What ends the drive.
pub enum StopWhen {
    /// BUILD / TEST: the process exits.
    Exit,
    /// START: readiness. With a URL, poll it until a response < 500 (section 8
    /// stage 4); without one, wait `grace` for an immediate failure and then
    /// call it started. `bound` caps the whole wait.
    Ready {
        url: Option<String>,
        bound: Duration,
        grace: Duration,
        /// Set by the caller's emitter the moment the server announces its
        /// address, ending the wait early.
        ///
        /// Without this, readiness is a fixed sleep, and the caller then reports
        /// whatever it happened to have seen by the time it expired. On a
        /// machine where `npm run dev` takes longer than the grace period to
        /// print its banner — Windows, routinely — that produced a visible
        /// "did not report an address" error a moment before the address
        /// arrived. Waiting for the announcement instead makes the outcome
        /// depend on the server rather than on how fast the machine is.
        announced: Option<Arc<Notify>>,
    },
}

pub enum Outcome {
    /// The process exited (or was ended) — BUILD/TEST always, START only on
    /// early exit.
    Exited(CaptureResult),
    /// START is up. The process keeps running; its output keeps flowing to
    /// the log and `emit` on a detached task.
    Ready { pid: u32, text_so_far: String },
    /// START did not become ready in time; the tree was killed.
    ReadyTimeout(CaptureResult),
}

pub async fn drive(
    running: Running,
    log_path: &Path,
    stop: StopWhen,
    timeout: Duration,
    cancel: CancellationToken,
    emit: Emitter,
) -> std::io::Result<Outcome> {
    if let Some(parent) = log_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::File::create(log_path)?;

    let Running {
        pid,
        mut child,
        mut lines,
    } = running;

    let mut full = String::new();
    let mut batch: Vec<OutputLine> = Vec::new();
    let mut lines_open = true;
    let mut flush = tokio::time::interval(Duration::from_millis(50));
    flush.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let (bound, readiness_url, grace, announced) = match &stop {
        StopWhen::Exit => (timeout, None, None, None),
        StopWhen::Ready {
            url,
            bound,
            grace,
            announced,
        } => (*bound, url.clone(), Some(*grace), announced.clone()),
    };
    let deadline = tokio::time::sleep(bound);
    tokio::pin!(deadline);

    // Readiness: either poll the URL, or wait out the grace period.
    let ready_probe = async {
        match (&readiness_url, grace) {
            (Some(url), _) => {
                let client = reqwest::Client::builder()
                    .timeout(Duration::from_secs(2))
                    .build()
                    .ok();
                loop {
                    if let Some(client) = &client {
                        if let Ok(resp) = client.get(url).send().await {
                            if resp.status().as_u16() < 500 {
                                return;
                            }
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
            // The grace period is a floor, not the answer: it exists to catch
            // a command that dies immediately. An address announced after it
            // still ends the wait, so a slow start is not reported as a
            // missing address.
            (None, Some(grace)) => match announced {
                Some(signal) => {
                    // Subscribe *before* sleeping, so an address announced
                    // during the grace period is still caught: `notified()`
                    // only observes notifications after the future exists, and
                    // waiting on it afterwards would miss one already sent and
                    // then hang for a second that never comes.
                    let waiting = signal.notified();
                    tokio::pin!(waiting);
                    tokio::time::sleep(grace).await;
                    waiting.await;
                }
                None => tokio::time::sleep(grace).await,
            },
            (None, None) => std::future::pending::<()>().await,
        }
    };
    tokio::pin!(ready_probe);
    let probing = matches!(stop, StopWhen::Ready { .. });

    let mut wait = Box::pin(child.wait());

    let exit: Exit = loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                kill_tree(pid);
                break Exit::Cancelled;
            }
            _ = &mut deadline => {
                kill_tree(pid);
                break Exit::Timeout;
            }
            status = &mut wait => {
                break match status {
                    Ok(s) => s.code().map(Exit::Code).unwrap_or(Exit::Signal),
                    Err(_) => Exit::Signal,
                };
            }
            _ = &mut ready_probe, if probing => {
                flush_batch(&mut batch, &emit);
                let text_so_far = full.clone();
                drop(wait);
                detach(child, lines, file, emit);
                return Ok(Outcome::Ready { pid, text_so_far });
            }
            line = lines.recv(), if lines_open => {
                match line {
                    Some(line) => {
                        append(&mut file, &mut full, &line);
                        batch.push(line);
                        if batch.len() >= 64 {
                            flush_batch(&mut batch, &emit);
                        }
                    }
                    None => lines_open = false,
                }
            }
            _ = flush.tick() => flush_batch(&mut batch, &emit),
        }
    };

    // Killed or timed out: reap the child so it does not linger as a zombie.
    if matches!(exit, Exit::Timeout | Exit::Cancelled) {
        let _ = tokio::time::timeout(Duration::from_secs(2), &mut wait).await;
    }
    drop(wait);

    // Whatever the readers still have buffered — bounded, because a grandchild
    // may hold the pipe open indefinitely.
    let _ = tokio::time::timeout(Duration::from_millis(300), async {
        while let Some(line) = lines.recv().await {
            append(&mut file, &mut full, &line);
            batch.push(line);
        }
    })
    .await;
    flush_batch(&mut batch, &emit);
    let _ = file.flush();

    let result = CaptureResult {
        exit,
        full_text: full,
        log_path: log_path.to_path_buf(),
    };
    Ok(match (&stop, exit) {
        (StopWhen::Ready { .. }, Exit::Timeout) => Outcome::ReadyTimeout(result),
        _ => Outcome::Exited(result),
    })
}

/// START is up: keep the log and the UI fed until the process ends or is
/// killed, without holding the run's stage loop.
fn detach(
    mut child: tokio::process::Child,
    mut lines: mpsc::Receiver<OutputLine>,
    mut file: std::fs::File,
    emit: Emitter,
) {
    tokio::spawn(async move {
        let mut full = String::new();
        let mut batch = Vec::new();
        let mut flush = tokio::time::interval(Duration::from_millis(250));
        let mut lines_open = true;
        let mut exited = false;
        loop {
            tokio::select! {
                _ = child.wait(), if !exited => { exited = true; }
                line = lines.recv(), if lines_open => match line {
                    Some(line) => {
                        append(&mut file, &mut full, &line);
                        batch.push(line);
                    }
                    None => lines_open = false,
                },
                _ = flush.tick() => {
                    flush_batch(&mut batch, &emit);
                    if exited && !lines_open {
                        break;
                    }
                    if exited {
                        // Give the readers a moment to drain, then stop.
                        let _ = tokio::time::timeout(Duration::from_millis(300), async {
                            while let Some(line) = lines.recv().await {
                                append(&mut file, &mut full, &line);
                                batch.push(line);
                            }
                        })
                        .await;
                        flush_batch(&mut batch, &emit);
                        break;
                    }
                }
            }
        }
        let _ = file.flush();
    });
}

fn append(file: &mut std::fs::File, full: &mut String, line: &OutputLine) {
    let marker = match line.source {
        Source::Out => "[out] ",
        Source::Err => "[err] ",
    };
    let _ = writeln!(file, "{marker}{}", line.text);
    full.push_str(&line.text);
    full.push('\n');
}

fn flush_batch(batch: &mut Vec<OutputLine>, emit: &Emitter) {
    if batch.is_empty() {
        return;
    }
    emit(batch);
    batch.clear();
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::exec::spawn::{spawn, StageCommand};
    use crate::store::projects::Shell;

    /// The claim the START stage's URL watch rests on.
    ///
    /// Readiness without a configured URL is a short grace period, and a dev
    /// server that compiles before it announces — Create React App, `ng serve`,
    /// Next.js on a cold start — prints its address seconds later. That address
    /// is only reachable if the detached task keeps feeding the emitter, so
    /// this drives a command that prints after readiness and checks the line
    /// arrives.
    // Drives a real `sh`, so it is a Unix test. Windows CI runs the rest.
    #[cfg(unix)]
    #[tokio::test]
    async fn output_after_readiness_still_reaches_the_emitter() {
        let dir = std::env::temp_dir().join(format!("devloop-late-url-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let running = spawn(&StageCommand {
            command: "echo compiling; sleep 1; echo '  Local:   http://localhost:4173/'",
            shell: Shell::Sh,
            cwd: &dir,
            env: &[],
        })
        .expect("spawn");

        let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let emit: Emitter = {
            let seen = Arc::clone(&seen);
            Arc::new(move |lines: &[OutputLine]| {
                let mut seen = seen.lock().expect("not poisoned");
                seen.extend(lines.iter().map(|l| l.text.clone()));
            })
        };

        let outcome = drive(
            running,
            &dir.join("start.log"),
            StopWhen::Ready {
                url: None,
                bound: Duration::from_secs(10),
                grace: Duration::from_millis(100),
                // No signal: this test asserts the grace period alone still
                // calls a surviving process ready.
                announced: None,
            },
            Duration::from_secs(10),
            CancellationToken::new(),
            emit,
        )
        .await
        .expect("drive");

        let Outcome::Ready { text_so_far, .. } = outcome else {
            panic!("the grace period should have called this ready");
        };
        // The banner is not in the snapshot readiness took — that is the whole
        // problem a one-shot read at this point cannot solve.
        assert!(!text_so_far.contains("4173"), "got {text_so_far:?}");

        // Long enough for the sleep to end and the detached task's flush to
        // tick, and no longer.
        tokio::time::sleep(Duration::from_millis(1600)).await;

        let seen = seen.lock().expect("not poisoned").join("\n");
        assert!(seen.contains("compiling"), "got {seen:?}");
        assert!(
            crate::exec::detect_url::detect(&seen)
                .is_some_and(|d| d.url == "http://localhost:4173"),
            "the late banner never reached the emitter: {seen:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The bug this fixes, on Windows: `npm run dev` for Next.js takes longer
    /// than the grace period to print its banner, so readiness expired first
    /// and the caller reported "did not report an address" a moment before the
    /// address arrived. Readiness now waits for the announcement.
    #[cfg(unix)]
    #[tokio::test]
    async fn readiness_waits_for_an_address_announced_after_the_grace_period() {
        let dir = std::env::temp_dir().join(format!("devloop-announced-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("start.log");

        // Silent for longer than the grace period, then announces.
        let running = super::super::spawn::spawn(&StageCommand {
            command: "sleep 0.4; echo 'Local:   http://localhost:3000'; sleep 5",
            shell: Shell::Sh,
            cwd: &dir,
            env: &[],
        })
        .expect("spawn");

        let announced = Arc::new(Notify::new());
        let signal = Arc::clone(&announced);
        let emitter: Emitter = Arc::new(move |lines: &[OutputLine]| {
            if lines
                .iter()
                .any(|l| l.text.contains("http://localhost:3000"))
            {
                signal.notify_waiters();
            }
        });

        let started = std::time::Instant::now();
        let outcome = drive(
            running,
            &log,
            StopWhen::Ready {
                url: None,
                bound: Duration::from_secs(10),
                // Well under the 400ms the command stays silent, so the old
                // behaviour would have returned before the address appeared.
                grace: Duration::from_millis(100),
                announced: Some(Arc::clone(&announced)),
            },
            Duration::from_secs(10),
            CancellationToken::new(),
            emitter,
        )
        .await
        .expect("drive");

        assert!(
            matches!(outcome, Outcome::Ready { .. }),
            "a surviving server is ready",
        );
        assert!(
            started.elapsed() >= Duration::from_millis(400),
            "readiness must wait for the announcement, not just the grace period",
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
