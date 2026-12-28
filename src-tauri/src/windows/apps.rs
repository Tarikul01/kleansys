//! Installed programs on Windows: what they use, and removing them completely.
//!
//! As with the cleaner, paths stay in the backend. The frontend gets a plan
//! that lists what would go, and answers with the numbers of the ticked parts.
//! Desktop programs are removed by their own uninstaller, Store apps by Windows.

use crate::cleaner::{self, Action, PartView, Target};
use crate::privileged::shell_start;
use crate::runner::{self, Stream};
use crate::{fsutil, safety};
use kleansys_helper::{query, system_program, windows_dir};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use tauri::{AppHandle, State};
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use winreg::RegKey;

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
const UNINSTALL_32: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";
/// How long the user may take to click through an uninstaller.
const UNINSTALLER_LIMIT: Duration = Duration::from_secs(20 * 60);
/// Many uninstallers continue in a copy of themselves after the first exits.
const AFTERWARDS: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Desktop,
    Store,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    App,
    /// Part of Windows.
    System,
    /// Runtimes and drivers that other programs need.
    Command,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppView {
    id: String,
    name: String,
    summary: String,
    version: String,
    source: Source,
    kind: Kind,
    size: u64,
    /// Settings, caches and data in the user's folder.
    data: u64,
    /// Why it cannot be uninstalled here.
    locked: Option<String>,
}

#[derive(Debug, Clone)]
enum Removal {
    /// Registry key that disappears once the program is gone, and its command.
    Uninstaller {
        all_users: bool,
        key: String,
        program: PathBuf,
        args: String,
    },
    Store {
        package: String,
    },
}

#[derive(Debug, Clone)]
struct App {
    view: AppView,
    publisher: String,
    /// Folder it is installed in, if that belongs to it alone.
    folder: Option<PathBuf>,
    /// Names under which it may keep files.
    names: Vec<String>,
    removal: Removal,
}

struct Plan {
    app: App,
    related: Vec<Related>,
}

#[derive(Debug, Clone)]
struct Related {
    kind: &'static str,
    target: Target,
}

#[derive(Default)]
pub struct AppsState {
    apps: Mutex<Vec<App>>,
    plan: Mutex<Option<Plan>>,
    usage: Mutex<Option<System>>,
    busy: tokio::sync::Mutex<()>,
}

// ---------------------------------------------------------------- inventory

fn registry(all_users: bool) -> RegKey {
    RegKey::predef(if all_users {
        HKEY_LOCAL_MACHINE
    } else {
        HKEY_CURRENT_USER
    })
}

fn inventory() -> Vec<App> {
    let mut apps: Vec<App> = Vec::new();
    for (area, all_users, path) in [
        ("user", false, UNINSTALL),
        ("all", true, UNINSTALL),
        ("all32", true, UNINSTALL_32),
    ] {
        let Ok(list) = registry(all_users).open_subkey(path) else {
            continue;
        };
        for name in list.enum_keys().flatten() {
            let Ok(key) = list.open_subkey(&name) else { continue };
            let text = |v: &str| key.get_value::<String, _>(v).unwrap_or_default().trim().to_string();
            let number = |v: &str| key.get_value::<u32, _>(v).unwrap_or(0);
            let entry = Entry {
                id: format!("{area}:{name}"),
                all_users,
                key: format!(r"{path}\{name}"),
                product: name,
                name: text("DisplayName"),
                version: text("DisplayVersion"),
                publisher: text("Publisher"),
                command: text("UninstallString"),
                location: text("InstallLocation"),
                icon: text("DisplayIcon"),
                size: u64::from(number("EstimatedSize")) * 1024,
                msi: number("WindowsInstaller") == 1,
                hidden: number("SystemComponent") == 1 || !text("ParentKeyName").is_empty(),
            };
            if let Some(app) = entry.into_app() {
                // Some installers register for the user and for the computer.
                let same = |a: &App| a.view.name == app.view.name && a.view.version == app.view.version;
                if !apps.iter().any(same) {
                    apps.push(app);
                }
            }
        }
    }
    // Without PowerShell everything else is still worth showing.
    apps.extend(store_apps().unwrap_or_default());
    apps.sort_by_key(|a| a.view.name.to_lowercase());
    apps
}

struct Entry {
    id: String,
    all_users: bool,
    key: String,
    product: String,
    name: String,
    version: String,
    publisher: String,
    command: String,
    location: String,
    icon: String,
    size: u64,
    msi: bool,
    hidden: bool,
}

