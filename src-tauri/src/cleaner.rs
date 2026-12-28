//! Dry-run scanner and executor behind the System and Developer cleaners.
//!
//! A scan produces items whose exact targets stay in backend memory. The
//! frontend can only ask for scanned item ids to be cleaned, so what was shown
//! in the preview is all that can be removed.

use crate::fsutil::{self, Program, Running};
use crate::runner::{self, Stream};
use crate::{devcache, privileged, safety};
use kleansys_helper::{packages, query, sysfiles, PrivAction};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, State};
use walkdir::WalkDir;

const PREVIEW_LIMIT: usize = 200;
const JOURNAL_DAYS: u32 = 7;
const TMP_IDLE: Duration = Duration::from_secs(24 * 3600);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    System,
    Developer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    /// Regenerated automatically; preselected by "Select recommended".
    Safe,
    /// Fine to remove, but has a cost the description spells out.
    Caution,
    /// May hold data the user wants.
    Danger,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemView {
    pub id: String,
    pub category: &'static str,
    pub label: String,
    pub description: String,
    pub size: u64,
    pub count: u64,
    /// The size comes from package metadata rather than measured files.
    pub estimated: bool,
    pub risk: Risk,
    pub needs_root: bool,
    pub blocked: Option<String>,
    pub preview: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Target {
    pub path: PathBuf,
    /// Area the path must stay inside; see `safety::check_deletable`.
    pub root: PathBuf,
}

#[derive(Debug, Clone)]
pub enum Action {
    Delete(Vec<Target>),
    Trash(Vec<Target>),
    BrokenLinks(Vec<Target>),
    TempFiles(Vec<Target>),
    Tool { program: PathBuf, args: Vec<String> },
    Privileged(PrivAction),
}

#[derive(Debug, Clone)]
pub struct Item {
    pub view: ItemView,
    pub action: Action,
    pub guard: Option<Program>,
    /// Files a root command should remove; re-measured afterwards so that the
    /// reported result is what was freed, not what was hoped for.
    pub evidence: Vec<PathBuf>,
}

impl Item {
    pub fn new(id: impl Into<String>, category: &'static str, label: impl Into<String>, action: Action) -> Self {
        let needs_root = matches!(action, Action::Privileged(_));
        Self {
            view: ItemView {
                id: id.into(),
                category,
                label: label.into(),
                description: String::new(),
                size: 0,
                count: 0,
                estimated: false,
                risk: Risk::Safe,
                needs_root,
                blocked: None,
                preview: vec![],
            },
            action,
            guard: None,
            evidence: vec![],
        }
    }

    pub fn describe(mut self, text: impl Into<String>) -> Self {
        self.view.description = text.into();
        self
    }

    pub fn risk(mut self, risk: Risk) -> Self {
        self.view.risk = risk;
        self
    }

    pub fn sized(mut self, size: u64, count: usize) -> Self {
        self.view.size = size;
        self.view.count = count as u64;
        self
    }

    pub fn evidence(mut self, paths: Vec<PathBuf>) -> Self {
        self.evidence = paths;
        self
    }

    /// Space freed by a command that has finished successfully.
    fn freed(&self) -> u64 {
        let left: Vec<PathBuf> = self
            .evidence
            .iter()
            .filter(|p| p.symlink_metadata().is_ok())
            .cloned()
            .collect();
        self.view.size.saturating_sub(fsutil::measure(&left).bytes)
    }

    pub fn estimated(mut self) -> Self {
        self.view.estimated = true;
        self
    }

    pub fn preview(mut self, lines: impl IntoIterator<Item = String>) -> Self {
        let mut lines = lines.into_iter();
        self.view.preview = lines.by_ref().take(PREVIEW_LIMIT).collect();
        let rest = lines.count();
        if rest > 0 {
            self.view.preview.push(format!("… and {rest} more"));
        }
        self
    }

    /// Block the item while `program` is running.
    pub fn guarded(mut self, program: Program, running: &Running) -> Self {
        if running.is_running(&program) {
            self.view.blocked = Some(format!("{} is running. Close it and scan again.", program.label));
        }
        self.guard = Some(program);
        self
    }

    /// Item that deletes everything inside the given directories, keeping the
    /// directories themselves. `None` when there is nothing to clean.
    pub fn contents_of(id: &str, category: &'static str, label: &str, dirs: &[PathBuf]) -> Option<Self> {
        let targets: Vec<Target> = dirs
            .iter()
            .flat_map(|root| {
                fsutil::children(root).into_iter().map(|path| Target {
                    path,
                    root: root.clone(),
                })
            })
            .collect();
        Self::delete(id, category, label, targets)
    }

    pub fn delete(id: &str, category: &'static str, label: &str, targets: Vec<Target>) -> Option<Self> {
        if targets.is_empty() {
            return None;
        }
        let paths = paths_of(&targets);
        let usage = fsutil::measure(&paths);
        Some(
            Self::new(id, category, label, Action::Delete(targets))
                .sized(usage.bytes, usage.files as usize)
                .preview(paths.iter().map(|p| p.display().to_string())),
        )
    }
}

fn paths_of(targets: &[Target]) -> Vec<PathBuf> {
    targets.iter().map(|t| t.path.clone()).collect()
}

#[derive(Default)]
pub struct CleanerState {
    scans: Mutex<HashMap<Scope, Vec<Item>>>,
    /// Held for a whole cleaning run, so two runs can never overlap.
    busy: tokio::sync::Mutex<()>,
}

#[derive(Serialize)]
pub struct ScanReport {
    items: Vec<ItemView>,
    /// Parts of the scan that failed or were deliberately left out.
    notes: Vec<String>,
}

#[derive(Serialize)]
pub struct CleanResult {
    id: String,
    label: String,
    ok: bool,
    freed: u64,
    message: String,
}

#[tauri::command]
pub async fn scan_items(scope: Scope, state: State<'_, CleanerState>) -> Result<ScanReport, String> {
    let (items, notes) = tauri::async_runtime::spawn_blocking(move || {
        let mut notes = Vec::new();
        let items = match scope {
            Scope::System => scan_system(&mut notes)?,
            Scope::Developer => devcache::scan(&safety::home()?, &Running::snapshot()),
        };
        Ok::<_, String>((items, notes))
    })
    .await
    .map_err(|e| format!("scan failed: {e}"))??;
    let views = items.iter().map(|i| i.view.clone()).collect();
    state.scans.lock().map_err(|e| e.to_string())?.insert(scope, items);
    Ok(ScanReport { items: views, notes })
}

#[tauri::command]
pub async fn clean_items(
    app: AppHandle,
    scope: Scope,
    ids: Vec<String>,
    state: State<'_, CleanerState>,
) -> Result<Vec<CleanResult>, String> {
    let _busy = state
        .busy
        .try_lock()
        .map_err(|_| "Another cleaning run is still in progress.")?;
    // Taking the scan makes it single-use: cleaning again requires a new scan.
    let scanned = state
        .scans
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&scope)
        .ok_or("Scan before cleaning.")?;
    let selected: Vec<Item> = scanned.into_iter().filter(|i| ids.contains(&i.view.id)).collect();
    if selected.is_empty() {
        return Err("None of the selected items were in the last scan.".into());
    }

    let mut results = Vec::new();
    let mut root_items = Vec::new();
    let mut root_actions = Vec::new();
    for item in selected {
        if let Some(reason) = &item.view.blocked {
            results.push(finish(&app, &item, Err(reason.clone())));
        } else if let Action::Privileged(action) = &item.action {
            root_actions.push(action.clone());
            root_items.push(item);
        } else {
            let outcome = execute(&app, &item).await;
            results.push(finish(&app, &item, outcome));
        }
    }
    // One batch, so the user authenticates once.
    for (item, outcome) in root_items.iter().zip(privileged::run(&app, root_actions).await) {
        results.push(finish(&app, item, outcome.map(|()| item.freed())));
    }
    Ok(results)
}

