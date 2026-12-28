//! Windows services, and programs that start when the user signs in.

use crate::{fsutil, privileged, safety};
use kleansys_helper::{is_approved, is_critical_unit, set_approved, validate_unit, PrivAction, ServiceVerb};
use serde::Serialize;
use std::path::PathBuf;
use tauri::AppHandle;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::ERROR_MORE_DATA;
use windows::Win32::System::Services::{
    CloseServiceHandle, EnumServicesStatusExW, OpenSCManagerW, ENUM_SERVICE_STATUS_PROCESSW, SC_ENUM_PROCESS_INFO,
    SC_MANAGER_ENUMERATE_SERVICE, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATE_ALL, SERVICE_STOPPED,
    SERVICE_STOP_PENDING, SERVICE_WIN32,
};
use windows::Win32::UI::Shell::SHLoadIndirectString;
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use winreg::RegKey;

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ServiceRow {
    unit: String,
    description: String,
    /// In the words the interface knows from systemd: active, inactive, activating.
    active: String,
    sub: String,
    startup: String,
    protected: bool,
}

#[tauri::command]
pub async fn list_services() -> Result<Vec<ServiceRow>, String> {
    tauri::async_runtime::spawn_blocking(services)
        .await
        .map_err(|e| e.to_string())?
}

fn services() -> Result<Vec<ServiceRow>, String> {
    let root = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"SYSTEM\CurrentControlSet\Services")
        .map_err(|e| e.to_string())?;
    let mut rows: Vec<ServiceRow> = enumerate()?
        .into_iter()
        .map(|(unit, title, state)| {
            let key = root.open_subkey(&unit).ok();
            let start = key.as_ref().and_then(|k| k.get_value::<u32, _>("Start").ok());
            let text = key
                .and_then(|k| k.get_value::<String, _>("Description").ok())
                .map(|d| resolve_text(&d))
                .filter(|d| !d.is_empty() && !d.starts_with('@'));
            let (active, sub) = match state {
                s if s == SERVICE_RUNNING.0 => ("active", "running"),
                s if s == SERVICE_START_PENDING.0 => ("activating", "starting"),
                s if s == SERVICE_STOP_PENDING.0 => ("inactive", "stopping"),
                s if s == SERVICE_STOPPED.0 => ("inactive", "stopped"),
                _ => ("inactive", "paused"),
            };
            // The same words as systemd, so that the switch works alike.
            // "Manual" can be started any time, only "disabled" cannot.
            let startup = match start {
                Some(0..=2) => "enabled",
                Some(3) => "disabled",
                Some(4) => "masked",
                _ => "",
            };
            ServiceRow {
                protected: is_critical_unit(&unit),
                description: text.map_or_else(|| title.clone(), |t| format!("{title}: {t}")),
                unit,
                active: active.into(),
                sub: sub.into(),
                startup: startup.into(),
            }
        })
        .collect();
    rows.sort_by_key(|r| r.unit.to_lowercase());
    Ok(rows)
}

/// Name, title and state of every service.
fn enumerate() -> Result<Vec<(String, String, u32)>, String> {
    let mut found = Vec::new();
    // SAFETY: Windows fills the buffer with records whose strings point into the
    // same buffer; they are copied before it is reused. The handle is closed once.
    unsafe {
        let manager =
            OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ENUMERATE_SERVICE).map_err(|e| e.message())?;
        // u64 keeps the records aligned.
        let mut buffer = vec![0u64; 32 * 1024];
        let mut resume = 0u32;
        let outcome = loop {
            let (mut needed, mut count) = (0u32, 0u32);
            let bytes = std::slice::from_raw_parts_mut(buffer.as_mut_ptr().cast::<u8>(), buffer.len() * 8);
            let result = EnumServicesStatusExW(
                manager,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_STATE_ALL,
                Some(bytes),
                &mut needed,
                &mut count,
                Some(&mut resume),
                PCWSTR::null(),
            );
            let records =
                std::slice::from_raw_parts(buffer.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(), count as usize);
            for r in records {
                found.push((
                    r.lpServiceName.to_string().unwrap_or_default(),
                    r.lpDisplayName.to_string().unwrap_or_default(),
                    r.ServiceStatusProcess.dwCurrentState.0,
                ));
            }
            match result {
                Ok(()) => break Ok(()),
                Err(e) if e.code() == ERROR_MORE_DATA.to_hresult() && count > 0 => {}
                Err(e) => break Err(e.message()),
            }
        };
        let _ = CloseServiceHandle(manager);
        outcome?;
    }
    Ok(found)
}

/// Texts such as `@%SystemRoot%\system32\spoolsv.exe,-2` name a translation.
fn resolve_text(text: &str) -> String {
    if !text.starts_with('@') {
        return text.to_string();
    }
    let mut buffer = [0u16; 1024];
    // SAFETY: the buffer is valid for its whole length, and the result ends with 0.
    match unsafe { SHLoadIndirectString(&HSTRING::from(text), &mut buffer, None) } {
        Ok(()) => String::from_utf16_lossy(buffer.split(|&c| c == 0).next().unwrap_or_default()),
        Err(_) => String::new(),
    }
}

#[tauri::command]
pub async fn control_service(app: AppHandle, unit: String, verb: ServiceVerb) -> Result<(), String> {
    validate_unit(&unit)?;
    privileged::run(&app, vec![PrivAction::Service { unit, verb }])
        .await
        .pop()
        .unwrap_or(Err("no result".into()))
        .map(|_| ())
}

// ------------------------------------------------------------------ startup