impl Entry {
    fn into_app(self) -> Option<App> {
        if self.hidden || self.name.is_empty() {
            return None;
        }
        let (program, args) = if self.msi && self.product.starts_with('{') {
            (system_program("msiexec.exe").ok()?, format!("/x{}", self.product))
        } else {
            split_command(&self.command, |p| p.is_file())?
        };
        let (kind, locked) = protection(&self.name);
        let folder = [
            PathBuf::from(self.location.trim_matches('"')),
            parent_of(&self.icon),
            parent_of(&program.to_string_lossy()),
        ]
        .into_iter()
        .find(|p| is_own_folder(p));
        let mut names = vec![base_name(&self.name)];
        names.extend(
            folder
                .as_ref()
                .and_then(|f| Some(f.file_name()?.to_string_lossy().to_lowercase())),
        );
        names.dedup();
        Some(App {
            view: AppView {
                id: self.id,
                name: self.name,
                summary: self.publisher.clone(),
                version: self.version,
                source: Source::Desktop,
                kind,
                size: self.size,
                data: 0,
                locked: locked.map(String::from),
            },
            publisher: self.publisher,
            folder,
            names: names.into_iter().filter(|n| is_specific(n)).collect(),
            removal: Removal::Uninstaller {
                all_users: self.all_users,
                key: self.key,
                program,
                args,
            },
        })
    }
}

/// Program and arguments of a command line. Unquoted paths with spaces are
/// common, so try each `.exe` until one is a file.
fn split_command(command: &str, is_file: impl Fn(&Path) -> bool) -> Option<(PathBuf, String)> {
    let command = command.trim();
    if let Some(rest) = command.strip_prefix('"') {
        let (program, args) = rest.split_once('"')?;
        let program = PathBuf::from(program);
        return (program.is_absolute() && is_file(&program)).then(|| (program, args.trim().to_string()));
    }
    if command.to_lowercase().starts_with("msiexec") {
        let args = command.split_once(' ')?.1.trim();
        // "/I" opens a dialog that also offers repair; "/X" uninstalls.
        let product = args
            .get(2..)
            .filter(|_| args.get(..2).is_some_and(|a| a.eq_ignore_ascii_case("/i")));
        let args = product.map_or_else(|| args.to_string(), |p| format!("/x{p}"));
        return Some((system_program("msiexec.exe").ok()?, args));
    }
    let lower = command.to_ascii_lowercase();
    lower.match_indices(".exe").find_map(|(at, _)| {
        let (program, args) = command.split_at(at + 4);
        let program = PathBuf::from(program);
        (program.is_absolute() && is_file(&program)).then(|| (program, args.trim().to_string()))
    })
}

fn parent_of(file: &str) -> PathBuf {
    // Icons look like "C:\App\app.exe",0
    let file = file.rsplit_once(',').map_or(file, |(f, _)| f);
    Path::new(file.trim().trim_matches('"'))
        .parent()
        .unwrap_or(Path::new(""))
        .to_path_buf()
}

/// For comparing paths: Windows ignores case, and the registry holds any spelling.
fn lower(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().to_lowercase())
}

/// `C:\Program Files\App` or deeper, and nothing that programs share.
fn is_own_folder(path: &Path) -> bool {
    let path = lower(path);
    const SHARED: &[&str] = &[
        "common files",
        "windows",
        "programdata",
        "installer",
        "package cache",
        "programs",
        "temp",
    ];
    let names: Vec<String> = path
        .components()
        .skip(2)
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let is_profile = names.len() == 2 && names[0] == "users";
    path.is_absolute()
        && names.len() >= 2
        && !is_profile
        && !names.iter().any(|n| n == "..")
        && !names.last().is_some_and(|n| SHARED.contains(&n.as_str()))
        && !windows_dir().is_ok_and(|w| path.starts_with(lower(&w)))
        && !names.iter().any(|n| n == "package cache" || n == "common files")
}

const RUNTIMES: &[&str] = &[
    "microsoft visual c++",
    "microsoft .net",
    "microsoft asp.net",
    "microsoft windows desktop runtime",
    "microsoft edge webview2",
    "microsoft update health",
    "vulkan run time",
    "nvidia ",
    "amd software",
    "amd chipset",
    "intel(r)",
    "intel®",
    "realtek",
    "synaptics",
];
const DATABASES: &[&str] = &[
    "postgresql",
    "mysql server",
    "mariadb",
    "mongodb",
    "microsoft sql server",
    "docker desktop",
];