fn finish(app: &AppHandle, item: &Item, outcome: Result<u64, String>) -> CleanResult {
    let (ok, freed, message) = match outcome {
        Ok(freed) => (true, freed, String::new()),
        Err(e) => (false, 0, e),
    };
    let label = &item.view.label;
    if ok {
        runner::log(app, Stream::Info, &format!("✓ {label}"));
    } else {
        runner::log(app, Stream::Stderr, &format!("✗ {label}: {message}"));
    }
    CleanResult {
        id: item.view.id.clone(),
        label: label.clone(),
        ok,
        freed,
        message,
    }
}

async fn execute(app: &AppHandle, item: &Item) -> Result<u64, String> {
    if let Action::Tool { program, args } = &item.action {
        let done = runner::stream(app, &program.to_string_lossy(), args, None).await?;
        return if done.success() {
            Ok(item.view.size)
        } else {
            Err(done.error())
        };
    }
    let (action, guard) = (item.action.clone(), item.guard);
    runner::log(app, Stream::Command, &format!("clean: {}", item.view.label));
    tauri::async_runtime::spawn_blocking(move || {
        // The program may have been started since the scan.
        if let Some(program) = guard.filter(|p| Running::snapshot().is_running(p)) {
            return Err(format!("{} is running", program.label));
        }
        apply(action)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Perform a filesystem action; returns the bytes actually freed.
fn apply(action: Action) -> Result<u64, String> {
    let (targets, trash) = match action {
        Action::Delete(t) => (t, false),
        Action::Trash(t) => (t, true),
        Action::BrokenLinks(t) => (t.into_iter().filter(|t| is_broken_link(&t.path)).collect(), false),
        Action::TempFiles(t) => {
            let still_idle = idle_entries(Path::new("/tmp"), TMP_IDLE);
            (t.into_iter().filter(|t| still_idle.contains(&t.path)).collect(), false)
        }
        Action::Tool { .. } | Action::Privileged(_) => return Err("not a filesystem action".into()),
    };
    let before = fsutil::measure(&paths_of(&targets)).bytes;
    let mut errors = Vec::new();
    for t in &targets {
        if t.path.symlink_metadata().is_err() {
            continue; // already gone
        }
        let done = safety::check_deletable(&t.path, &t.root).and_then(|()| {
            if trash {
                trash::delete(&t.path).map_err(|e| e.to_string())
            } else {
                fsutil::remove(&t.path).map_err(|e| format!("{}: {e}", t.path.display()))
            }
        });
        errors.extend(done.err());
    }
    let left: Vec<PathBuf> = paths_of(&targets)
        .into_iter()
        .filter(|p| p.symlink_metadata().is_ok())
        .collect();
    let freed = before.saturating_sub(fsutil::measure(&left).bytes);
    match errors.first() {
        None => Ok(if trash { 0 } else { freed }),
        Some(first) => Err(format!(
            "{} of {} entries could not be removed: {first}",
            errors.len(),
            targets.len()
        )),
    }
}

// -------------------------------------------------------------- system scan

const PACKAGES: &str = "Packages & kernels";
const UNIVERSAL: &str = "Snap & Flatpak";
const LOGS: &str = "Logs & temporary files";
const PRIVACY: &str = "Privacy & browsers";

fn scan_system(notes: &mut Vec<String>) -> Result<Vec<Item>, String> {
    let home = safety::home()?;
    let mut items = Vec::new();
    let mut add = |what: &str, found: Result<Vec<Item>, String>| match found {
        Ok(found) => items.extend(found),
        Err(e) => notes.push(format!("{what}: {e}")),
    };
    let mut extra = Vec::new();
    add("APT", scan_apt());
    add("Residual configs", scan_residual(&mut extra));
    add("Kernels", scan_kernels(&mut extra));
    add("Snap", scan_snaps());
    add("Flatpak", scan_flatpak(&home));
    add("Logs", Ok(scan_logs()));
    add("Privacy", Ok(scan_privacy(&home)));
    add("Browsers", Ok(scan_browsers(&home)));
    notes.extend(extra);
    Ok(items)
}

fn scan_apt() -> Result<Vec<Item>, String> {
    let mut items = Vec::new();
    let debs: Vec<PathBuf> = fsutil::children(Path::new("/var/cache/apt/archives"))
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "deb"))
        .collect();
    if !debs.is_empty() {
        let usage = fsutil::measure(&debs);
        items.push(
            Item::new(
                "apt-cache",
                PACKAGES,
                "APT package cache",
                Action::Privileged(PrivAction::AptClean),
            )
            .describe("Downloaded .deb files that are already installed (apt-get clean).")
            .sized(usage.bytes, debs.len())
            .preview(debs.iter().map(|p| p.display().to_string()))
            .evidence(debs),
        );
    }
    let orphans = packages::autoremovable()?;
    if !orphans.is_empty() {
        let mut item = Item::new(
            "apt-autoremove",
            PACKAGES,
            "Orphaned dependencies",
            Action::Privileged(PrivAction::AptAutoremove),
        )
        .describe("Packages installed as dependencies that nothing needs any more (apt-get autoremove).")
        .risk(Risk::Caution)
        .sized(orphans.iter().map(|p| p.size).sum(), orphans.len())
        .estimated()
        .preview(orphans.iter().map(|p| p.name.clone()));
        item.view.blocked = packages::reject_running_kernel(&orphans).err();
        items.push(item);
    }
    Ok(items)
}

fn scan_residual(notes: &mut Vec<String>) -> Result<Vec<Item>, String> {
    let found = packages::residual_configs()?;
    if !found.protected.is_empty() {
        notes.push(format!(
            "Residual configs of {} were left out: purging them can delete databases or service data.",
            found.protected.join(", ")
        ));
    }
    let names: Vec<String> = found.purgeable.iter().map(|p| p.name.clone()).collect();
    if names.is_empty() {
        return Ok(vec![]);
    }
    Ok(vec![Item::new(
        "residual-configs",
        PACKAGES,
        "Residual package configs",
        Action::Privileged(PrivAction::PurgeResidual {
            packages: names.clone(),
        }),
    )
    .describe("Configuration left behind by packages that were removed but not purged.")
    .risk(Risk::Caution)
    .sized(found.purgeable.iter().map(|p| p.size).sum(), names.len())
    .preview(names)])
}

fn scan_kernels(notes: &mut Vec<String>) -> Result<Vec<Item>, String> {
    let report = packages::kernels()?;
    if let Some(fallback) = &report.fallback {
        notes.push(format!(
            "Kernels kept: {} (running) and {fallback} (fallback).",
            report.running
        ));
    }
    Ok(report
        .removable
        .into_iter()
        .map(|k| {
            let blocked = packages::check_kernel_purge(&k).err();
            let mut item = Item::new(
                format!("kernel-{}", k.version),
                PACKAGES,
                format!("Old kernel {}", k.version),
                Action::Privileged(PrivAction::PurgeKernel { version: k.version }),
            )
            .describe(format!(
                "Not running. {} stays installed, plus one fallback.",
                report.running
            ))
            .risk(Risk::Caution)
            .sized(k.size, k.packages.len())
            .estimated()
            .preview(k.packages);
            item.view.blocked = blocked;
            item
        })
        .collect())
}

fn scan_snaps() -> Result<Vec<Item>, String> {
    Ok(packages::disabled_snaps()?
        .into_iter()
        .map(|s| {
            Item::new(
                format!("snap-{}-{}", s.name, s.revision),
                UNIVERSAL,
                format!("{} (revision {})", s.name, s.revision),
                Action::Privileged(PrivAction::SnapRemove {
                    name: s.name.clone(),
                    revision: s.revision.clone(),
                }),
            )
            .describe("Superseded snap revision. Removing it means you cannot run snap revert for this app.")
            .sized(s.size, 1)
            .preview([format!("/var/lib/snapd/snaps/{}_{}.snap", s.name, s.revision)])
            .evidence(vec![
                format!("/var/lib/snapd/snaps/{}_{}.snap", s.name, s.revision).into()
            ])
        })
        .collect())
}

fn scan_flatpak(home: &Path) -> Result<Vec<Item>, String> {
    let Some(flatpak) = runner::find_tool("flatpak") else {
        return Ok(vec![]);
    };
    let bin = flatpak.to_string_lossy().into_owned();
    let mut items = Vec::new();

    // Without a terminal flatpak answers its own prompt with "n", so this only lists.
    let listing = query::run(&bin, &["uninstall", "--unused"], Duration::from_secs(60))?.stdout;
    let unused = parse_flatpak_unused(&listing);
    if !unused.is_empty() {
        let sizes = query::text(
            &bin,
            &["list", "--runtime", "--all", "--columns=application,branch,size"],
        )
        .unwrap_or_default();
        items.push(
            Item::new(
                "flatpak-unused",
                UNIVERSAL,
                "Unused Flatpak runtimes",
                Action::Tool {
                    program: flatpak.clone(),
                    args: ["uninstall", "--unused", "-y", "--noninteractive"]
                        .map(String::from)
                        .to_vec(),
                },
            )
            .describe("Runtimes and extensions that no installed app uses.")
            .sized(unused.iter().map(|r| flatpak_size(&sizes, r)).sum(), unused.len())
            .estimated()
            .preview(unused.iter().map(|(id, branch)| format!("{id} {branch}"))),
        );
    }

    // If the list of installed apps cannot be read, treat nothing as orphaned.
    let installed = query::text(&bin, &["list", "--columns=application"])?;
    let installed: Vec<&str> = installed.lines().map(str::trim).collect();
    let root = home.join(".var/app");
    for path in fsutil::children(&root) {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if !path.is_dir() || path.is_symlink() || !name.contains('.') || installed.contains(&name.as_str()) {
            continue;
        }
        let usage = fsutil::measure(std::slice::from_ref(&path));
        items.push(Item::new(format!("flatpak-data-{name}"), UNIVERSAL, format!("Leftover data of {name}"),
                Action::Trash(vec![Target { path: path.clone(), root: root.clone() }]))
            .describe("The app is no longer installed, but this may hold documents or settings. Moved to Trash; space is freed when you empty it.")
            .risk(Risk::Danger)
            .sized(usage.bytes, usage.files as usize)
            .preview([path.display().to_string()]));
    }
    Ok(items)
}

/// Rows look like ` 1.  org.freedesktop.Platform  21.08  r`.
fn parse_flatpak_unused(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let index = words.next()?.strip_suffix('.')?;
            if index.is_empty() || !index.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let id = words.find(|w| w.matches('.').count() >= 2)?;
            Some((id.to_string(), words.next().unwrap_or_default().to_string()))
        })
        .collect()
}

