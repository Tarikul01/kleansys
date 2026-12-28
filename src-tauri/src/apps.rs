//! Installed applications: what they use, and removing them completely.
//!
//! As with the cleaner, paths stay in the backend. The frontend gets a plan
//! that lists what would go, and answers with the numbers of the ticked parts.

use crate::cleaner::{self, Action, PartView, Target};
use crate::processes::private_memory;
use crate::runner::{self, Stream};
use crate::services::desktop_keys;
use crate::{fsutil, privileged, safety};
use kleansys_helper::packages::{self, Installed};
use kleansys_helper::{query, PrivAction, DPKG_QUERY};
use rayon::prelude::*;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use tauri::{AppHandle, State};

const APT_MARK: &str = "/usr/bin/apt-mark";
const DESKTOP_FILES: &str = "/usr/share/applications";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Deb,
    Snap,
    Flatpak,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Has a menu entry and can be removed without harming the desktop.
    App,
    /// Has a menu entry but belongs to the desktop, such as Settings or Files.
    System,
    /// No menu entry.
    Command,
}

impl Kind {
    fn of(graphical: bool, locked: Option<&str>) -> Self {
        match (graphical, locked) {
            (false, _) => Self::Command,
            (true, Some(packages::SYSTEM_PART)) => Self::System,
            (true, _) => Self::App,
        }
    }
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
    /// Settings, caches and data in the home directory.
    data: u64,
    /// Why it cannot be uninstalled here.
    locked: Option<String>,
}

#[derive(Debug, Clone)]
struct App {
    view: AppView,
    /// Package, snap or Flatpak id.
    package: String,
    /// Names under which it may keep files in the home directory.
    names: Vec<String>,
    /// Flatpak only: installed for this user instead of the whole system.
    per_user: bool,
}

struct Plan {
    app: App,
    expected: Vec<String>,
    package_size: u64,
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
    usage: Mutex<Option<UsageReader>>,
    busy: tokio::sync::Mutex<()>,
}

// ---------------------------------------------------------------- inventory

struct Inventory {
    apps: Vec<App>,
    packages: usize,
}

fn inventory() -> Result<Inventory, String> {
    let installed = packages::installed()?;
    let mut apps = deb_apps(&installed)?;
    // A broken snap or Flatpak setup must not hide everything else.
    apps.extend(snap_apps().unwrap_or_default());
    apps.extend(flatpak_apps().unwrap_or_default());
    apps.sort_by_key(|a| a.view.name.to_lowercase());
    Ok(Inventory {
        apps,
        packages: installed.len(),
    })
}

struct Entry {
    stem: String,
    name: String,
    comment: String,
    class: Option<String>,
}

fn read_entry(path: &Path) -> Option<Entry> {
    let keys = desktop_keys(&std::fs::read_to_string(path).ok()?);
    let is = |k: &str, v: &str| keys.get(k).is_some_and(|x| x == v);
    if !is("Type", "Application") || is("NoDisplay", "true") || is("Hidden", "true") {
        return None;
    }
    Some(Entry {
        stem: path.file_stem()?.to_string_lossy().into_owned(),
        name: keys.get("Name")?.clone(),
        comment: keys.get("Comment").cloned().unwrap_or_default(),
        class: keys.get("StartupWMClass").cloned(),
    })
}

/// `pkg:arch, other: /path` lines of `dpkg-query -S`.
fn parse_owners(out: &str) -> Vec<(String, PathBuf)> {
    out.lines()
        .filter(|l| !l.starts_with("diversion "))
        .filter_map(|l| l.split_once(": "))
        .flat_map(|(owners, path)| owners.split(", ").map(move |o| (o.to_string(), PathBuf::from(path))))
        .collect()
}