fn protection(name: &str) -> (Kind, Option<&'static str>) {
    let name = name.to_lowercase();
    if RUNTIMES.iter().any(|r| name.starts_with(r)) {
        return (Kind::Command, Some("Other programs or your hardware need it"));
    }
    if name == "microsoft edge" || name == "microsoft edge update" {
        return (Kind::System, Some("Part of Windows"));
    }
    if DATABASES.iter().any(|d| name.contains(d)) {
        return (
            Kind::App,
            Some("It may hold databases. Uninstall it in Windows Settings"),
        );
    }
    if name.starts_with("kleansys") {
        return (Kind::App, Some("This is the app you are using"));
    }
    (Kind::App, None)
}

/// "7-Zip 24.08 (x64)" -> "7-zip", "Mozilla Firefox (x64 en-US)" -> "mozilla firefox".
fn base_name(name: &str) -> String {
    let name = name.split(" (").next().unwrap_or(name).to_lowercase();
    let mut words: Vec<&str> = name.split_whitespace().collect();
    let is_extra = |w: &str| {
        let digits = w.trim_start_matches('v');
        (digits.starts_with(|c: char| c.is_ascii_digit()) && digits.chars().all(|c| c.is_ascii_digit() || c == '.'))
            || ["x64", "x86", "64-bit", "32-bit", "version", "-"].contains(&w)
    };
    while words.len() > 1 && words.last().is_some_and(|w| is_extra(w)) {
        words.pop();
    }
    words.join(" ")
}

/// Too short or too common to say which program a folder belongs to.
fn is_specific(name: &str) -> bool {
    const COMMON: &[&str] = &[
        "app",
        "application",
        "bin",
        "cache",
        "common",
        "comms",
        "connecteddevicesplatform",
        "crashdumps",
        "d3dscache",
        "data",
        "desktop",
        "driver",
        "drivers",
        "games",
        "google",
        "history",
        "identities",
        "installer",
        "java",
        "launcher",
        "local",
        "microsoft",
        "mozilla",
        "node",
        "npm",
        "nvidia",
        "packages",
        "program",
        "programs",
        "python",
        "server",
        "setup",
        "temp",
        "tools",
        "uninstall",
        "update",
        "updater",
        "user",
        "windows",
    ];
    name.len() >= 3
        && !COMMON.contains(&name)
        && !name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|', '%'])
        && !name.starts_with('.')
}

// --------------------------------------------------------------- Store apps

#[derive(Deserialize)]
struct Package {
    full: String,
    name: String,
    /// Name in the Start menu; packages without one are not apps.
    title: Option<String>,
    version: String,
    fixed: bool,
    kind: String,
    folder: Option<String>,
}

const LIST_PACKAGES: &str = "\
    $ErrorActionPreference = 'Stop'; \
    [Console]::OutputEncoding = [Text.Encoding]::UTF8; \
    $titles = @{}; \
    Get-StartApps | ForEach-Object { if ($_.AppID -match '^([^!]+)!') { $titles[$Matches[1]] = $_.Name } }; \
    $list = @(Get-AppxPackage | Where-Object { -not $_.IsFramework } | ForEach-Object { [pscustomobject]@{ \
        full = $_.PackageFullName; name = $_.Name; title = $titles[$_.PackageFamilyName]; \
        version = [string]$_.Version; fixed = [bool]$_.NonRemovable; kind = [string]$_.SignatureKind; \
        folder = $_.InstallLocation } }); \
    ConvertTo-Json -Compress -InputObject $list";

fn powershell(script: &str, limit: Duration) -> Result<String, String> {
    let program = system_program(r"WindowsPowerShell\v1.0\powershell.exe")?;
    let args = ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script];
    let out = query::run(&program.to_string_lossy(), &args, limit)?;
    if out.success {
        Ok(out.stdout)
    } else {
        Err(out
            .stderr
            .lines()
            .next()
            .unwrap_or("PowerShell failed")
            .trim()
            .to_string())
    }
}

fn store_apps() -> Result<Vec<App>, String> {
    parse_packages(&powershell(LIST_PACKAGES, Duration::from_secs(60))?)
}

