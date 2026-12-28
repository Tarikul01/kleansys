//! Processes, systemd services and autostart entries.

use crate::{fsutil, privileged, safety};
use kleansys_helper::{is_critical_unit, query, validate_unit, PrivAction, ServiceVerb, SYSTEMCTL};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, Signal, System, UpdateKind, Users};
use tauri::{AppHandle, State};

// ----------------------------------------------------------------- processes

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
    let me = nix::unistd::getuid().as_raw();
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
            own: p.user_id().is_some_and(|u| **u == me),
        })
        .collect())
}

/// Resident minus shared pages, as in GNOME System Monitor. The resident size
/// alone counts every shared library again for each process.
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
    if !process.user_id().is_some_and(|u| **u == nix::unistd::getuid().as_raw()) {
        return Err("This process belongs to another user. Use Services to stop system services.".into());
    }
    let signal = match signal {
        KillSignal::Term => Signal::Term,
        KillSignal::Kill => Signal::Kill,
    };
    match process.kill_with(signal) {
        Some(true) => Ok(()),
        _ => Err("The signal could not be delivered.".into()),
    }
}

// ------------------------------------------------------------------ services

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceRow {
    unit: String,
    description: String,
    active: String,
    sub: String,
    /// systemd's unit file state: enabled, disabled, static, masked, ...
    startup: String,
    protected: bool,
}

#[derive(Deserialize)]
struct RawUnit {
    unit: String,
    load: String,
    active: String,
    sub: String,
    description: String,
}

#[derive(Deserialize)]
struct RawUnitFile {
    unit_file: String,
    state: String,
}

#[tauri::command]
pub async fn list_services() -> Result<Vec<ServiceRow>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let units = query::text(
            SYSTEMCTL,
            &["list-units", "--type=service", "--all", "--output=json", "--no-pager"],
        )?;
        let files = query::text(
            SYSTEMCTL,
            &["list-unit-files", "--type=service", "--output=json", "--no-pager"],
        )?;
        merge_services(&units, &files)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn merge_services(units: &str, files: &str) -> Result<Vec<ServiceRow>, String> {
    let units: Vec<RawUnit> = serde_json::from_str(units).map_err(|e| format!("unexpected systemctl output: {e}"))?;
    let files: Vec<RawUnitFile> =
        serde_json::from_str(files).map_err(|e| format!("unexpected systemctl output: {e}"))?;
    let mut startup: HashMap<String, String> = files.into_iter().map(|f| (f.unit_file, f.state)).collect();
    let row = |unit: String, description, active, sub, startup| ServiceRow {
        protected: is_critical_unit(&unit),
        unit,
        description,
        active,
        sub,
        startup,
    };
    let mut rows: Vec<ServiceRow> = units
        .into_iter()
        .filter(|u| u.load != "not-found")
        .map(|u| {
            let state = startup
                .remove(&u.unit)
                .or_else(|| template_of(&u.unit).and_then(|t| startup.get(&t).cloned()))
                .unwrap_or_default();
            row(u.unit, u.description, u.active, u.sub, state)
        })
        .collect();
    // Installed but never loaded, so they can still be started or enabled.
    // Templates (name@.service) and aliases are not units of their own.
    rows.extend(
        startup
            .into_iter()
            .filter(|(u, s)| !u.contains("@.") && s != "alias")
            .map(|(u, s)| row(u, String::new(), "inactive".into(), "dead".into(), s)),
    );
    rows.sort_by(|a, b| a.unit.cmp(&b.unit));
    Ok(rows)
}

fn template_of(unit: &str) -> Option<String> {
    let (name, _) = unit.split_once('@')?;
    Some(format!("{name}@.service"))
}

#[tauri::command]
pub async fn control_service(app: AppHandle, unit: String, verb: ServiceVerb) -> Result<(), String> {
    validate_unit(&unit)?;
    privileged::run(&app, vec![PrivAction::Service { unit, verb }])
        .await
        .pop()
        .unwrap_or(Err("no result".into()))
}

// ----------------------------------------------------------------- autostart

#[derive(Serialize)]
pub struct AutostartEntry {
    file: String,
    name: String,
    comment: String,
    exec: String,
    enabled: bool,
}

fn autostart_dir() -> Result<PathBuf, String> {
    Ok(safety::home()?.join(".config/autostart"))
}