fn deb_apps(installed: &[Installed]) -> Result<Vec<App>, String> {
    let owners = query::run(
        DPKG_QUERY,
        &["-S", &format!("{DESKTOP_FILES}/*.desktop")],
        Duration::from_secs(60),
    )?;
    let mut entries: BTreeMap<String, Vec<Entry>> = BTreeMap::new();
    for (package, path) in parse_owners(&owners.stdout) {
        if let Some(entry) = read_entry(&path) {
            entries.entry(package).or_default().push(entry);
        }
    }
    let manual = query::text(APT_MARK, &["showmanual"]).unwrap_or_default();
    let manual: HashSet<&str> = manual.lines().collect();

    Ok(installed
        .iter()
        .filter_map(|p| {
            let bare = p.name.split(':').next().unwrap_or(&p.name);
            let own = entries.get(&p.name).or_else(|| entries.get(bare));
            let locked = packages::protection(p);
            // System parts, libraries and package bundles without a menu entry
            // are of no interest here.
            let plumbing = locked.is_some() || ["lib", "fonts-", "ubuntu-"].iter().any(|x| bare.starts_with(x));
            if own.is_none() && (plumbing || !(manual.contains(bare) || manual.contains(p.name.as_str()))) {
                return None;
            }
            let own = own.map(Vec::as_slice).unwrap_or_default();
            let main = own
                .iter()
                .find(|e| same_app(&e.stem, bare))
                .or_else(|| own.iter().min_by_key(|e| e.name.len()));
            let mut names = vec![bare.to_string()];
            for e in own {
                names.push(e.stem.clone());
                names.extend(e.class.clone());
            }
            Some(App {
                view: AppView {
                    id: format!("deb:{}", p.name),
                    name: main.map_or_else(|| bare.to_string(), |e| e.name.clone()),
                    summary: main
                        .map(|e| e.comment.clone())
                        .filter(|c| !c.is_empty())
                        .unwrap_or_else(|| p.summary.clone()),
                    version: p.version.clone(),
                    source: Source::Deb,
                    kind: Kind::of(main.is_some(), locked),
                    size: p.size,
                    data: 0,
                    locked: locked.map(String::from),
                },
                package: p.name.clone(),
                names: clean_names(names),
                per_user: false,
            })
        })
        .collect())
}

fn same_app(stem: &str, package: &str) -> bool {
    let (stem, package) = (stem.to_lowercase(), package.to_lowercase());
    stem == package || stem.ends_with(&format!(".{package}")) || package == format!("{stem}-stable")
}

fn snap_apps() -> Result<Vec<App>, String> {
    let menu = fsutil::children(Path::new("/var/lib/snapd/desktop/applications"));
    Ok(packages::snap_apps()?
        .into_iter()
        .map(|s| {
            let entry = menu
                .iter()
                .filter(|p| {
                    let file = p.file_name().unwrap_or_default().to_string_lossy();
                    file.starts_with(&format!("{}_", s.name)) && file.ends_with(".desktop")
                })
                .find_map(|p| read_entry(p));
            let locked = packages::snap_protection(&s.name);
            let file = PathBuf::from(format!("/var/lib/snapd/snaps/{}_{}.snap", s.name, s.revision));
            App {
                view: AppView {
                    id: format!("snap:{}", s.name),
                    name: entry.as_ref().map_or_else(|| s.name.clone(), |e| e.name.clone()),
                    summary: entry.as_ref().map(|e| e.comment.clone()).unwrap_or_default(),
                    version: s.version,
                    source: Source::Snap,
                    kind: Kind::of(entry.is_some(), locked),
                    size: fsutil::measure(&[file]).bytes,
                    data: 0,
                    locked: locked.map(String::from),
                },
                package: s.name,
                names: vec![],
                per_user: false,
            }
        })
        .collect())
}

fn flatpak_apps() -> Result<Vec<App>, String> {
    let Some(flatpak) = runner::find_tool("flatpak") else {
        return Ok(vec![]);
    };
    let out = query::text(
        &flatpak.to_string_lossy(),
        &["list", "--app", "--columns=application,name,version,size,installation"],
    )?;
    Ok(parse_flatpaks(&out))
}