fn parse_packages(json: &str) -> Result<Vec<App>, String> {
    const NEEDED: &[&str] = &[
        "Microsoft.WindowsStore",
        "Microsoft.DesktopAppInstaller",
        "Microsoft.StorePurchaseApp",
    ];
    let packages: Vec<Package> = serde_json::from_str(json.trim()).map_err(|e| e.to_string())?;
    let apps = packages
        .into_iter()
        .filter(|p| is_package_name(&p.full))
        .filter_map(|p| {
            let system = p.fixed || p.kind == "System" || NEEDED.contains(&p.name.as_str());
            Some(App {
                view: AppView {
                    id: format!("store:{}", p.full),
                    name: p.title.filter(|t| !t.is_empty())?,
                    summary: p.name,
                    version: p.version,
                    source: Source::Store,
                    kind: if system { Kind::System } else { Kind::App },
                    size: 0,
                    data: 0,
                    locked: system.then(|| "Part of Windows".into()),
                },
                publisher: String::new(),
                folder: p.folder.map(PathBuf::from).filter(|f| is_own_folder(f)),
                names: vec![],
                removal: Removal::Store { package: p.full },
            })
        });
    Ok(apps.collect())
}

/// It becomes part of a PowerShell command, so nothing else may pass.
fn is_package_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-~".contains(&b))
}

// ------------------------------------------------------------- related files

const AREAS: &[(&str, &str)] = &[
    ("Cache and data", "AppData/Local"),
    ("Settings", "AppData/Roaming"),
    ("Data", "AppData/LocalLow"),
];

/// Folders whose names cannot be derived from the name of the program.
const KNOWN: &[(&str, &[&str])] = &[
    ("brave", &["AppData/Local/BraveSoftware/Brave-Browser"]),
    ("microsoft visual studio code", &["AppData/Roaming/Code", ".vscode"]),
    ("vscodium", &[".vscode-oss"]),
    ("telegram desktop", &["AppData/Roaming/Telegram Desktop"]),
    ("zoom workplace", &["AppData/Roaming/Zoom"]),
    (
        "opera stable",
        &[
            "AppData/Local/Opera Software/Opera Stable",
            "AppData/Roaming/Opera Software/Opera Stable",
        ],
    ),
];

/// What belongs to `app` and to no other installed program.
fn related(home: &Path, app: &App, all: &[App]) -> Vec<Related> {
    let mut found: Vec<Related> = Vec::new();
    let mut add = |kind, path: PathBuf| {
        // Ask for the real spelling, since Windows ignores case.
        let Ok(path) = safety::resolve(&path) else { return };
        let Some(root) = path.parent().map(Path::to_path_buf) else {
            return;
        };
        // Some programs install into AppData. That folder goes with the program.
        let is_program = app
            .folder
            .as_ref()
            .is_some_and(|f| lower(f).starts_with(lower(&path)) || lower(&path).starts_with(lower(f)));
        let known = found.iter().any(|r| path.starts_with(&r.target.path));
        if !is_program && !known && path.is_dir() && safety::check_deletable(&path, &root).is_ok() {
            found.push(Related {
                kind,
                target: Target { path, root },
            });
        }
    };
    let taken = |name: &String| all.iter().any(|o| o.view.id != app.view.id && o.names.contains(name));
    for name in app.names.iter().filter(|n| !taken(n)) {
        for (kind, area) in AREAS {
            let area = fsutil::under(home, area);
            add(kind, area.join(name));
            // "Google Chrome" keeps its files in Google\Chrome.
            if let Some((maker, product)) = name.split_once(' ') {
                add(kind, area.join(maker).join(product));
            }
            let maker = app.publisher.to_lowercase();
            let maker = maker.split([',', ' ']).next().unwrap_or_default();
            if maker.len() >= 3 && maker != name && is_folder_name(maker) {
                add(kind, area.join(maker).join(name));
            }
        }
        for folder in KNOWN.iter().filter(|(n, _)| n == name).flat_map(|(_, f)| *f) {
            add("Data", fsutil::under(home, folder));
        }
    }
    found
}

fn is_folder_name(name: &str) -> bool {
    name.chars().all(|c| c.is_alphanumeric() || "-_".contains(c))
}

fn paths(related: &[Related]) -> Vec<PathBuf> {
    related.iter().map(|r| r.target.path.clone()).collect()
}

// ----------------------------------------------------------------- live use

#[derive(Debug, Default, Clone, Copy, Serialize)]
pub struct Usage {
    memory: u64,
    /// Percent of one core, as in the process list.
    cpu: f32,
    processes: u32,
}

