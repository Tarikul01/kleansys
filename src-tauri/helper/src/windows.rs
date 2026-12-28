//! What KleanSys may do as administrator on Windows.
//!
//! No action carries a path: the elevated side works out what to delete from
//! fixed locations, which it asks Windows for instead of trusting variables
//! that any program of the user could change.

use crate::{query, ServiceVerb};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io::{ErrorKind, Read};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};
use walkdir::WalkDir;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::SystemInformation::{GetSystemDirectoryW, GetSystemWindowsDirectoryW};
use windows::Win32::UI::Shell::{FOLDERID_ProgramData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
use winreg::enums::{RegType, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE};
use winreg::{RegKey, RegValue};

/// Temporary files younger than this may still be needed.
pub const TEMP_IDLE: Duration = Duration::from_secs(24 * 3600);
const RUN_KEYS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
const RUN_KEYS_32: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";
/// The Security log is a record of logins, so it is not offered.
pub const EVENT_LOGS: &[&str] = &["Application", "System", "Setup"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SystemArea {
    WindowsTemp,
    UpdateCache,
    ErrorReports,
    MemoryDumps,
    ServicingLogs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SystemTool {
    OptimizeDrive,
    RepairFiles,
    CleanComponents,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
pub enum PrivAction {
    CleanArea {
        area: SystemArea,
    },
    ClearEventLogs {
        logs: Vec<String>,
    },
    Service {
        unit: String,
        verb: ServiceVerb,
    },
    /// Switch a program that starts for all users on or off.
    SetStartup {
        name: String,
        wow64: bool,
        enabled: bool,
    },
    RunTool {
        tool: SystemTool,
    },
}

impl PrivAction {
    /// Keep only the entries at `keep`; false if the action is all or nothing.
    pub fn retain(&mut self, keep: &HashSet<usize>) -> bool {
        match self {
            Self::ClearEventLogs { logs } => crate::pick(logs, keep),
            _ => return false,
        }
        true
    }

    /// The files it names: never any on Windows.
    pub fn files(&self) -> Option<&[PathBuf]> {
        None
    }
}

// ---------------------------------------------------------------- locations

fn directory(get: unsafe fn(Option<&mut [u16]>) -> u32) -> Result<PathBuf, String> {
    let mut buffer = [0u16; 512];
    // SAFETY: the buffer is valid and its length is passed along with it.
    let length = unsafe { get(Some(&mut buffer)) } as usize;
    if length == 0 || length >= buffer.len() {
        return Err("Windows did not report its folder".into());
    }
    Ok(PathBuf::from(OsString::from_wide(&buffer[..length])))
}

pub fn windows_dir() -> Result<PathBuf, String> {
    directory(GetSystemWindowsDirectoryW)
}

/// A program that belongs to Windows, by its full path.
pub fn system_program(name: &str) -> Result<PathBuf, String> {
    Ok(directory(GetSystemDirectoryW)?.join(name))
}

pub fn program_data() -> Result<PathBuf, String> {
    // SAFETY: Windows allocates the string; it is copied and then freed once.
    unsafe {
        let text = SHGetKnownFolderPath(&FOLDERID_ProgramData, KF_FLAG_DEFAULT, None).map_err(|e| e.to_string())?;
        let path = PathBuf::from(OsString::from_wide(text.as_wide()));
        CoTaskMemFree(Some(text.0 as _));
        Ok(path)
    }
}

// -------------------------------------------------------------------- areas

fn entries(dir: &Path, wanted: impl Fn(&str) -> bool) -> std::io::Result<Vec<PathBuf>> {
    match fs::read_dir(dir) {
        Ok(list) => Ok(list
            .flatten()
            .filter(|e| wanted(&e.file_name().to_string_lossy().to_lowercase()))
            .map(|e| e.path())
            .collect()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e),
    }
}

/// Everything in it has been left alone for `idle`.
pub fn is_idle(path: &Path, idle: Duration) -> bool {
    let Some(cutoff) = SystemTime::now().checked_sub(idle) else {
        return false;
    };
    WalkDir::new(path).follow_links(false).into_iter().all(|entry| {
        entry
            .ok()
            .and_then(|e| e.metadata().ok())
            .is_some_and(|m| m.modified().is_ok_and(|t| t < cutoff) && m.created().map_or(true, |t| t < cutoff))
    })
}

/// What an area holds now. Fails if this user may not look inside.
pub fn area_entries(area: SystemArea) -> Result<Vec<PathBuf>, String> {
    let windows = windows_dir()?;
    let any = |_: &str| true;
    let found = match area {
        SystemArea::WindowsTemp => {
            entries(&windows.join("Temp"), any).map(|l| l.into_iter().filter(|p| is_idle(p, TEMP_IDLE)).collect())
        }
        SystemArea::UpdateCache => entries(&windows.join(r"SoftwareDistribution\Download"), any),
        SystemArea::ErrorReports => {
            let reports = program_data()?.join(r"Microsoft\Windows\WER");
            join(["ReportArchive", "ReportQueue"].map(|d| entries(&reports.join(d), any)))
        }
        SystemArea::MemoryDumps => join([
            entries(&windows, |n| n == "memory.dmp"),
            entries(&windows.join("Minidump"), |n| n.ends_with(".dmp")),
            entries(&windows.join("LiveKernelReports"), |n| n.ends_with(".dmp")),
        ]),
        SystemArea::ServicingLogs => entries(&windows.join(r"Logs\CBS"), |n| n.starts_with("cbspersist_")),
    };
    found.map_err(|e| e.to_string())
}

fn join<const N: usize>(lists: [std::io::Result<Vec<PathBuf>>; N]) -> std::io::Result<Vec<PathBuf>> {
    let mut all = Vec::new();
    for list in lists {
        all.extend(list?);
    }
    Ok(all)
}

fn size(path: &Path) -> u64 {
    WalkDir::new(path)
        .follow_links(false)
        .into_iter()
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

/// Delete a file, link or folder. Links are removed, never followed.
fn remove(path: &Path) -> std::io::Result<()> {
    let kind = fs::symlink_metadata(path)?.file_type();
    if kind.is_symlink() {
        // A link to a folder has to be removed as a folder.
        return fs::remove_dir(path).or_else(|_| fs::remove_file(path));
    }
    if kind.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// Files that a program holds open stay, which is normal here and no error.
fn remove_all(paths: &[PathBuf], log: Log<'_>) -> u64 {
    let (mut freed, mut kept) = (0, 0);
    for path in paths {
        let before = size(path);
        match remove(path) {
            Ok(()) => {
                freed += before;
                log(&format!("removed {}", path.display()));
            }
            Err(e) => {
                freed += before.saturating_sub(size(path));
                kept += 1;
                log(&format!("kept {}: {e}", path.display()));
            }
        }
    }
    if kept > 0 {
        log(&format!("{kept} entries are in use and were kept"));
    }
    freed
}

fn clean_area(area: SystemArea, log: Log<'_>) -> Result<u64, String> {
    if area != SystemArea::UpdateCache {
        return Ok(remove_all(&area_entries(area)?, log));
    }
    let pending = r"SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired";
    if RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(pending).is_ok() {
        return Err("Windows has to restart to finish an update. Restart first, then clean again.".into());
    }
    // Windows Update keeps these files open. It starts again when needed.
    let sc = system_program("sc.exe")?;
    for service in ["wuauserv", "bits"] {
        let _ = query::run(&sc.to_string_lossy(), &["stop", service], Duration::from_secs(30));
    }
    std::thread::sleep(Duration::from_secs(3));
    let freed = remove_all(&area_entries(area)?, log);
    let _ = query::run(&sc.to_string_lossy(), &["start", "wuauserv"], Duration::from_secs(30));
    Ok(freed)
}

// ----------------------------------------------------------------- services

pub fn validate_unit(unit: &str) -> Result<(), String> {
    let valid = (1..=256).contains(&unit.chars().count())
        && !unit.starts_with(['-', '/', '.', ' '])
        && !unit.chars().any(|c| c.is_control() || "\\/\"'<>|*?%".contains(c));
    if valid {
        Ok(())
    } else {
        Err(format!("invalid service name: {unit:?}"))
    }
}

/// Services without which Windows cannot sign in, connect or protect itself.
pub fn is_critical_unit(unit: &str) -> bool {
    const CRITICAL: &[&str] = &[
        "appinfo",
        "appxsvc",
        "bfe",
        "brokerinfrastructure",
        "coremessagingregistrar",
        "cryptsvc",
        "dcomlaunch",
        "deviceinstall",
        "dhcp",
        "dnscache",
        "eventlog",
        "eventsystem",
        "gpsvc",
        "keyiso",
        "lanmanworkstation",
        "lsm",
        "mpssvc",
        "netprofm",
        "nlasvc",
        "nsi",
        "plugplay",
        "power",
        "profsvc",
        "rpceptmapper",
        "rpcss",
        "samss",
        "schedule",
        "securityhealthservice",
        "sense",
        "staterepository",
        "systemeventsbroker",
        "trustedinstaller",
        "usermanager",
        "wcmsvc",
        "wdnissvc",
        "windefend",
        "winmgmt",
        "wlansvc",
        "wscsvc",
    ];
    let lower = unit.to_lowercase();
    // Services of one user carry a suffix, as in UserManager_4f2a1.
    let base = lower.rsplit_once('_').map_or(lower.as_str(), |(b, _)| b);
    CRITICAL.contains(&lower.as_str()) || CRITICAL.contains(&base)
}

fn control_service(unit: &str, verb: ServiceVerb, log: Log<'_>) -> Result<(), String> {
    validate_unit(unit)?;
    if matches!(verb, ServiceVerb::Stop | ServiceVerb::Disable) && is_critical_unit(unit) {
        return Err(format!("{unit} is needed by Windows and is protected"));
    }
    let key = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(format!(r"SYSTEM\CurrentControlSet\Services\{unit}"))
        .map_err(|_| format!("there is no service named {unit}"))?;
    // Drivers live in the same place and must not be touched.
    if key.get_value::<u32, _>("Type").unwrap_or(0) & 0x30 == 0 {
        return Err(format!("{unit} is not a service"));
    }
    let args: &[&str] = match verb {
        ServiceVerb::Start => &["start", unit],
        ServiceVerb::Stop => &["stop", unit],
        ServiceVerb::Enable => &["config", unit, "start=", "auto"],
        // "Manual" lets a program that needs the service still start it.
        ServiceVerb::Disable => &["config", unit, "start=", "demand"],
    };
    let sc = system_program("sc.exe")?;
    let out = query::run(&sc.to_string_lossy(), args, Duration::from_secs(60))?;
    out.stdout.lines().filter(|l| !l.trim().is_empty()).for_each(&mut *log);
    if out.success {
        return Ok(());
    }
    let reason = out.stdout.lines().map(str::trim).rfind(|l| !l.is_empty());
    Err(reason.unwrap_or("Windows refused the change").to_string())
}

// ------------------------------------------------------------------ startup

/// Where Windows remembers whether a startup entry is switched off. Task
/// Manager uses the same place.
pub fn set_approved(root: &RegKey, list: &str, name: &str, enabled: bool) -> Result<(), String> {
    let (key, _) = root
        .create_subkey_with_flags(format!(r"{APPROVED}\{list}"), KEY_READ | KEY_SET_VALUE)
        .map_err(|e| e.to_string())?;
    let mut bytes = vec![0u8; 12];
    bytes[0] = if enabled { 2 } else { 3 };
    let value = RegValue {
        bytes: bytes.into(),
        vtype: RegType::REG_BINARY,
    };
    key.set_raw_value(name, &value).map_err(|e| e.to_string())
}

/// Entries without a record are on; an odd first byte means switched off.
pub fn is_approved(root: &RegKey, list: &str, name: &str) -> bool {
    root.open_subkey(format!(r"{APPROVED}\{list}"))
        .and_then(|k| k.get_raw_value(name))
        .map_or(true, |v| v.bytes.first().is_none_or(|b| b % 2 == 0))
}

fn set_startup(name: &str, wow64: bool, enabled: bool) -> Result<(), String> {
    let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
    let (run, list) = if wow64 {
        (RUN_KEYS_32, "Run32")
    } else {
        (RUN_KEYS, "Run")
    };
    let known = machine.open_subkey(run).is_ok_and(|k| k.get_raw_value(name).is_ok());
    if !known {
        return Err(format!("{name} is not a startup program"));
    }
    set_approved(&machine, list, name, enabled)
}

// -------------------------------------------------------------------- tools

fn tool(tool: SystemTool) -> Result<(PathBuf, Vec<String>), String> {
    let (program, args): (&str, Vec<String>) = match tool {
        SystemTool::OptimizeDrive => {
            let windows = windows_dir()?;
            let drive: String = windows.to_string_lossy().chars().take(2).collect();
            // /O picks what suits the drive: TRIM for an SSD, defragment for a hard disk.
            ("defrag.exe", vec![drive, "/O".into()])
        }
        SystemTool::RepairFiles => ("sfc.exe", vec!["/scannow".into()]),
        SystemTool::CleanComponents => (
            "Dism.exe",
            ["/Online", "/Cleanup-Image", "/StartComponentCleanup"]
                .map(String::from)
                .to_vec(),
        ),
    };
    Ok((system_program(program)?, args))
}

/// Run a program and pass on its output line by line.
fn stream(program: &Path, args: &[String], log: Log<'_>) -> Result<(), String> {
    log(&format!("> {} {}", program.display(), args.join(" ")));
    let mut command = Command::new(program);
    query::clean_env(&mut command);
    let mut child = command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot run {}: {e}", program.display()))?;
    let mut last = String::new();
    if let Some(mut out) = child.stdout.take() {
        let (mut line, mut buffer) = (Vec::new(), [0u8; 4096]);
        while let Ok(n @ 1..) = out.read(&mut buffer) {
            for &byte in &buffer[..n] {
                match byte {
                    // Progress is redrawn with \r.
                    b'\n' | b'\r' => {
                        let text = String::from_utf8_lossy(&line).trim().to_string();
                        line.clear();
                        if !text.is_empty() && text != last {
                            log(&text);
                            last = text;
                        }
                    }
                    0 => {} // sfc writes UTF-16
                    other => line.push(other),
                }
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else if last.is_empty() {
        Err(format!("it stopped with {status}"))
    } else {
        Err(last)
    }
}

// --------------------------------------------------------------------- run

pub type Log<'a> = &'a mut dyn FnMut(&str);

/// Validate and perform one action. Returns the bytes freed, if it frees any.
pub fn perform(action: &PrivAction, log: Log<'_>) -> Result<Option<u64>, String> {
    match action {
        PrivAction::CleanArea { area } => clean_area(*area, log).map(Some),
        PrivAction::ClearEventLogs { logs } => {
            if let Some(bad) = logs.iter().find(|l| !EVENT_LOGS.contains(&l.as_str())) {
                return Err(format!("{bad:?} is not a log that may be cleared"));
            }
            let program = system_program("wevtutil.exe")?;
            for name in logs {
                stream(&program, &["cl".into(), name.clone()], log)?;
            }
            Ok(None)
        }
        PrivAction::Service { unit, verb } => control_service(unit, *verb, log).map(|()| None),
        PrivAction::SetStartup { name, wow64, enabled } => set_startup(name, *wow64, *enabled).map(|()| None),
        PrivAction::RunTool { tool: wanted } => {
            let (program, args) = tool(*wanted)?;
            stream(&program, &args, log).map(|()| None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(action: PrivAction) -> Result<Option<u64>, String> {
        perform(&action, &mut |_| {})
    }

    #[test]
    fn unit_names() {
        for ok in ["Spooler", "wuauserv", "MSSQL$SQLEXPRESS", "Adobe Update Service"] {
            assert!(validate_unit(ok).is_ok(), "{ok}");
        }
        for bad in ["", "-x", "/x", r"..\x", r"a\b", "a\"b", "a\nb"] {
            assert!(validate_unit(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn protected_services_and_unknown_requests_are_refused() {
        for unit in ["RpcSs", "WinDefend", "UserManager_4f2a1"] {
            for verb in [ServiceVerb::Stop, ServiceVerb::Disable] {
                let error = run(PrivAction::Service {
                    unit: unit.into(),
                    verb,
                })
                .unwrap_err();
                assert!(error.contains("protected"), "{error}");
            }
        }
        assert!(!is_critical_unit("Spooler"));
        assert!(run(PrivAction::Service {
            unit: "no-such-service".into(),
            verb: ServiceVerb::Start
        })
        .is_err());
        assert!(run(PrivAction::ClearEventLogs {
            logs: vec!["Security".into()]
        })
        .is_err());
        assert!(run(PrivAction::SetStartup {
            name: "no-such-entry".into(),
            wow64: false,
            enabled: false
        })
        .is_err());
        assert!(serde_json::from_str::<PrivAction>(r#"{"action":"shell","cmd":"dir"}"#).is_err());
        assert!(
            serde_json::from_str::<PrivAction>(r#"{"action":"clean-area","area":"windows-temp","path":"C:\\"}"#)
                .is_err()
        );
    }

    #[test]
    fn locations_come_from_windows() {
        assert!(windows_dir().unwrap().is_dir());
        assert!(program_data().unwrap().is_absolute());
        assert!(system_program("sc.exe").unwrap().starts_with(windows_dir().unwrap()));
    }

    #[test]
    #[ignore = "deletes real files; run only on a throwaway system"]
    fn error_reports_are_removed_and_counted() {
        let archive = program_data().unwrap().join(r"Microsoft\Windows\WER\ReportArchive");
        let report = archive.join("KleanSysTest_1");
        let beside = program_data().unwrap().join(r"Microsoft\Windows\WER\keep.txt");
        fs::create_dir_all(&report).unwrap();
        fs::write(report.join("Report.wer"), vec![0u8; 5000]).unwrap();
        fs::write(&beside, "x").unwrap();
        let freed = run(PrivAction::CleanArea {
            area: SystemArea::ErrorReports,
        })
        .unwrap();
        assert!(freed.unwrap() >= 5000);
        assert!(!report.exists() && archive.exists() && beside.exists());
        fs::remove_file(beside).unwrap();
    }

    #[test]
    #[ignore = "deletes real files; run only on a throwaway system"]
    fn new_temporary_files_stay() {
        let new = windows_dir().unwrap().join(r"Temp\kleansys-test.tmp");
        fs::create_dir_all(new.parent().unwrap()).unwrap();
        fs::write(&new, "x").unwrap();
        run(PrivAction::CleanArea {
            area: SystemArea::WindowsTemp,
        })
        .unwrap();
        assert!(new.exists());
        fs::remove_file(new).unwrap();
    }

    #[test]
    fn startup_records() {
        let root = RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
        let name = "KleanSysTest";
        assert!(is_approved(&root, "Run", name));
        set_approved(&root, "Run", name, false).unwrap();
        assert!(!is_approved(&root, "Run", name));
        set_approved(&root, "Run", name, true).unwrap();
        assert!(is_approved(&root, "Run", name));
        let key = root
            .open_subkey_with_flags(format!(r"{APPROVED}\Run"), KEY_SET_VALUE)
            .unwrap();
        key.delete_value(name).unwrap();
    }
}
