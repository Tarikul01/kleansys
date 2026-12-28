//! Bridges the app to administrator rights on Windows.
//!
//! The app starts itself once more through the User Account Control prompt. The
//! two talk over a named pipe: typed actions go in, output and results come
//! back. The elevated side validates every action itself and then exits.

use crate::runner::{self, Stream};
use kleansys_helper::{perform, ActionResult, PrivAction, RESULT_PREFIX};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::time::Duration;
use tauri::AppHandle;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};

/// Started by this app only, never by hand.
pub const ELEVATED_FLAG: &str = "--elevated";
const PIPE_PREFIX: &str = r"\\.\pipe\kleansys-";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_REQUEST: u64 = 1024 * 1024;

/// A program that Windows started for us.
pub struct Started(HANDLE);

// SAFETY: a process handle may be used from any thread.
unsafe impl Send for Started {}

impl Started {
    /// Wait for it to exit; false if it still runs after `limit`.
    pub fn wait(&self, limit: Duration) -> bool {
        // SAFETY: the handle stays open until drop.
        unsafe { WaitForSingleObject(self.0, limit.as_millis() as u32) == WAIT_OBJECT_0 }
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        // SAFETY: closed exactly once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Start a program the way Explorer does, which can show the UAC prompt.
/// Blocks while the prompt is open.
pub fn shell_start(program: &Path, args: &str, as_admin: bool) -> Result<Started, String> {
    let (file, args) = (HSTRING::from(program), HSTRING::from(args));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: if as_admin { w!("runas") } else { w!("open") },
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: if as_admin { SW_HIDE.0 } else { SW_SHOWNORMAL.0 },
        ..Default::default()
    };
    // SAFETY: the strings outlive the call and the structure is filled in as documented.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        ShellExecuteExW(&mut info).map_err(|e| {
            if e.code() == ERROR_CANCELLED.to_hresult() {
                "you did not allow it".to_string()
            } else {
                format!("cannot start {}: {}", program.display(), e.message())
            }
        })?;
    }
    if info.hProcess.is_invalid() {
        return Err(format!("cannot follow {}", program.display()));
    }
    Ok(Started(info.hProcess))
}

/// Run actions as administrator; one result per action, in order. A number is
/// what the elevated side measured as freed.
pub async fn run(app: &AppHandle, actions: Vec<PrivAction>) -> Vec<Result<Option<u64>, String>> {
    if actions.is_empty() {
        return vec![];
    }
    let log = |line: &str| {
        let stream = if line.starts_with("> ") {
            Stream::Command
        } else {
            Stream::Stdout
        };
        runner::log(app, stream, line.trim_start_matches("> "));
    };
    match request(&actions, start_elevated, log).await {
        Ok(results) => results,
        Err(e) => vec![Err(e); actions.len()],
    }
}

fn start_elevated(pipe: &str) -> Result<Started, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    shell_start(&me, &format!("{ELEVATED_FLAG} {pipe}"), true)
}

async fn request<S: Send + 'static>(
    actions: &[PrivAction],
    start: impl FnOnce(&str) -> Result<S, String> + Send + 'static,
    mut log: impl FnMut(&str),
) -> Result<Vec<Result<Option<u64>, String>>, String> {
    let request = serde_json::to_string(actions).map_err(|e| e.to_string())? + "\n";
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let name = format!("{PIPE_PREFIX}{}-{unique}", std::process::id());
    let server = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&name)
        .map_err(|e| format!("cannot open a pipe: {e}"))?;

    let pipe = name.clone();
    // Held until the end; dropping it does not stop the program.
    let _started = tauri::async_runtime::spawn_blocking(move || start(&pipe))
        .await
        .map_err(|e| e.to_string())??;
    tokio::time::timeout(CONNECT_TIMEOUT, server.connect())
        .await
        .map_err(|_| "the administrator part did not start")?
        .map_err(|e| e.to_string())?;
    exchange(server, &request, actions.len(), &mut log).await
}