/// What the processes of each program use, by its id.
fn read_usage(sys: &mut System, apps: &[App]) -> HashMap<String, Usage> {
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_cpu()
            .with_memory()
            .without_tasks()
            .with_exe(UpdateKind::OnlyIfNotSet),
    );
    let folders: Vec<(PathBuf, &str)> = apps
        .iter()
        .filter_map(|a| Some((lower(a.folder.as_deref()?), a.view.id.as_str())))
        .collect();
    let mut usage: HashMap<String, Usage> = HashMap::new();
    for p in sys.processes().values() {
        let Some(exe) = p.exe().map(lower) else { continue };
        // The deepest folder is the most specific.
        let owner = folders
            .iter()
            .filter(|(f, _)| exe.starts_with(f))
            .max_by_key(|(f, _)| f.components().count());
        if let Some((_, id)) = owner {
            let u = usage.entry(id.to_string()).or_default();
            u.cpu += p.cpu_usage();
            u.memory += p.memory();
            u.processes += 1;
        }
    }
    usage
}

// ----------------------------------------------------------------- commands

#[derive(Serialize)]
pub struct AppSummary {
    /// Apps the user can remove, and their size.
    apps: usize,
    size: u64,
    system: usize,
    packages: usize,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
}

/// Quick count for the dashboard; does not measure files.
#[tauri::command]
pub async fn app_summary() -> Result<AppSummary, String> {
    blocking(|| {
        let apps = inventory();
        let of = |kind| apps.iter().filter(move |a| a.view.kind == kind);
        Ok(AppSummary {
            apps: of(Kind::App).count(),
            system: of(Kind::System).count(),
            packages: apps.len(),
            size: of(Kind::App).map(|a| a.view.size).sum(),
        })
    })
    .await
}

#[tauri::command]
pub async fn list_apps(state: State<'_, AppsState>) -> Result<Vec<AppView>, String> {
    let apps = blocking(|| {
        let mut apps = inventory();
        let home = safety::home()?;
        let sizes: Vec<(u64, u64)> = apps
            .par_iter()
            .map(|a| {
                let folder = a.folder.as_ref().filter(|_| a.view.size == 0);
                let size = folder.map_or(a.view.size, |f| fsutil::measure(std::slice::from_ref(f)).bytes);
                (size, fsutil::measure(&paths(&related(&home, a, &apps))).bytes)
            })
            .collect();
        for (app, (size, data)) in apps.iter_mut().zip(sizes) {
            (app.view.size, app.view.data) = (size, data);
        }
        Ok(apps)
    })
    .await?;
    let views = apps.iter().map(|a| a.view.clone()).collect();
    *state.apps.lock().map_err(|e| e.to_string())? = apps;
    Ok(views)
}

#[tauri::command]
pub async fn app_usage(state: State<'_, AppsState>) -> Result<HashMap<String, Usage>, String> {
    let apps = state.apps.lock().map_err(|e| e.to_string())?.clone();
    let mut sys = state.usage.lock().map_err(|e| e.to_string())?;
    Ok(read_usage(sys.get_or_insert_with(System::new), &apps))
}

#[derive(Serialize)]
pub struct PlanView {
    packages: Vec<PartView>,
    related: Vec<PlanPart>,
    /// Number of its processes that are running now.
    running: u32,
}

#[derive(Serialize)]
struct PlanPart {
    kind: &'static str,
    path: String,
    size: u64,
}

/// Work out what uninstalling removes. Nothing is changed yet.
#[tauri::command]
pub async fn plan_uninstall(id: String, state: State<'_, AppsState>) -> Result<PlanView, String> {
    let apps = state.apps.lock().map_err(|e| e.to_string())?.clone();
    let (view, plan) = blocking(move || {
        let app = apps
            .iter()
            .find(|a| a.view.id == id)
            .cloned()
            .ok_or("Refresh the list first.")?;
        if let Some(why) = &app.view.locked {
            return Err(format!("{} is protected: {why}", app.view.name));
        }
        let related = related(&safety::home()?, &app, &apps);
        let usage = read_usage(&mut System::new(), std::slice::from_ref(&app));
        let view = PlanView {
            packages: vec![PartView {
                label: app.view.name.clone(),
                detail: String::new(),
                size: app.view.size,
            }],
            related: related
                .iter()
                .map(|r| PlanPart {
                    kind: r.kind,
                    path: cleaner::tilde(&r.target.path),
                    size: fsutil::measure(std::slice::from_ref(&r.target.path)).bytes,
                })
                .collect(),
            running: usage.get(&app.view.id).map_or(0, |u| u.processes),
        };
        Ok((view, Plan { app, related }))
    })
    .await?;
    *state.plan.lock().map_err(|e| e.to_string())? = Some(plan);
    Ok(view)
}