#[derive(Serialize, Debug)]
pub struct AutostartEntry {
    /// `area|name`; see [`Area`].
    file: String,
    name: String,
    comment: String,
    exec: String,
    enabled: bool,
}

/// Places that Windows starts programs from.
struct Area {
    id: &'static str,
    /// List in the registry that records what is switched off.
    list: &'static str,
    run: &'static str,
    comment: &'static str,
    all_users: bool,
}

const AREAS: &[Area] = &[
    Area {
        id: "user",
        list: "Run",
        run: r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run",
        comment: "Starts when you sign in",
        all_users: false,
    },
    Area {
        id: "all",
        list: "Run",
        run: r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run",
        comment: "Starts for all users. Changing it needs administrator rights",
        all_users: true,
    },
    Area {
        id: "all32",
        list: "Run32",
        run: r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run",
        comment: "Starts for all users. Changing it needs administrator rights",
        all_users: true,
    },
];
const FOLDER: &str = "folder";

impl Area {
    fn root(&self) -> RegKey {
        RegKey::predef(if self.all_users {
            HKEY_LOCAL_MACHINE
        } else {
            HKEY_CURRENT_USER
        })
    }
}

fn startup_folder() -> Result<PathBuf, String> {
    let menu = "AppData/Roaming/Microsoft/Windows/Start Menu/Programs/Startup";
    Ok(fsutil::under(&safety::home()?, menu))
}

#[tauri::command]
pub async fn list_autostart() -> Result<Vec<AutostartEntry>, String> {
    let mut entries = Vec::new();
    for area in AREAS {
        let root = area.root();
        let Ok(run) = root.open_subkey(area.run) else { continue };
        for (name, value) in run.enum_values().flatten() {
            if name.is_empty() {
                continue;
            }
            entries.push(AutostartEntry {
                file: format!("{}|{name}", area.id),
                comment: area.comment.into(),
                exec: value.to_string(),
                enabled: is_approved(&root, area.list, &name),
                name,
            });
        }
    }
    let user = RegKey::predef(HKEY_CURRENT_USER);
    for path in fsutil::children(&startup_folder()?) {
        let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if file.eq_ignore_ascii_case("desktop.ini") {
            continue;
        }
        entries.push(AutostartEntry {
            name: path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            comment: "In your Startup folder".into(),
            exec: path.display().to_string(),
            enabled: is_approved(&user, "StartupFolder", &file),
            file: format!("{FOLDER}|{file}"),
        });
    }
    entries.sort_by_key(|e| e.name.to_lowercase());
    Ok(entries)
}

#[tauri::command]
pub async fn set_autostart(app: AppHandle, file: String, enabled: bool) -> Result<(), String> {
    match switch(&file, enabled)? {
        None => Ok(()),
        Some(action) => privileged::run(&app, vec![action])
            .await
            .pop()
            .unwrap_or(Err("no result".into()))
            .map(|_| ()),
    }
}

/// Switches an entry of this user; for all users, returns the action to run.
fn switch(file: &str, enabled: bool) -> Result<Option<PrivAction>, String> {
    let (id, name) = file.split_once('|').ok_or("unknown startup entry")?;
    let user = RegKey::predef(HKEY_CURRENT_USER);
    if id == FOLDER {
        let known = fsutil::children(&startup_folder()?);
        if !known
            .iter()
            .any(|p| p.file_name().is_some_and(|n| n.to_string_lossy() == name))
        {
            return Err("that program is no longer in the Startup folder".into());
        }
        return set_approved(&user, "StartupFolder", name, enabled).map(|()| None);
    }
    let area = AREAS.iter().find(|a| a.id == id).ok_or("unknown startup entry")?;
    if area.all_users {
        return Ok(Some(PrivAction::SetStartup {
            name: name.to_string(),
            wow64: area.list == "Run32",
            enabled,
        }));
    }
    if !user.open_subkey(area.run).is_ok_and(|k| k.get_raw_value(name).is_ok()) {
        return Err("that program no longer starts by itself".into());
    }
    set_approved(&user, area.list, name, enabled).map(|()| None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_services() {
        let rows = services().unwrap();
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|r| !r.unit.is_empty() && !r.sub.is_empty()));
        let rpc = rows.iter().find(|r| r.unit.eq_ignore_ascii_case("RpcSs")).unwrap();
        assert!(rpc.protected, "{rpc:?}");
    }

    #[test]
    fn startup_programs_can_be_switched() {
        let user = RegKey::predef(HKEY_CURRENT_USER);
        let (run, _) = user.create_subkey(AREAS[0].run).unwrap();
        run.set_value("KleanSysTest2", &r"C:\x\app.exe --tray").unwrap();
        let entry = || {
            let list = tauri::async_runtime::block_on(list_autostart()).unwrap();
            list.into_iter().find(|e| e.file == "user|KleanSysTest2").unwrap()
        };
        assert!(entry().enabled && entry().exec.contains("app.exe"));
        assert_eq!(switch("user|KleanSysTest2", false), Ok(None));
        assert!(!entry().enabled);
        switch("user|KleanSysTest2", true).unwrap();
        assert!(entry().enabled);
        run.delete_value("KleanSysTest2").unwrap();
        assert!(switch("user|KleanSysTest2", false).is_err());
        assert!(switch("nowhere|x", false).is_err() && switch("x", false).is_err());
        assert!(matches!(
            switch("all32|x", false),
            Ok(Some(PrivAction::SetStartup { wow64: true, .. }))
        ));
    }
}