fn parse_flatpaks(out: &str) -> Vec<App> {
    out.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('\t').map(str::trim).collect();
            let valid = |id: &str| {
                id.contains('.')
                    && id.starts_with(|c: char| c.is_ascii_alphanumeric())
                    && id.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
            };
            if f.len() < 5 || !valid(f[0]) {
                return None;
            }
            Some(App {
                view: AppView {
                    id: format!("flatpak:{}:{}", f[4], f[0]),
                    name: f[1].to_string(),
                    summary: f[0].to_string(),
                    version: f[2].to_string(),
                    source: Source::Flatpak,
                    kind: Kind::App,
                    size: crate::docker::parse_size(f[3]).unwrap_or(0),
                    data: 0,
                    locked: None,
                },
                package: f[0].to_string(),
                names: vec![],
                per_user: f[4] == "user",
            })
        })
        .collect()
}

// ------------------------------------------------------------- related files

/// Folder names shared by many programs, so no single app owns them.
const SHARED_NAMES: &[&str] = &[
    "applications",
    "autostart",
    "backgrounds",
    "bash",
    "cache",
    "config",
    "configstore",
    "containers",
    "data",
    "dbus-1",
    "dconf",
    "desktop",
    "docker",
    "flatpak",
    "fontconfig",
    "fonts",
    "gnome",
    "gnupg",
    "google",
    "gtk",
    "gtk-2.0",
    "gtk-3.0",
    "gtk-4.0",
    "gvfs-metadata",
    "gvfsd",
    "icons",
    "java",
    "kde",
    "keyrings",
    "local",
    "microsoft",
    "mime",
    "mozilla",
    "node",
    "npm",
    "password-store",
    "pki",
    "pulse",
    "python",
    "qt",
    "share",
    "snap",
    "sounds",
    "ssh",
    "state",
    "systemd",
    "themes",
    "thumbnails",
    "trash",
    "user",
    "var",
    "wayland",
    "xorg",
];

/// Folders whose names cannot be derived from the package or menu entry.
const KNOWN: &[(&str, &[&str])] = &[
    (
        "brave-browser",
        &[
            ".config/BraveSoftware/Brave-Browser",
            ".cache/BraveSoftware/Brave-Browser",
        ],
    ),
    ("code", &[".vscode"]),
    ("code-insiders", &[".config/Code - Insiders", ".vscode-insiders"]),
    ("codium", &[".config/VSCodium", ".vscode-oss"]),
    ("firefox", &[".mozilla/firefox", ".cache/mozilla/firefox"]),
    ("firefox-esr", &[".mozilla/firefox", ".cache/mozilla/firefox"]),
    ("telegram-desktop", &[".local/share/TelegramDesktop"]),
    ("signal-desktop", &[".config/Signal"]),
    ("element-desktop", &[".config/Element"]),
    ("steam-launcher", &[".steam", ".local/share/Steam"]),
    ("dbeaver-ce", &[".local/share/DBeaverData"]),
    ("zoom", &[".config/zoomus.conf", ".config/zoom.conf"]),
];

/// Lowercase, without duplicates, shared names and names too short to trust.
fn clean_names(names: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        let name = name.to_lowercase();
        let base = name.strip_suffix("-stable").unwrap_or(&name).to_string();
        for n in [name, base] {
            let plain = n.chars().all(|c| c.is_ascii_alphanumeric() || "._-+ ".contains(c));
            if n.len() >= 3 && plain && !n.starts_with('.') && !SHARED_NAMES.contains(&n.as_str()) && !out.contains(&n)
            {
                out.push(n);
            }
        }
    }
    out
}

type ByName = HashMap<String, Vec<PathBuf>>;