fn flatpak_size(listing: &str, (id, branch): &(String, String)) -> u64 {
    listing
        .lines()
        .find_map(|l| {
            {
                let mut c = l.split('\t');
                (c.next()?.trim() == id && c.next()?.trim() == branch).then(|| crate::docker::parse_size(c.next()?))
            }
            .flatten()
        })
        .unwrap_or(0)
}

fn scan_logs() -> Vec<Item> {
    let mut items = Vec::new();
    let cutoff = SystemTime::now() - Duration::from_secs(u64::from(JOURNAL_DAYS) * 86400);
    let archived: Vec<PathBuf> = ["/var/log/journal", "/run/log/journal"]
        .iter()
        .flat_map(|d| fsutil::children(Path::new(d)))
        .flat_map(|m| fsutil::children(&m))
        // Archived journal files carry an "@"; active ones are never vacuumed.
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().contains('@')))
        .filter(|p| p.metadata().and_then(|m| m.modified()).is_ok_and(|t| t < cutoff))
        .collect();
    if !archived.is_empty() {
        let usage = fsutil::measure(&archived);
        items.push(
            Item::new(
                "journal",
                LOGS,
                format!("Systemd journal older than {JOURNAL_DAYS} days"),
                Action::Privileged(PrivAction::JournalVacuum { days: JOURNAL_DAYS }),
            )
            .describe(format!(
                "Archived journal files (journalctl --vacuum-time={JOURNAL_DAYS}d)."
            ))
            .sized(usage.bytes, archived.len())
            .estimated()
            .preview(archived.iter().map(|p| p.display().to_string()))
            .evidence(archived),
        );
    }

    let mut system_files = |id: &str, label: &str, text: &str, files: Vec<(PathBuf, u64)>| {
        if files.is_empty() {
            return;
        }
        let paths: Vec<PathBuf> = files.iter().map(|f| f.0.clone()).collect();
        items.push(
            Item::new(
                id,
                LOGS,
                label,
                Action::Privileged(PrivAction::RemoveSystemFiles { paths: paths.clone() }),
            )
            .describe(text)
            .sized(files.iter().map(|f| f.1).sum(), files.len())
            .preview(paths.iter().map(|p| p.display().to_string()))
            .evidence(paths),
        );
    };
    system_files(
        "rotated-logs",
        "Rotated logs",
        "Compressed old logs in /var/log. Current logs are kept.",
        sysfiles::rotated_logs(),
    );
    system_files(
        "crash-reports",
        "Crash reports",
        "Apport crash dumps in /var/crash.",
        sysfiles::crash_reports(),
    );

    let root = PathBuf::from("/tmp");
    let targets: Vec<Target> = idle_entries(Path::new("/tmp"), TMP_IDLE)
        .into_iter()
        .map(|path| Target {
            path,
            root: root.clone(),
        })
        .collect();
    if let Some(mut item) = Item::delete("tmp-files", LOGS, "Your temporary files", targets.clone()) {
        item.action = Action::TempFiles(targets);
        items.push(
            item.describe("Entries you own in /tmp that no program has open and nothing has touched for 24 hours.")
                .risk(Risk::Caution),
        );
    }
    items
}

