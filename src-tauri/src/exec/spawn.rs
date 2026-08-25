//! Spawning a stage command (AGENTS.md section 12, decision E1).
//!
//! Windows: `powershell.exe -NoProfile -ExecutionPolicy Bypass -Command
//! "<command>"` or `cmd.exe /C "<command>"`. The Linux development build
//! runs `sh -c "<command>"` for every shell value — behind the PLAN
//! decision-10 `cfg` boundary, and only so the loop can be exercised where
//! it is developed.

use std::io;
use std::path::Path;
use std::process::Stdio;

use serde::Serialize;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

use crate::store::projects::Shell;

/// Environment variables that are never inherited by a child (section 12:
/// "never inject the user's API key into a child process environment"). The
/// key lives in the credential store, not the environment — this strip is
/// defensive, for a developer shell that exported one.
const STRIPPED_ENV: &[&str] = &[
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "AZURE_OPENAI_API_KEY",
    "OPENROUTER_API_KEY",
    "GEMINI_API_KEY",
];

pub struct StageCommand<'a> {
    pub command: &'a str,
    pub shell: Shell,
    pub cwd: &'a Path,
    pub env: &'a [(String, String)],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Out,
    Err,
}

#[derive(Debug, Clone, Serialize)]
pub struct OutputLine {
    pub source: Source,
    pub text: String,
}

/// A spawned child with its output flowing through `lines`. Both pipes are
/// read on their own tasks; the channel preserves arrival order across them.
pub struct Running {
    pub pid: u32,
    pub child: Child,
    pub lines: mpsc::Receiver<OutputLine>,
}

pub fn spawn(cmd: &StageCommand<'_>) -> io::Result<Running> {
    let mut command = build(cmd.shell, cmd.command);
    command
        .current_dir(cmd.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(false);
    for name in STRIPPED_ENV {
        command.env_remove(name);
    }
    for (key, value) in cmd.env {
        command.env(key, value);
    }

    let mut child = command.spawn()?;
    let pid = child
        .id()
        .ok_or_else(|| io::Error::other("the child exited before it could be observed"))?;

    let (tx, rx) = mpsc::channel::<OutputLine>(1024);

    if let Some(stdout) = child.stdout.take() {
        let tx = tx.clone();
        tokio::spawn(read_lines(stdout, Source::Out, tx));
    }
    if let Some(stderr) = child.stderr.take() {
        tokio::spawn(read_lines(stderr, Source::Err, tx));
    }

    Ok(Running {
        pid,
        child,
        lines: rx,
    })
}

async fn read_lines<R>(reader: R, source: Source, tx: mpsc::Sender<OutputLine>)
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut lines = BufReader::new(reader).lines();
    while let Ok(Some(text)) = lines.next_line().await {
        // A closed receiver means the driver has moved on (killed or
        // detached and dropped); stop reading rather than buffer forever.
        if tx.send(OutputLine { source, text }).await.is_err() {
            break;
        }
    }
}

#[cfg(windows)]
fn build(shell: Shell, command: &str) -> Command {
    // CREATE_NO_WINDOW: no console flashes up for each stage.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut c = match shell {
        Shell::Powershell => {
            let mut c = Command::new("powershell.exe");
            c.args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                command,
            ]);
            c
        }
        Shell::Cmd => {
            let mut c = Command::new("cmd.exe");
            c.args(["/C", command]);
            c
        }
        Shell::Sh => {
            let mut c = Command::new("sh");
            c.args(["-c", command]);
            c
        }
    };
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

#[cfg(not(windows))]
fn build(_shell: Shell, command: &str) -> Command {
    let mut c = Command::new("sh");
    c.args(["-c", command]);
    // Own process group, so `kill_tree` can take the whole tree down
    // (decision E2).
    c.process_group(0);
    c
}