/// Listings of the places where programs keep per-user files, read once.
struct HomeIndex {
    home: PathBuf,
    /// (kind, area, entries by lowercase name)
    areas: Vec<(&'static str, PathBuf, ByName)>,
}

impl HomeIndex {
    fn read(home: &Path) -> Self {
        let areas = [
            ("Settings", ".config"),
            ("Cache", ".cache"),
            ("Data", ".local/share"),
            ("Data", ".local/state"),
        ];
        let by_name = |dir: &Path, hidden: bool| {
            let mut map = ByName::new();
            for path in fsutil::children(dir) {
                let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
                let key = match (hidden, name.strip_prefix('.')) {
                    // In home itself only dot folders belong to programs.
                    (true, Some(rest)) if path.is_dir() => rest.to_string(),
                    (true, _) => continue,
                    (false, _) => name,
                };
                map.entry(key).or_default().push(path);
            }
            map
        };
        let mut found: Vec<_> = areas
            .iter()
            .map(|(kind, dir)| (*kind, home.join(dir), by_name(&home.join(dir), false)))
            .collect();
        found.push(("Data", home.to_path_buf(), by_name(home, true)));
        Self {
            home: home.to_path_buf(),
            areas: found,
        }
    }

    /// What belongs to `app` and to no other installed app.
    fn related(&self, app: &App, all: &[App]) -> Vec<Related> {
        let mut found: Vec<Related> = Vec::new();
        let mut add = |kind, path: PathBuf, root: &Path| {
            if path.symlink_metadata().is_ok() && !found.iter().any(|r| r.target.path == path) {
                let root = root.to_path_buf();
                found.push(Related {
                    kind,
                    target: Target { path, root },
                });
            }
        };
        match app.view.source {
            Source::Snap => add(
                "Data",
                self.home.join("snap").join(&app.package),
                &self.home.join("snap"),
            ),
            Source::Flatpak => add(
                "Data",
                self.home.join(".var/app").join(&app.package),
                &self.home.join(".var/app"),
            ),
            Source::Deb => {
                let others = || all.iter().filter(|o| o.view.id != app.view.id);
                let bare = app.package.split(':').next().unwrap_or_default();
                for name in app.names.iter().filter(|n| !others().any(|o| o.names.contains(n))) {
                    for (kind, root, entries) in &self.areas {
                        for path in entries.get(name).into_iter().flatten() {
                            add(kind, path.clone(), root);
                        }
                    }
                    let autostart = self.home.join(".config/autostart");
                    for path in fsutil::children(&autostart) {
                        let file = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
                        if file == format!("{name}.desktop") {
                            add("Starts at login", path, &autostart);
                        }
                    }
                }
                let known = |package: &str| KNOWN.iter().find(|(p, _)| *p == package).map_or(&[][..], |(_, k)| *k);
                for rel in known(bare) {
                    let shared = others().any(|o| known(o.package.split(':').next().unwrap_or_default()).contains(rel));
                    if !shared {
                        let kind = match rel {
                            r if r.starts_with(".cache/") => "Cache",
                            r if r.starts_with(".config/") => "Settings",
                            _ => "Data",
                        };
                        let path = self.home.join(rel);
                        let root = path.parent().unwrap_or(&self.home).to_path_buf();
                        add(kind, path, &root);
                    }
                }
            }
        }
        found.retain(|r| safety::check_deletable(&r.target.path, &r.target.root).is_ok());
        found
    }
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
    /// Of those, started by this user. Services do not count as open apps.
    #[serde(skip)]
    own: u32,
}

struct UsageReader {
    sys: System,
    /// Program file -> id of the app it belongs to.
    owners: HashMap<PathBuf, Option<String>>,
}

impl UsageReader {
    fn new() -> Self {
        Self {
            sys: System::new(),
            owners: HashMap::new(),
        }
    }

