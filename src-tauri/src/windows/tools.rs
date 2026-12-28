//! The "Speed up" page: things Windows can do to run better, and settings that
//! make a slow computer feel faster.

use crate::{privileged, safety};
use kleansys_helper::{query, system_program, windows_dir, PrivAction, SystemTool};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tauri::AppHandle;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, SystemParametersInfoW, HWND_BROADCAST, SMTO_ABORTIFHUNG, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE,
    SPI_GETCLIENTAREAANIMATION, SPI_SETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WM_SETTINGCHANGE,
};
use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

const PERSONALIZE: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const TRANSPARENCY: &str = "EnableTransparency";

#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct PowerPlan {
    id: String,
    name: String,
    active: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Performance {
    plans: Vec<PowerPlan>,
    transparency: bool,
    animations: bool,
}

#[tauri::command]
pub async fn performance() -> Result<Performance, String> {
    tauri::async_runtime::spawn_blocking(|| Performance {
        // Some computers have no choice of plans; the rest still works.
        plans: power_plans().unwrap_or_default(),
        transparency: transparency(),
        animations: animations(),
    })
    .await
    .map_err(|e| e.to_string())
}

fn powercfg(args: &[&str]) -> Result<String, String> {
    let program = system_program("powercfg.exe")?;
    query::text(&program.to_string_lossy(), args)
}

fn power_plans() -> Result<Vec<PowerPlan>, String> {
    Ok(parse_plans(&powercfg(&["/list"])?))
}

/// `Power Scheme GUID: 381b4222-…  (Balanced) *`; the words are translated, the
/// id, the brackets and the star are not.
fn parse_plans(out: &str) -> Vec<PowerPlan> {
    out.lines()
        .filter_map(|line| {
            let id = line.split_whitespace().find(|w| is_guid(w))?;
            let (_, rest) = line.split_once('(')?;
            let (name, rest) = rest.rsplit_once(')')?;
            Some(PowerPlan {
                id: id.to_lowercase(),
                name: name.trim().to_string(),
                active: rest.contains('*'),
            })
        })
        .collect()
}

fn is_guid(text: &str) -> bool {
    let lengths: Vec<usize> = text.split('-').map(str::len).collect();
    lengths == [8, 4, 4, 4, 12] && text.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit())
}

#[tauri::command]
pub async fn set_power_plan(id: String) -> Result<(), String> {
    if !is_guid(&id) {
        return Err("unknown power plan".into());
    }
    tauri::async_runtime::spawn_blocking(move || powercfg(&["/setactive", &id]).map(|_| ()))
        .await
        .map_err(|e| e.to_string())?
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    Transparency,
    Animations,
}

#[tauri::command]
pub async fn set_effect(effect: Effect, enabled: bool) -> Result<(), String> {
    match effect {
        Effect::Transparency => set_transparency(enabled),
        Effect::Animations => set_animations(enabled),
    }
}

fn transparency() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(PERSONALIZE)
        .and_then(|k| k.get_value::<u32, _>(TRANSPARENCY))
        .map_or(true, |v| v != 0)
}

fn set_transparency(enabled: bool) -> Result<(), String> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(PERSONALIZE)
        .map_err(|e| e.to_string())?;
    key.set_value(TRANSPARENCY, &u32::from(enabled))
        .map_err(|e| e.to_string())?;
    // SAFETY: the text lives as long as the program; hung windows are skipped.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST as HWND,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(w!("ImmersiveColorSet").as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            200,
            None,
        );
    }
    Ok(())
}

fn animations() -> bool {
    let mut on = 1i32;
    // SAFETY: Windows writes one BOOL to the given place.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut on as *mut i32).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_err() || on != 0
}

fn set_animations(enabled: bool) -> Result<(), String> {
    // SAFETY: for this setting the pointer carries the value itself.
    unsafe {
        SystemParametersInfoW(
            SPI_SETCLIENTAREAANIMATION,
            0,
            Some(usize::from(enabled) as *mut _),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    }
    .map_err(|e| e.message())
}

#[tauri::command]
pub async fn flush_dns() -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(|| {
        let program = system_program("ipconfig.exe")?;
        query::run(&program.to_string_lossy(), &["/flushdns"], Duration::from_secs(20)).and_then(|o| {
            if o.success {
                Ok(())
            } else {
                Err("Windows did not clear the DNS cache".into())
            }
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Maintenance that needs an administrator. Output goes to the terminal drawer.
#[tauri::command]
pub async fn run_tool(app: AppHandle, tool: SystemTool) -> Result<(), String> {
    privileged::run(&app, vec![PrivAction::RunTool { tool }])
        .await
        .pop()
        .unwrap_or(Err("no result".into()))
        .map(|_| ())
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum SettingsPage {
    Storage,
    Update,
    Startup,
}

#[tauri::command]
pub async fn open_settings(page: SettingsPage) -> Result<(), String> {
    let address = match page {
        SettingsPage::Storage => "ms-settings:storagesense",
        SettingsPage::Update => "ms-settings:windowsupdate",
        SettingsPage::Startup => "ms-settings:startupapps",
    };
    std::process::Command::new(windows_dir()?.join("explorer.exe"))
        .arg(address)
        .current_dir(safety::home()?)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_power_plans_in_any_language() {
        let out = "\r\nExisting Power Schemes (* Active)\r\n-----------------------------------\r\n\
            Power Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2e  (Balanced) *\r\n\
            GUID des Energieschemas: 8C5E7FDA-e8bf-4a96-9a85-a6e23a8c635c  (Hoechstleistung (neu))\r\n";
        let plans = parse_plans(out);
        assert_eq!(plans.len(), 2);
        assert!(plans[0].active && plans[0].name == "Balanced");
        assert!(!plans[1].active && plans[1].name == "Hoechstleistung (neu)");
        assert_eq!(plans[1].id, "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c");
        assert!(!is_guid("/import") && !is_guid("381b4222-f694-41f0-9685-ff5bb260df2g"));
    }

    #[test]
    fn effects_can_be_switched() {
        for on in [false, true] {
            set_transparency(on).unwrap();
            assert_eq!(transparency(), on);
        }
    }
}