#[tauri::command]
pub async fn list_autostart() -> Result<Vec<AutostartEntry>, String> {
    Ok(fsutil::children(&autostart_dir()?)
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "desktop"))
        .filter_map(|p| parse_entry(&p.file_name()?.to_string_lossy(), &std::fs::read_to_string(p).ok()?))
        .collect())
}

fn parse_entry(file: &str, text: &str) -> Option<AutostartEntry> {
    let keys = desktop_keys(text);
    let get = |k: &str| keys.get(k).cloned().unwrap_or_default();
    if keys.is_empty() {
        return None;
    }
    Some(AutostartEntry {
        name: keys
            .get("Name")
            .cloned()
            .unwrap_or_else(|| file.trim_end_matches(".desktop").to_string()),
        comment: get("Comment"),
        exec: get("Exec"),
        enabled: get("Hidden") != "true" && get("X-GNOME-Autostart-enabled") != "false",
        file: file.to_string(),
    })
}

/// Keys of the main group only; actions have groups with their own Name/Exec.
pub fn desktop_keys(text: &str) -> HashMap<String, String> {
    text.lines()
        .map(str::trim)
        .skip_while(|l| *l != "[Desktop Entry]")
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}

#[tauri::command]
pub async fn set_autostart(file: String, enabled: bool) -> Result<(), String> {
    let is_plain_name = Path::new(&file).file_name().is_some_and(|n| n == file.as_str()) && file.ends_with(".desktop");
    if !is_plain_name {
        return Err("invalid autostart file name".into());
    }
    let path = autostart_dir()?.join(&file);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{file}: {e}"))?;
    let updated = toggle_entry(&text, enabled).ok_or_else(|| format!("{file} has no [Desktop Entry] group"))?;
    // Write a sibling and rename, so a crash cannot leave a truncated entry.
    let tmp = path.with_extension("desktop.kleansys-tmp");
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(updated.as_bytes())?;
        f.set_permissions(std::fs::metadata(&path)?.permissions())?;
        f.sync_all()?;
        std::fs::rename(&tmp, &path)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{file}: {e}")
    })
}

fn toggle_entry(text: &str, enabled: bool) -> Option<String> {
    let mut out = Vec::new();
    let (mut in_main, mut found) = (false, false);
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_main = trimmed == "[Desktop Entry]";
            out.push(line.to_string());
            if in_main && !found {
                found = true;
                out.push(format!("Hidden={}", !enabled));
                out.push(format!("X-GNOME-Autostart-enabled={enabled}"));
            }
            continue;
        }
        let key = trimmed.split('=').next().unwrap_or_default().trim();
        if in_main && matches!(key, "Hidden" | "X-GNOME-Autostart-enabled") {
            continue;
        }
        out.push(line.to_string());
    }
    found.then(|| out.join("\n") + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: &str =
        "[Desktop Entry]\nName=App\nExec=app --x=1\nHidden=false\n\n[Desktop Action New]\nName=Other\nHidden=keep\n";

    #[test]
    fn autostart_round_trip() {
        assert!(parse_entry("a.desktop", ENTRY).unwrap().enabled);
        let off = toggle_entry(ENTRY, false).unwrap();
        let e = parse_entry("a.desktop", &off).unwrap();
        assert!(!e.enabled);
        assert_eq!((e.name.as_str(), e.exec.as_str()), ("App", "app --x=1"));
        assert!(off.contains("Hidden=keep"), "other groups are untouched");
        assert!(
            parse_entry("a.desktop", &toggle_entry(&off, true).unwrap())
                .unwrap()
                .enabled
        );
        assert!(toggle_entry("garbage", true).is_none());
    }

    #[test]
    fn service_merge() {
        let units = r#"[{"unit":"ssh.service","load":"loaded","active":"active","sub":"running","description":"SSH"},
            {"unit":"getty@tty1.service","load":"loaded","active":"active","sub":"running","description":"Getty"},
            {"unit":"gone.service","load":"not-found","active":"inactive","sub":"dead","description":""}]"#;
        let files = r#"[{"unit_file":"ssh.service","state":"enabled","vendor_preset":null},{"unit_file":"getty@.service","state":"enabled"},
            {"unit_file":"cups.service","state":"disabled"},{"unit_file":"sshd.service","state":"alias"}]"#;
        let rows = merge_services(units, files).unwrap();
        let names: Vec<&str> = rows.iter().map(|r| r.unit.as_str()).collect();
        assert_eq!(names, ["cups.service", "getty@tty1.service", "ssh.service"]);
        assert_eq!(rows[1].startup, "enabled");
        assert!(rows[1].protected);
    }
}