    /// What the processes of each app use, by app id.
    fn read(&mut self, apps: &[App]) -> HashMap<String, Usage> {
        self.sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .without_tasks()
                .with_exe(UpdateKind::OnlyIfNotSet)
                .with_user(UpdateKind::OnlyIfNotSet)
                .with_cmd(UpdateKind::OnlyIfNotSet),
        );
        let flatpaks = apps.iter().any(|a| a.view.source == Source::Flatpak);
        let exe = |p: &sysinfo::Process| {
            let text = p.exe()?.to_string_lossy().into_owned();
            Some(PathBuf::from(text.strip_suffix(" (deleted)").unwrap_or(&text)))
        };
        let me = nix::unistd::getuid().as_raw();
        let processes = self.sys.processes();
        let files: Vec<(u32, bool, f32, Vec<PathBuf>)> = processes
            .values()
            .map(|p| {
                // Web view helpers belong to a library, so count them for the app
                // that started them.
                let helper = p.exe().is_some_and(|e| e.to_string_lossy().contains("/webkit2gtk-"));
                let program = p
                    .parent()
                    .filter(|_| helper)
                    .and_then(|parent| processes.get(&parent))
                    .unwrap_or(p);
                // Scripts run inside an interpreter, so look at what it was given too.
                let script = program
                    .cmd()
                    .iter()
                    .take(3)
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute());
                let own = p.user_id().is_some_and(|u| **u == me);
                (
                    p.pid().as_u32(),
                    own,
                    p.cpu_usage(),
                    exe(program).into_iter().chain(script).collect(),
                )
            })
            .collect();
        let unknown: HashSet<PathBuf> = files
            .iter()
            .flat_map(|f| f.3.iter())
            .filter(|p| !self.owners.contains_key(*p))
            .cloned()
            .collect();
        if !unknown.is_empty() {
            let found = find_owners(&unknown, apps);
            self.owners
                .extend(unknown.into_iter().map(|p| (p.clone(), found.get(&p).cloned())));
        }

        let mut usage: HashMap<String, Usage> = HashMap::new();
        for (pid, own, cpu, files) in files {
            let owner = files
                .iter()
                .find_map(|f| self.owners.get(f).cloned().flatten())
                .or_else(|| flatpaks.then(|| flatpak_owner(pid, apps)).flatten());
            if let Some(id) = owner {
                let u = usage.entry(id).or_default();
                u.cpu += cpu;
                u.processes += 1;
                u.own += u32::from(own);
                u.memory += proportional_memory(pid).or_else(|| private_memory(pid)).unwrap_or(0);
            }
        }
        usage
    }
}

/// Fair share of shared pages plus own ones; only readable for own processes.
fn proportional_memory(pid: u32) -> Option<u64> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix("Pss:"))?;
    Some(line.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()? * 1024)
}

/// Older packages list /bin/x although the file is really /usr/bin/x.
fn merged(path: &str) -> &str {
    match path.strip_prefix("/usr") {
        Some(rest) if ["/bin/", "/sbin/", "/lib"].iter().any(|d| rest.starts_with(d)) => rest,
        _ => path,
    }
}

fn find_owners(files: &HashSet<PathBuf>, apps: &[App]) -> HashMap<PathBuf, String> {
    let mut found = HashMap::new();
    let mut wanted: HashMap<String, Vec<&PathBuf>> = HashMap::new();
    for file in files {
        let text = file.to_string_lossy().into_owned();
        if let Some(name) = text.strip_prefix("/snap/").and_then(|r| r.split('/').next()) {
            if let Some(a) = apps.iter().find(|a| a.view.source == Source::Snap && a.package == name) {
                found.insert(file.clone(), a.view.id.clone());
            }
        } else {
            wanted.entry(merged(&text).to_string()).or_default().push(file);
        }
    }
    for app in apps.iter().filter(|a| a.view.source == Source::Deb) {
        let bare = app.package.split(':').next().unwrap_or_default();
        let list = ["amd64", "arm64"]
            .iter()
            .map(|arch| format!("/var/lib/dpkg/info/{bare}:{arch}.list"))
            .chain([format!("/var/lib/dpkg/info/{}.list", app.package)])
            .find_map(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default();
        for file in list.lines().filter_map(|l| wanted.get(merged(l))).flatten() {
            found.insert((*file).clone(), app.view.id.clone());
        }
    }
    found
}

fn flatpak_owner(pid: u32, apps: &[App]) -> Option<String> {
    let cgroup = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    let rest = cgroup.split("app-flatpak-").nth(1)?;
    apps.iter()
        .find(|a| a.view.source == Source::Flatpak && rest.starts_with(&format!("{}-", a.package)))
        .map(|a| a.view.id.clone())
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
        let found = inventory()?;
        let of = |kind| found.apps.iter().filter(move |a| a.view.kind == kind);
        Ok(AppSummary {
            apps: of(Kind::App).count(),
            system: of(Kind::System).count(),
            packages: found.packages,
            size: of(Kind::App).map(|a| a.view.size).sum(),
        })
    })
    .await
}