#[derive(Serialize)]
pub struct Uninstalled {
    freed: u64,
    errors: Vec<String>,
}

#[tauri::command]
pub async fn uninstall_app(
    app: AppHandle,
    id: String,
    parts: Vec<usize>,
    state: State<'_, AppsState>,
) -> Result<Uninstalled, String> {
    let _busy = state.busy.try_lock().map_err(|_| "Another app is being uninstalled.")?;
    let plan = state.plan.lock().map_err(|e| e.to_string())?.take();
    let plan = plan
        .filter(|p| p.app.view.id == id)
        .ok_or("Open the uninstall window again.")?;
    let chosen: HashSet<usize> = parts.into_iter().collect();
    if chosen.iter().any(|&n| n >= plan.related.len()) {
        return Err("That selection does not match the plan.".into());
    }
    runner::log(&app, Stream::Command, &format!("uninstall {}", plan.app.view.name));
    let result = blocking(move || {
        if read_usage(&mut System::new(), std::slice::from_ref(&plan.app)).contains_key(&plan.app.view.id) {
            return Err(format!("{} is running. Close it first.", plan.app.view.name));
        }
        // Files go only after the program, so a cancelled uninstall loses nothing.
        remove_program(&plan.app)?;
        let targets: Vec<Target> = plan
            .related
            .into_iter()
            .enumerate()
            .filter(|(n, _)| chosen.contains(n))
            .map(|(_, r)| r.target)
            // Many uninstallers clean up after themselves.
            .filter(|t| t.path.exists())
            .collect();
        let (mut freed, mut errors) = (0, Vec::new());
        for target in targets {
            match cleaner::apply(Action::Delete(vec![target])) {
                Ok(bytes) => freed += bytes,
                Err(e) => errors.push(e),
            }
        }
        Ok(Uninstalled {
            freed: plan.app.view.size + freed,
            errors,
        })
    })
    .await?;
    runner::log(&app, Stream::Info, "done");
    Ok(result)
}