/// Entries of a temp directory that belong to us, are unused by any process and are idle.
fn idle_entries(dir: &Path, idle: Duration) -> Vec<PathBuf> {
    const RESERVED: &[&str] = &[
        ".",
        "systemd-private",
        "snap-private-tmp",
        "snap.",
        "ssh-",
        "tmux-",
        "pulse-",
        "dbus-",
    ];
    let uid = nix::unistd::getuid().as_raw();
    let Some(cutoff) = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|n| n.saturating_sub(idle).as_secs() as i64)
    else {
        return vec![];
    };
    let open = fsutil::open_paths();
    fsutil::children(dir)
        .into_iter()
        .filter(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            if RESERVED.iter().any(|r| name.starts_with(r)) || open.iter().any(|o| o.starts_with(path)) {
                return false;
            }
            WalkDir::new(path).follow_links(false).into_iter().all(|entry| {
                // Anything unreadable, foreign or special disqualifies the whole entry.
                let Some(m) = entry.ok().and_then(|e| e.metadata().ok()) else {
                    return false;
                };
                let kind = m.file_type();
                let accessed = if m.is_file() { m.atime() } else { 0 };
                m.uid() == uid
                    && !kind.is_socket()
                    && !kind.is_fifo()
                    && m.mtime().max(m.ctime()).max(accessed) < cutoff
            })
        })
        .collect()
}