#[tauri::command]
pub async fn list_apps(state: State<'_, AppsState>) -> Result<Vec<AppView>, String> {
    let apps = blocking(|| {
        let mut apps = inventory()?.apps;
        let index = HomeIndex::read(&safety::home()?);
        let sizes: Vec<u64> = apps
            .par_iter()
            .map(|a| fsutil::measure(&paths(&index.related(a, &apps))).bytes)
            .collect();
        for (app, size) in apps.iter_mut().zip(sizes) {
            app.view.data = size;
        }
        Ok(apps)
    })
    .await?;
    crate::release_memory();
    let views = apps.iter().map(|a| a.view.clone()).collect();
    *state.apps.lock().map_err(|e| e.to_string())? = apps;
    // Which program belongs to which app may have changed.
    *state.usage.lock().map_err(|e| e.to_string())? = None;
    Ok(views)
}

#[tauri::command]
pub async fn app_usage(state: State<'_, AppsState>) -> Result<HashMap<String, Usage>, String> {
    let apps = state.apps.lock().map_err(|e| e.to_string())?.clone();
    let mut reader = state.usage.lock().map_err(|e| e.to_string())?;
    Ok(reader.get_or_insert_with(UsageReader::new).read(&apps))
}

#[derive(Serialize)]
pub struct PlanView {
    /// Every package that goes, the app itself included.
    packages: Vec<PartView>,
    related: Vec<RelatedView>,
    /// Number of its processes that are running now.
    running: u32,
}

#[derive(Serialize)]
pub struct RelatedView {
    kind: &'static str,
    path: String,
    size: u64,
}

/// Work out what uninstalling removes. Changes nothing.
#[tauri::command]
pub async fn plan_uninstall(id: String, state: State<'_, AppsState>) -> Result<PlanView, String> {
    let apps = state.apps.lock().map_err(|e| e.to_string())?.clone();
    let (plan, view) = blocking(move || {
        let app = apps
            .iter()
            .find(|a| a.view.id == id)
            .ok_or("This app is no longer installed.")?;
        if let Some(why) = &app.view.locked {
            return Err(format!("{} cannot be uninstalled here. {why}.", app.view.name));
        }
        let going = match app.view.source {
            Source::Deb => packages::removal(&app.package)?,
            _ => vec![packages::Package {
                name: app.package.clone(),
                size: app.view.size,
            }],
        };
        let related = HomeIndex::read(&safety::home()?).related(app, &apps);
        let groups: Vec<Vec<PathBuf>> = related.iter().map(|r| vec![r.target.path.clone()]).collect();
        let (sizes, _) = fsutil::measure_groups(&groups);
        let view = PlanView {
            running: running(app, &apps),
            packages: going
                .iter()
                .map(|p| PartView {
                    label: p.name.clone(),
                    detail: String::new(),
                    size: p.size,
                })
                .collect(),
            related: related
                .iter()
                .zip(sizes)
                .map(|(r, usage)| RelatedView {
                    kind: r.kind,
                    path: cleaner::tilde(&r.target.path),
                    size: usage.bytes,
                })
                .collect(),
        };
        let plan = Plan {
            app: app.clone(),
            expected: going.iter().map(|p| p.name.clone()).collect(),
            package_size: going.iter().map(|p| p.size).sum(),
            related,
        };
        Ok((plan, view))
    })
    .await?;
    *state.plan.lock().map_err(|e| e.to_string())? = Some(plan);
    Ok(view)
}