fn remove_program(app: &App) -> Result<(), String> {
    match &app.removal {
        Removal::Store { package } => {
            if !is_package_name(package) {
                return Err("unexpected package name".into());
            }
            let script = format!("$ErrorActionPreference = 'Stop'; Remove-AppxPackage -Package '{package}'");
            powershell(&script, Duration::from_secs(300)).map(|_| ())
        }
        Removal::Uninstaller {
            all_users,
            key,
            program,
            args,
        } => {
            let gone = || registry(*all_users).open_subkey(key).is_err();
            if gone() {
                return Ok(());
            }
            if !shell_start(program, args, false)?.wait(UNINSTALLER_LIMIT) {
                return Err(
                    "The uninstaller is still open. Finish it, then click Refresh. Your files were kept.".into(),
                );
            }
            let since = Instant::now();
            while since.elapsed() < AFTERWARDS {
                if gone() {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            Err(format!(
                "{} is still installed. The uninstaller was cancelled or is not finished. Your files were kept.",
                app.view.name
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn command_lines() {
        let files = [r"C:\Program Files\My App\unins000.exe", r"C:\App\un.exe"];
        let split = |c: &str| split_command(c, |p| files.iter().any(|f| Path::new(f) == p));
        let ok = |c: &str, p: &str, a: &str| assert_eq!(split(c), Some((PathBuf::from(p), a.to_string())), "{c}");
        ok(r#""C:\Program Files\My App\unins000.exe" /x 1"#, files[0], "/x 1");
        ok(r"C:\Program Files\My App\unins000.exe /S", files[0], "/S");
        ok(r"C:\App\un.exe", files[1], "");
        let (program, args) = split("MsiExec.exe /I{23170F69-40C1}").unwrap();
        assert!(program.ends_with("msiexec.exe") && args == "/x{23170F69-40C1}");
        for bad in [
            "",
            "cmd.exe /c del",
            r"C:\missing.exe",
            r#""relative.exe" x"#,
            r#""C:\App\un.exe"#,
        ] {
            assert!(split(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn names() {
        for (full, base) in [
            ("7-Zip 24.08 (x64)", "7-zip"),
            ("Mozilla Firefox (x64 en-US)", "mozilla firefox"),
            ("Git version 2.47.1", "git"),
            ("Notepad++ (64-bit x64)", "notepad++"),
            ("Discord", "discord"),
        ] {
            assert_eq!(base_name(full), base);
        }
        assert!(!is_specific("microsoft") && !is_specific("vm") && is_specific("discord"));
        assert!(is_own_folder(Path::new(r"C:\Program Files\App")));
        for bad in [
            r"C:\Program Files",
            r"C:\Program Files\Common Files",
            r"C:\Windows\System32",
            r"c:\WINDOWS\system32\drivers",
            r"C:\Users\me",
            r"C:\Program Files\App\..\Other",
            "App",
            "",
        ] {
            assert!(!is_own_folder(Path::new(bad)), "{bad}");
        }
        assert_eq!(
            protection("Microsoft Visual C++ 2015-2022 Redistributable (x64)").0,
            Kind::Command
        );
        assert!(protection("PostgreSQL 17").1.is_some() && protection("Discord").1.is_none());
    }

    #[test]
    fn store_packages() {
        let json = r#"[
            {"full":"SpotifyAB.SpotifyMusic_1.2.0.0_x64__zpdnekdrzrea0","name":"SpotifyAB.SpotifyMusic","title":"Spotify","version":"1.2.0.0","fixed":false,"kind":"Store","folder":"C:\\Program Files\\WindowsApps\\SpotifyAB"},
            {"full":"Microsoft.WindowsStore_1_x64__8wekyb3d8bbwe","name":"Microsoft.WindowsStore","title":"Microsoft Store","version":"1","fixed":false,"kind":"Store","folder":null},
            {"full":"Some.Background_1_x64__abc","name":"Some.Background","title":null,"version":"1","fixed":false,"kind":"Store","folder":null},
            {"full":"Bad'; Remove-Item C:\\","name":"Bad","title":"Bad","version":"1","fixed":false,"kind":"Store","folder":null}]"#;
        let apps = parse_packages(json).unwrap();
        let names: Vec<(&str, Kind)> = apps.iter().map(|a| (a.view.name.as_str(), a.view.kind)).collect();
        assert_eq!(names, [("Spotify", Kind::App), ("Microsoft Store", Kind::System)]);
    }

    /// Registers a program whose uninstaller is `reg delete` of its own entry.
    #[test]
    #[ignore = "deletes real files; run only on a throwaway system"]
    fn uninstalls_a_program_and_finds_its_files() {
        let home = safety::test_home();
        let folder = PathBuf::from(r"C:\Program Files\KsDemo");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("app.exe"), vec![0u8; 2000]).unwrap();
        for f in [
            "AppData/Roaming/KsDemo/settings.json",
            "AppData/Local/Kleaners/KsDemo/cache",
            "AppData/Local/Other/keep",
        ] {
            let p = fsutil::under(&home, f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        let key = format!(r"{UNINSTALL}\KsDemo");
        let (entry, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(&key).unwrap();
        let reg = system_program("reg.exe").unwrap();
        for (name, value) in [
            ("DisplayName", "KsDemo 1.0".to_string()),
            ("Publisher", "Kleaners, Inc.".into()),
            ("InstallLocation", folder.display().to_string()),
            (
                "UninstallString",
                format!(r#""{}" delete "HKCU\{key}" /f"#, reg.display()),
            ),
        ] {
            entry.set_value(name, &value).unwrap();
        }
        entry.set_value("EstimatedSize", &2u32).unwrap();
        drop(entry);

        let apps = inventory();
        let app = apps.iter().find(|a| a.view.name == "KsDemo 1.0").unwrap();
        assert_eq!((app.view.size, app.folder.as_ref()), (2048, Some(&folder)));
        let mut found: Vec<String> = related(&home, app, &apps)
            .iter()
            .map(|r| cleaner::tilde(&r.target.path))
            .collect();
        found.sort();
        assert_eq!(found, [r"~\AppData\Local\Kleaners\KsDemo", r"~\AppData\Roaming\KsDemo"]);

        remove_program(app).unwrap();
        assert!(!inventory().iter().any(|a| a.view.name == "KsDemo 1.0"));
    }
}