fn scan_privacy(home: &Path) -> Vec<Item> {
    let share = home.join(".local/share");
    let trash = share.join("Trash");
    let mut items: Vec<Item> = Vec::new();
    items.extend(
        Item::contents_of(
            "thumbnails",
            PRIVACY,
            "Thumbnail cache",
            &[home.join(".cache/thumbnails")],
        )
        .map(|i| i.describe("Image previews; file managers recreate them when needed.")),
    );
    items.extend(
        Item::contents_of(
            "trash",
            PRIVACY,
            "Trash",
            &[trash.join("files"), trash.join("info"), trash.join("expunged")],
        )
        .map(|mut i| {
            i.view.count = fsutil::children(&trash.join("files")).len() as u64;
            i.describe("Permanently deletes everything in your Trash.")
                .risk(Risk::Caution)
        }),
    );

    let mut recent: Vec<Target> = [share.join("recently-used.xbel")]
        .into_iter()
        .filter(|p| p.is_file())
        .map(|path| Target {
            path,
            root: share.clone(),
        })
        .collect();
    let kde = share.join("RecentDocuments");
    recent.extend(fsutil::children(&kde).into_iter().map(|path| Target {
        path,
        root: kde.clone(),
    }));
    items.extend(
        Item::delete("recent-files", PRIVACY, "Recent file history", recent).map(|i| {
            i.describe("The list of recently opened files. The files themselves are not touched.")
                .risk(Risk::Caution)
        }),
    );

    let links = broken_links(home);
    if !links.is_empty() {
        let targets = links
            .iter()
            .map(|p| Target {
                path: p.clone(),
                root: home.to_path_buf(),
            })
            .collect();
        items.push(Item::new("broken-links", PRIVACY, "Broken symbolic links", Action::BrokenLinks(targets))
            .describe("Links in visible folders whose target is gone. Hidden folders and links to removable drives are skipped.")
            .risk(Risk::Caution)
            .sized(0, links.len())
            .preview(links.iter().map(|p| match std::fs::read_link(p) {
                Ok(t) => format!("{} → {}", p.display(), t.display()),
                Err(_) => p.display().to_string(),
            })));
    }
    items
}