fn running(app: &App, apps: &[App]) -> u32 {
    UsageReader::new().read(apps).get(&app.view.id).map_or(0, |u| u.own)
}

#[derive(Serialize)]
pub struct UninstallResult {
    freed: u64,
    /// The app is gone, but these leftovers are not.
    errors: Vec<String>,
}

/// Uninstall the planned app, then delete the chosen related files. If the app
/// itself cannot be removed, none of its files are touched.
#[tauri::command]
pub async fn uninstall_app(
    app: AppHandle,
    id: String,
    parts: Vec<usize>,
    state: State<'_, AppsState>,
) -> Result<UninstallResult, String> {
    let _busy = state
        .busy
        .try_lock()
        .map_err(|_| "Another app is still being uninstalled.")?;
    // Taking the plan makes it single-use, as with cleaner scans.
    let plan = state
        .plan
        .lock()
        .map_err(|e| e.to_string())?
        .take()
        .filter(|p| p.app.view.id == id)
        .ok_or("Open the uninstall dialog again first.")?;
    if parts.iter().any(|&i| i >= plan.related.len()) {
        return Err("That selection was not in the list.".into());
    }
    let target = plan.app.clone();
    let apps = state.apps.lock().map_err(|e| e.to_string())?.clone();
    let name = target.view.name.clone();
    if blocking(move || Ok(running(&target, &apps))).await? > 0 {
        return Err(format!("{name} is running. Close it, then try again."));
    }

    remove_package(&app, &plan).await?;

    let chosen: HashSet<usize> = parts.into_iter().collect();
    let targets: Vec<Target> = plan
        .related
        .iter()
        .enumerate()
        .filter(|(i, _)| chosen.contains(i))
        .map(|(_, r)| r.target.clone())
        // Uninstalling may already have removed some.
        .filter(|t| t.path.symlink_metadata().is_ok())
        .collect();
    let (freed, errors) = blocking(move || {
        let (mut freed, mut errors) = (0, Vec::new());
        for t in targets {
            match cleaner::apply(Action::Delete(vec![t])) {
                Ok(bytes) => freed += bytes,
                Err(e) => errors.push(e),
            }
        }
        Ok((freed, errors))
    })
    .await?;
    for e in &errors {
        runner::log(&app, Stream::Stderr, e);
    }
    runner::log(&app, Stream::Info, &format!("✓ {name} uninstalled"));
    Ok(UninstallResult {
        freed: freed + plan.package_size,
        errors,
    })
}