async fn exchange(
    mut server: NamedPipeServer,
    request: &str,
    count: usize,
    log: &mut impl FnMut(&str),
) -> Result<Vec<Result<Option<u64>, String>>, String> {
    server.write_all(request.as_bytes()).await.map_err(|e| e.to_string())?;
    let mut results = vec![Err("it was stopped before it finished".to_string()); count];
    let mut lines = tokio::io::BufReader::new(server).lines();
    // The pipe ends with an error once the other side has exited.
    while let Ok(Some(line)) = lines.next_line().await {
        let Some(json) = line.strip_prefix(RESULT_PREFIX) else {
            log(&line);
            continue;
        };
        if let Ok(r) = serde_json::from_str::<ActionResult>(json) {
            if let Some(slot) = results.get_mut(r.index) {
                *slot = if r.ok { Ok(r.freed) } else { Err(r.message) };
            }
        }
    }
    Ok(results)
}

/// The elevated side. Returns the exit code.
pub fn serve(pipe: &str) -> i32 {
    match serve_pipe(pipe) {
        Ok(()) => 0,
        Err(_) => 1, // nobody is left to tell
    }
}

fn serve_pipe(name: &str) -> Result<(), String> {
    let id = name.strip_prefix(PIPE_PREFIX).ok_or("not our pipe")?;
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
        return Err("not our pipe".into());
    }
    let pipe = OpenOptions::new()
        .read(true)
        .write(true)
        .open(name)
        .map_err(|e| e.to_string())?;
    let mut out = pipe.try_clone().map_err(|e| e.to_string())?;
    let mut request = String::new();
    BufReader::new(std::io::Read::take(pipe, MAX_REQUEST))
        .read_line(&mut request)
        .map_err(|e| e.to_string())?;
    let actions: Vec<PrivAction> = serde_json::from_str(&request).map_err(|e| e.to_string())?;
    for (index, action) in actions.iter().enumerate() {
        let outcome = perform(action, &mut |line| send(&mut out, line));
        let result = ActionResult {
            index,
            ok: outcome.is_ok(),
            freed: outcome.as_ref().ok().copied().flatten(),
            message: outcome.err().unwrap_or_default(),
        };
        let json = serde_json::to_string(&result).map_err(|e| e.to_string())?;
        send(&mut out, &format!("{RESULT_PREFIX}{json}"));
    }
    let _ = out.flush();
    // Unread output is lost when a pipe closes, so wait until it was read.
    let _ = out.sync_all();
    Ok(())
}

/// Losing the app does not stop work that is already under way.
fn send(out: &mut File, line: &str) {
    let _ = out.write_all(format!("{line}\n").as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use kleansys_helper::{ServiceVerb, SystemArea};

    #[test]
    #[ignore = "deletes real files; run only on a throwaway system"]
    fn actions_go_through_the_pipe_and_results_come_back() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let actions = [
            PrivAction::CleanArea {
                area: SystemArea::ServicingLogs,
            },
            PrivAction::Service {
                unit: "RpcSs".into(),
                verb: ServiceVerb::Stop,
            },
            PrivAction::ClearEventLogs {
                logs: vec!["Security".into()],
            },
        ];
        let logs = kleansys_helper::windows_dir().unwrap().join(r"Logs\CBS");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("CbsPersist_1.log"), vec![0u8; 6000]).unwrap();
        if !logs.join("CBS.log").exists() {
            std::fs::write(logs.join("CBS.log"), "current").unwrap();
        }
        let start = |pipe: &str| {
            let pipe = pipe.to_string();
            Ok(std::thread::spawn(move || serve(&pipe)))
        };
        let mut output = Vec::new();
        let results = runtime
            .block_on(request(&actions, start, |l| output.push(l.to_string())))
            .unwrap();
        assert!(matches!(results[0], Ok(Some(6000..))), "{:?}", results[0]);
        assert!(results[1].as_ref().is_err_and(|e| e.contains("protected")));
        assert!(results[2].is_err());
        assert!(output.iter().any(|l| l.contains("CbsPersist_1.log")), "{output:?}");
        assert!(logs.join("CBS.log").exists() && !logs.join("CbsPersist_1.log").exists());
    }

    #[test]
    fn a_refused_prompt_is_reported() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let refuse = |_: &str| Err::<(), _>("you did not allow it".to_string());
        let error = runtime.block_on(request(&[], refuse, |_| {})).unwrap_err();
        assert_eq!(error, "you did not allow it");
    }

    #[test]
    fn only_our_pipes_are_served() {
        for bad in [
            r"\\.\pipe\other",
            r"\\server\pipe\kleansys-1",
            r"\\.\pipe\kleansys-..\x",
            "",
        ] {
            assert!(serve_pipe(bad).is_err_and(|e| e == "not our pipe"), "{bad}");
        }
    }
}