fn is_broken_link(path: &Path) -> bool {
    path.is_symlink() && matches!(path.metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// Programs keep intentionally dangling links (browser and editor locks) in
/// hidden folders, and unmounted drives make valid links look broken.
fn broken_links(home: &Path) -> Vec<PathBuf> {
    const SKIP: &[&str] = &["node_modules", "snap", "target", "venv", "__pycache__"];
    WalkDir::new(home)
        .follow_links(false)
        .same_file_system(true)
        .max_depth(8)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            e.depth() == 0 || !(name.starts_with('.') || (e.file_type().is_dir() && SKIP.contains(&name.as_ref())))
        })
        .flatten()
        .filter(|e| e.path_is_symlink() && is_broken_link(e.path()))
        .filter(|e| {
            std::fs::read_link(e.path())
                .is_ok_and(|t| !["/media", "/mnt", "/run", "/proc"].iter().any(|p| t.starts_with(p)))
        })
        .map(|e| e.into_path())
        .collect()
}

struct Browser {
    id: &'static str,
    program: Program,
    caches: &'static [&'static str],
}

const BROWSERS: &[Browser] = &[
    Browser {
        id: "chrome",
        program: Program {
            label: "Google Chrome",
            names: &["chrome", "google-chrome"],
            exe: &["/google/chrome"],
        },
        caches: &[".cache/google-chrome", ".var/app/com.google.Chrome/cache"],
    },
    Browser {
        id: "chromium",
        program: Program {
            label: "Chromium",
            names: &["chromium", "chromium-browser", "chrome"],
            exe: &["/chromium"],
        },
        caches: &[
            ".cache/chromium",
            "snap/chromium/common/.cache/chromium",
            ".var/app/org.chromium.Chromium/cache",
        ],
    },
    Browser {
        id: "firefox",
        program: Program {
            label: "Firefox",
            names: &["firefox", "firefox-bin", "firefox-esr"],
            exe: &["/firefox"],
        },
        caches: &[
            ".cache/mozilla/firefox",
            "snap/firefox/common/.cache/mozilla/firefox",
            ".var/app/org.mozilla.firefox/cache",
        ],
    },
    Browser {
        id: "brave",
        program: Program {
            label: "Brave",
            names: &["brave", "brave-browser"],
            exe: &["/brave"],
        },
        caches: &[".cache/BraveSoftware/Brave-Browser", ".var/app/com.brave.Browser/cache"],
    },
    Browser {
        id: "edge",
        program: Program {
            label: "Microsoft Edge",
            names: &["msedge", "microsoft-edge"],
            exe: &["/msedge"],
        },
        caches: &[".cache/microsoft-edge", ".var/app/com.microsoft.Edge/cache"],
    },
];