async fn remove_package(app: &AppHandle, plan: &Plan) -> Result<(), String> {
    let package = plan.app.package.clone();
    let action = match plan.app.view.source {
        Source::Deb => PrivAction::UninstallPackage {
            name: package,
            expected: plan.expected.clone(),
        },
        Source::Snap => PrivAction::UninstallSnap { name: package },
        Source::Flatpak => {
            let flatpak = runner::find_tool("flatpak").ok_or("flatpak was not found")?;
            let scope = if plan.app.per_user { "--user" } else { "--system" };
            let args = ["uninstall", scope, "-y", "--noninteractive", &package].map(String::from);
            // Flatpak asks for permission itself when it needs it.
            let done = runner::stream(app, &flatpak.to_string_lossy(), &args, None).await?;
            return if done.success() { Ok(()) } else { Err(done.error()) };
        }
    };
    privileged::run(app, vec![action])
        .await
        .pop()
        .unwrap_or(Err("no result".into()))
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn deb(package: &str, names: &[&str]) -> App {
        App {
            view: AppView {
                id: format!("deb:{package}"),
                name: package.into(),
                summary: String::new(),
                version: String::new(),
                source: Source::Deb,
                kind: Kind::App,
                size: 0,
                data: 0,
                locked: None,
            },
            package: package.into(),
            names: clean_names(names.iter().map(|s| s.to_string()).collect()),
            per_user: false,
        }
    }

    #[test]
    fn names_leave_out_shared_folders() {
        let names = [
            "google-chrome-stable",
            "Google-chrome",
            "google",
            "GTK-3.0",
            "vi",
            "../x",
            "..",
        ]
        .map(String::from);
        assert_eq!(clean_names(names.to_vec()), ["google-chrome-stable", "google-chrome"]);
    }

    #[test]
    fn related_files_belong_to_one_app_only() {
        let home = safety::test_home().join("apps");
        for f in [
            ".config/google-chrome/Default/History",
            ".cache/google-chrome/x",
            ".config/google/keep",
            ".config/BraveSoftware/Brave-Browser/x",
            ".config/BraveSoftware/Other/keep",
            ".config/Code/User/settings.json",
            ".vscode/extensions/x",
            ".config/shared/keep",
            ".config/autostart/code.desktop",
            ".config/autostart/other.desktop",
            "code/my-project/main.rs",
            ".ssh/id",
        ] {
            let p = home.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        let apps = [
            deb(
                "google-chrome-stable",
                &["google-chrome-stable", "google-chrome", "google"],
            ),
            deb("brave-browser", &["brave-browser"]),
            deb("code", &["code", "Code", "shared"]),
            deb("ssh", &["ssh", "shared"]),
        ];
        let index = HomeIndex::read(&home);
        let found = |i: usize| -> Vec<String> {
            let mut v: Vec<String> = index
                .related(&apps[i], &apps)
                .iter()
                .map(|r| r.target.path.strip_prefix(&home).unwrap().display().to_string())
                .collect();
            v.sort();
            v
        };
        assert_eq!(found(0), [".cache/google-chrome", ".config/google-chrome"]);
        assert_eq!(found(1), [".config/BraveSoftware/Brave-Browser"]);
        assert_eq!(found(2), [".config/Code", ".config/autostart/code.desktop", ".vscode"]);
        assert!(found(3).is_empty(), "{:?}", found(3));
    }

    #[test]
    fn kinds() {
        assert_eq!(Kind::of(true, None), Kind::App);
        assert_eq!(Kind::of(true, Some(packages::SYSTEM_PART)), Kind::System);
        // Locked for another reason, but still something the user installed.
        assert_eq!(Kind::of(true, Some("other")), Kind::App);
        assert_eq!(Kind::of(false, None), Kind::Command);
    }

    #[test]
    fn dpkg_owner_lines() {
        let out = "diversion by x from: /a\nvlc-bin:amd64, other: /usr/share/applications/vlc.desktop\n";
        let owners = parse_owners(out);
        assert_eq!(owners.len(), 2);
        assert_eq!(owners[0].0, "vlc-bin:amd64");
        assert_eq!(owners[1].1, PathBuf::from("/usr/share/applications/vlc.desktop"));
    }

    #[test]
    fn flatpak_apps_listing() {
        let out = "org.gimp.GIMP\tGIMP\t3.0\t310.2\u{a0}MB\tuser\n--bad.id\tx\t1\t1 MB\tsystem\nshort\n";
        let apps = parse_flatpaks(out);
        assert_eq!(apps.len(), 1);
        assert_eq!((apps[0].view.name.as_str(), apps[0].per_user), ("GIMP", true));
        assert_eq!(apps[0].view.size, 310_200_000);
    }

    #[test]
    fn merged_usr_paths_match() {
        assert_eq!(merged("/usr/bin/x"), merged("/bin/x"));
        assert_ne!(merged("/usr/share/code/code"), "/share/code/code");
    }
}
