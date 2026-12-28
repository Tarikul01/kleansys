//! The process list, and ending processes.

use crate::fsutil;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind, Users};
use tauri::State;

#[derive(Default)]
pub struct ProcessState(Mutex<Option<(System, Users)>>);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessRow {
    pid: u32,
    name: String,
    command: String,
    user: String,
    /// Percent of one core, as in top.
    cpu: f32,
    /// Memory of its own, without libraries shared with other programs.
    memory: u64,
    /// Identifies this process even if its PID is reused.
    started: u64,
    own: bool,
}

#[tauri::command]
pub async fn list_processes(state: State<'_, ProcessState>) -> Result<Vec<ProcessRow>, String> {
    let mut guard = state.0.lock().map_err(|e| e.to_string())?;
    let (sys, users) = guard.get_or_insert_with(|| (System::new(), Users::new_with_refreshed_list()));
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_cpu()
            .with_memory()
            .without_tasks()
            .with_user(UpdateKind::OnlyIfNotSet)
            .with_cmd(UpdateKind::OnlyIfNotSet),
    );
    let me = fsutil::me();
    Ok(sys
        .processes()
        .values()
        .map(|p| ProcessRow {
            pid: p.pid().as_u32(),
            name: p.name().to_string_lossy().into_owned(),
            command: p
                .cmd()
                .iter()
                .take(12)
                .map(|s| s.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(300)
                .collect(),
            user: p
                .user_id()
                .and_then(|u| users.get_user_by_id(u))
                .map(|u| u.name().to_string())
                .unwrap_or_default(),
            cpu: p.cpu_usage(),
            memory: private_memory(p.pid().as_u32()).unwrap_or_else(|| p.memory()),
            started: p.start_time(),
            own: me.is_some() && p.user_id() == me.as_ref(),
        })
        .collect())
}

/// Windows already reports what a process uses.
#[cfg(windows)]
fn private_memory(_pid: u32) -> Option<u64> {
    None
}

/// Resident minus shared pages, as in GNOME System Monitor. The resident size
/// alone counts every shared library again for each process.
#[cfg(unix)]
pub fn private_memory(pid: u32) -> Option<u64> {
    let statm = std::fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
    let mut pages = statm.split(' ').skip(1).map(|n| n.trim().parse::<u64>());
    let (resident, shared) = (pages.next()?.ok()?, pages.next()?.ok()?);
    let page = nix::unistd::sysconf(nix::unistd::SysconfVar::PAGE_SIZE).ok()??;
    Some(resident.saturating_sub(shared) * page as u64)
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum KillSignal {
    Term,
    Kill,
}

#[tauri::command]
pub async fn signal_process(pid: u32, started: u64, signal: KillSignal) -> Result<(), String> {
    if pid <= 1 || pid == std::process::id() {
        return Err("This process is protected.".into());
    }
    let mut sys = System::new();
    let pid = Pid::from_u32(pid);
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing()
            .with_user(UpdateKind::Always)
            .without_tasks(),
    );
    let process = sys
        .process(pid)
        .filter(|p| p.start_time() == started)
        .ok_or("The process has already exited.")?;
    let me = fsutil::me();
    if me.is_none() || process.user_id() != me.as_ref() {
        return Err("This process belongs to another user. Use Services to stop system services.".into());
    }
    match signal {
        KillSignal::Term if fsutil::ask_to_exit(process) => Ok(()),
        KillSignal::Kill if process.kill() => Ok(()),
        KillSignal::Term if cfg!(windows) => Err("It has no window that can be closed. Use Kill to stop it.".into()),
        _ => Err("The process could not be stopped.".into()),
    }
}