fn scan_browsers(home: &Path) -> Vec<Item> {
    let running = Running::snapshot();
    BROWSERS
        .iter()
        .filter_map(|b| {
            let dirs: Vec<PathBuf> = b.caches.iter().map(|c| home.join(c)).collect();
            Item::contents_of(
                &format!("browser-{}", b.id),
                PRIVACY,
                &format!("{} cache", b.program.label),
                &dirs,
            )
            .map(|i| {
                i.describe("Cached web content. Logins, history, bookmarks and cookies are kept.")
                    .guarded(b.program, &running)
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn cleans_contents_but_keeps_directory_and_new_files() {
        let cache = safety::test_home().join("ct/.cache/app");
        fs::create_dir_all(cache.join("a")).unwrap();
        fs::write(cache.join("a/f"), vec![1u8; 8192]).unwrap();
        let item = Item::contents_of("x", PRIVACY, "x", std::slice::from_ref(&cache)).unwrap();
        fs::write(cache.join("created-after-scan"), "x").unwrap();
        let freed = apply(item.action).unwrap();
        assert_eq!(freed, item.view.size);
        assert!(freed >= 8192);
        assert!(!cache.join("a").exists() && cache.join("created-after-scan").exists());
    }

    #[test]
    fn refuses_targets_outside_root() {
        let home = safety::test_home().join("ct2");
        fs::create_dir_all(home.join("cache")).unwrap();
        fs::write(home.join("keep"), "x").unwrap();
        let bad = Action::Delete(vec![Target {
            path: home.join("keep"),
            root: home.join("cache"),
        }]);
        assert!(apply(bad).is_err());
        assert!(home.join("keep").exists());
    }

    #[test]
    fn broken_link_detection() {
        let home = safety::test_home().join("ct3");
        fs::create_dir_all(home.join(".config")).unwrap();
        fs::write(home.join("real"), "x").unwrap();
        symlink(home.join("real"), home.join("good")).unwrap();
        symlink(home.join("gone"), home.join("bad")).unwrap();
        symlink("/media/usb/file", home.join("usb")).unwrap();
        symlink("host-1234", home.join(".config/SingletonLock")).unwrap();
        assert_eq!(broken_links(&home), [home.join("bad")]);
        // A link repaired between scan and clean must survive.
        fs::write(home.join("gone"), "x").unwrap();
        let t = Target {
            path: home.join("bad"),
            root: home.clone(),
        };
        apply(Action::BrokenLinks(vec![t])).unwrap();
        assert!(home.join("bad").is_symlink());
    }

    #[test]
    fn recent_tmp_files_are_not_offered() {
        let d = tempfile::Builder::new().prefix("ks-test").tempdir_in("/tmp").unwrap();
        assert!(!idle_entries(Path::new("/tmp"), TMP_IDLE).contains(&d.path().to_path_buf()));
    }

    #[test]
    fn open_sockets_and_reserved_names_are_not_idle() {
        let d = tempfile::tempdir().unwrap();
        for f in ["stale", "held", "ssh-agent"] {
            fs::write(d.path().join(f), "x").unwrap();
        }
        fs::create_dir(d.path().join("srv")).unwrap();
        let _socket = std::os::unix::net::UnixListener::bind(d.path().join("srv/s")).unwrap();
        let _held = fs::File::open(d.path().join("held")).unwrap();
        std::thread::sleep(Duration::from_millis(1100)); // timestamps have second granularity
        assert_eq!(idle_entries(d.path(), Duration::ZERO), [d.path().join("stale")]);
    }

    #[test]
    fn flatpak_listing() {
        let out = "\n        ID                           Branch  Op\n 1.     org.freedesktop.Platform.GL.default  21.08  r\n 2. [-] org.gnome.Platform  42  r\n\nProceed with these changes to the system installation? [Y/n]: n\n";
        assert_eq!(
            parse_flatpak_unused(out),
            [
                ("org.freedesktop.Platform.GL.default".to_string(), "21.08".to_string()),
                ("org.gnome.Platform".to_string(), "42".to_string()),
            ]
        );
        assert!(parse_flatpak_unused("Nothing unused to uninstall\n").is_empty());
        let sizes = "org.gnome.Platform\t42\t1.5\u{a0}GB\n";
        assert_eq!(
            flatpak_size(sizes, &("org.gnome.Platform".into(), "42".into())),
            1_500_000_000
        );
    }
}
