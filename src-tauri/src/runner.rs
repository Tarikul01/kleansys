//! Command execution. Long-running commands stream every output line to the
//! frontend's terminal drawer; nothing here ever goes through a shell.

use kleansys_helper::query;
use serde::Serialize;
use std::path::PathBuf;
use std::process::Stdio;
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::process::Command;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stream {
    Command,
    Stdout,
    Stderr,
    Info,
}

#[derive(Clone, Serialize)]
struct TerminalLine<'a> {
    stream: Stream,
    line: &'a str,
}

pub fn log(app: &AppHandle, stream: Stream, line: &str) {
    let _ = app.emit("terminal", TerminalLine { stream, line });
}

pub struct Finished {
    pub code: Option<i32>,
    pub stdout: Vec<String>,
    pub stderr: Vec<String>,
}

impl Finished {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }

    pub fn error(&self) -> String {
        match self.stderr.iter().rev().find(|l| !l.trim().is_empty()) {
            Some(line) => line.trim().to_string(),
            None => format!(
                "exited with code {}",
                self.code.map_or("unknown".into(), |c| c.to_string())
            ),
        }
    }
}

/// Run a command, streaming output as it appears. `input` is written to stdin,
/// which is then closed so the command can never block on a prompt.
pub async fn stream(
    app: &AppHandle,
    program: &str,
    args: &[String],
    input: Option<String>,
) -> Result<Finished, String> {
    log(app, Stream::Command, &format!("{program} {}", args.join(" ")));

    let mut std_cmd = std::process::Command::new(program);
    query::clean_env(&mut std_cmd);
    if let Some(dir) = std::path::Path::new(program).parent().filter(|d| d.is_absolute()) {
        // Lets scripts such as pnpm find the node binary installed beside them.
        let path = std::env::var_os("PATH").unwrap_or_default();
        let dirs = std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&path));
        if let Ok(path) = std::env::join_paths(dirs) {
            std_cmd.env("PATH", path);
        }
    }
    let mut child = Command::from(std_cmd)
        .args(args)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {program}: {e}"))?;

    let stdin = child.stdin.take();
    let feed = async move {
        if let (Some(mut pipe), Some(text)) = (stdin, input) {
            let _ = pipe.write_all(text.as_bytes()).await;
        }
    };
    let out = child.stdout.take().ok_or("no stdout")?;
    let err = child.stderr.take().ok_or("no stderr")?;
    let (_, stdout, stderr) = tokio::join!(
        feed,
        forward(app, out, Stream::Stdout),
        forward(app, err, Stream::Stderr)
    );
    let status = child.wait().await.map_err(|e| e.to_string())?;
    Ok(Finished {
        code: status.code(),
        stdout,
        stderr,
    })
}

async fn forward(app: &AppHandle, pipe: impl AsyncRead + Unpin, stream: Stream) -> Vec<String> {
    let mut reader = BufReader::new(pipe);
    let (mut lines, mut buf) = (Vec::new(), Vec::new());
    // read_until rather than lines(): output is not guaranteed to be UTF-8.
    while matches!(reader.read_until(b'\n', &mut buf).await, Ok(n) if n > 0) {
        let text = String::from_utf8_lossy(&buf);
        // Progress bars redraw with \r; keep only the final state of the line.
        let line = text.trim_end().rsplit('\r').next().unwrap_or_default().to_string();
        if !line.starts_with(kleansys_helper::RESULT_PREFIX) {
            log(app, stream, &line);
        }
        lines.push(line);
        buf.clear();
    }
    lines
}

const TOOL_SUFFIXES: &[&str] = if cfg!(windows) { &[".exe", ".cmd"] } else { &[""] };

/// Find a developer tool. Desktop launchers do not source shell profiles, so
/// look in the usual per-user locations as well as PATH.
pub fn find_tool(name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Ok(home) = crate::safety::home() {
        dirs.extend([".local/bin", ".local/share/pnpm", ".cargo/bin", "go/bin", ".volta/bin"].map(|d| home.join(d)));
        if let Ok(versions) = std::fs::read_dir(home.join(".nvm/versions/node")) {
            let mut nvm: Vec<PathBuf> = versions.flatten().map(|v| v.path().join("bin")).collect();
            nvm.sort();
            dirs.extend(nvm.into_iter().rev());
        }
    }
    dirs.into_iter()
        .filter(|d| d.is_absolute())
        .flat_map(|d| TOOL_SUFFIXES.iter().map(move |s| d.join(format!("{name}{s}"))))
        .find(|p| p.is_file())
}
