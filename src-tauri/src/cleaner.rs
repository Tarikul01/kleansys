//! Dry-run scanner and executor behind the System and Developer cleaners.
//!
//! A scan produces items whose exact targets stay in backend memory. The
//! frontend can only ask for scanned item ids, and numbered parts of them, to be
//! cleaned, so what was shown in the preview is all that can be removed.

use crate::fsutil::{self, Program, Running};
use crate::runner::{self, Stream};
use crate::{devcache, privileged, safety};
use kleansys_helper::{packages, query, sysfiles, PrivAction};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, State};
use walkdir::WalkDir;

const PREVIEW_LIMIT: usize = 200;
/// Parts beyond this many are offered as one combined last part.
const PART_LIMIT: usize = 200;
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
    /// Program that blocks the item and that KleanSys may close on request.
    pub closable: Option<&'static str>,
    pub preview: Vec<String>,
    /// Pieces that can be cleaned separately; empty when it is all or nothing.
    pub parts: Vec<PartView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PartView {
    pub label: String,
    /// Where it is, when the label does not already say so.
    pub detail: String,
    pub size: u64,
}

/// Targets that are offered as one part.
#[derive(Debug, Clone)]
pub struct Group {
    pub label: String,
    pub detail: String,
    pub targets: Vec<Target>,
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
    /// Caches of programs that are not known by name, so check they are unused.
    IdleCaches(Vec<Target>),
    Tool {
        program: PathBuf,
        args: Vec<String>,
    },
    Privileged(PrivAction),
}

impl Action {
    /// Keep only the entries at `keep`. Fails for commands that cannot be narrowed.
    fn retain(&mut self, keep: &HashSet<usize>) -> Result<(), String> {
        fn pick<T>(list: &mut Vec<T>, keep: &HashSet<usize>) {
            let mut index = 0;
            list.retain(|_| {
                index += 1;
                keep.contains(&(index - 1))
            });
        }
        match self {
            Self::Delete(t) | Self::Trash(t) | Self::BrokenLinks(t) | Self::TempFiles(t) | Self::IdleCaches(t) => {
                pick(t, keep)
            }
            Self::Privileged(PrivAction::PurgeResidual { packages }) => pick(packages, keep),
            Self::Privileged(PrivAction::RemoveSystemFiles { paths } | PrivAction::EmptyLogs { paths }) => {
                pick(paths, keep)
            }
            Self::Tool { .. } | Self::Privileged(_) => return Err("can only be cleaned as a whole".into()),
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct Item {
    pub view: ItemView,
    pub action: Action,
    pub guard: Option<Program>,
    /// Files a root command should remove; re-measured afterwards so that the
    /// reported result is what was freed, not what was hoped for.
    pub evidence: Vec<PathBuf>,
    /// For each of `view.parts`, the positions of its entries in `action`.
    members: Vec<Vec<usize>>,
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
                closable: None,
                preview: vec![],
                parts: vec![],
            },
            action,
            guard: None,
            evidence: vec![],
            members: vec![],
        }
    }

    /// Offer the entries of the action in separately selectable parts, largest
    /// first. A single part is no choice, so it leaves the item whole.
    fn parts(mut self, mut parts: Vec<(PartView, Vec<usize>)>) -> Self {
        if parts.len() < 2 {
            return self;
        }
        parts.sort_by_key(|(p, _)| std::cmp::Reverse(p.size));
        if parts.len() > PART_LIMIT {
            let rest = parts.split_off(PART_LIMIT - 1);
            let view = PartView {
                label: format!("{} smaller entries", rest.len()),
                detail: String::new(),
                size: rest.iter().map(|(p, _)| p.size).sum(),
            };
            parts.push((view, rest.into_iter().flat_map(|(_, m)| m).collect()));
        }
        (self.view.parts, self.members) = parts.into_iter().unzip();
        self
    }

    /// One part per entry of the action, in the same order.
    fn part_per_entry(self, entries: impl IntoIterator<Item = (String, u64)>) -> Self {
        let parts = entries.into_iter().enumerate().map(|(i, (label, size))| {
            let detail = String::new();
            (PartView { label, detail, size }, vec![i])
        });
        self.parts(parts.collect())
    }

    /// Make the item all or nothing.
    pub fn whole(mut self) -> Self {
        self.view.parts.clear();
        self.members.clear();
        self
    }

    /// Reduce the item to the given parts, numbered as in `view.parts`.
    fn narrow(mut self, parts: &[usize]) -> Result<Self, String> {
        let chosen: HashSet<usize> = parts.iter().copied().collect();
        if chosen.is_empty() || chosen.iter().any(|&i| i >= self.members.len()) {
            return Err(format!("{}: that selection was not in the last scan.", self.view.label));
        }
        if chosen.len() == self.members.len() {
            return Ok(self);
        }
        let keep: HashSet<usize> = chosen.iter().flat_map(|&i| self.members[i].iter().copied()).collect();
        self.action.retain(&keep)?;
        if let Action::Privileged(PrivAction::RemoveSystemFiles { paths } | PrivAction::EmptyLogs { paths }) =
            &self.action
        {
            self.evidence = paths.clone();
        }
        self.view.size = chosen.iter().map(|&i| self.view.parts[i].size).sum();
        self.view.label = format!("{} ({} of {} parts)", self.view.label, chosen.len(), self.members.len());
        Ok(self)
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
    /// directories themselves. `None` when there is nothing to clean. Parts are
    /// the directories or, if only one has contents, the entries inside it.
    pub fn contents_of(id: &str, category: &'static str, label: &str, dirs: &[PathBuf]) -> Option<Self> {
        let mut groups: Vec<Group> = dirs.iter().filter_map(|d| Group::contents(d)).collect();
        if groups.len() == 1 {
            groups = groups.remove(0).targets.into_iter().map(Group::single).collect();
        }
        Self::grouped(id, category, label, groups)
    }

    /// Item that deletes all targets, one part per target.
    pub fn delete(id: &str, category: &'static str, label: &str, targets: Vec<Target>) -> Option<Self> {
        Self::grouped(id, category, label, targets.into_iter().map(Group::single).collect())
    }

    /// Item that deletes the targets of all groups, one part per group.
    pub fn grouped(id: &str, category: &'static str, label: &str, groups: Vec<Group>) -> Option<Self> {
        if groups.is_empty() {
            return None;
        }
        let paths: Vec<Vec<PathBuf>> = groups.iter().map(|g| paths_of(&g.targets)).collect();
        let (sizes, usage) = fsutil::measure_groups(&paths);
        let mut targets = Vec::new();
        let mut parts = Vec::new();
        for (group, usage) in groups.into_iter().zip(sizes) {
            let start = targets.len();
            targets.extend(group.targets);
            let view = PartView {
                label: group.label,
                detail: group.detail,
                size: usage.bytes,
            };
            parts.push((view, (start..targets.len()).collect()));
        }
        Some(
            Self::new(id, category, label, Action::Delete(targets))
                .sized(usage.bytes, usage.files as usize)
                .preview(paths.iter().flatten().map(|p| p.display().to_string()))
                .parts(parts),
        )
    }
}

impl Group {
    fn single(target: Target) -> Self {
        Self {
            label: tilde(&target.path),
            detail: String::new(),
            targets: vec![target],
        }
    }

    /// Everything inside `dir`; `None` when there is nothing.
    pub fn contents(dir: &Path) -> Option<Self> {
        let targets: Vec<Target> = fsutil::children(dir)
            .into_iter()
            .map(|path| Target {
                path,
                root: dir.to_path_buf(),
            })
            .collect();
        (!targets.is_empty()).then(|| Self {
            label: tilde(dir),
            detail: String::new(),
            targets,
        })
    }

    fn named(mut self, label: &str) -> Self {
        self.detail = std::mem::replace(&mut self.label, label.to_string());
        self
    }
}

/// Shorten paths in the home directory to `~/…` for display.
pub fn tilde(path: &Path) -> String {
    match safety::home().ok().and_then(|h| path.strip_prefix(h).ok()) {
        Some(rel) => format!("~/{}", rel.display()),
        None => path.display().to_string(),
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

/// What the user ticked: a scanned item, or only some of its parts.
#[derive(Debug, Deserialize)]
pub struct Pick {
    id: String,
    parts: Option<Vec<usize>>,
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
    crate::release_memory();
    let views = items.iter().map(|i| i.view.clone()).collect();
    state.scans.lock().map_err(|e| e.to_string())?.insert(scope, items);
    Ok(ScanReport { items: views, notes })
}

#[tauri::command]
pub async fn clean_items(
    app: AppHandle,
    scope: Scope,
    picks: Vec<Pick>,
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
    let selected = select(scanned, &picks)?;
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

/// Match the picks with the scan. One bad pick rejects the whole request.
fn select(scanned: Vec<Item>, picks: &[Pick]) -> Result<Vec<Item>, String> {
    scanned
        .into_iter()
        .filter_map(|item| {
            let pick = picks.iter().find(|p| p.id == item.view.id)?;
            Some(match &pick.parts {
                Some(parts) => item.narrow(parts),
                None => Ok(item),
            })
        })
        .collect()
}

/// Close the browser that blocks a scanned item, at the user's request.
#[tauri::command]
pub async fn close_blocking_program(id: String, state: State<'_, CleanerState>) -> Result<(), String> {
    let program = state
        .scans
        .lock()
        .map_err(|e| e.to_string())?
        .values()
        .flatten()
        .find(|i| i.view.id == id && i.view.closable.is_some())
        .and_then(|i| i.guard)
        .ok_or("Scan again first.")?;
    tauri::async_runtime::spawn_blocking(move || fsutil::close(&program))
        .await
        .map_err(|e| e.to_string())?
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
pub fn apply(action: Action) -> Result<u64, String> {
    let mut errors = Vec::new();
    let (targets, trash) = match action {
        Action::Delete(t) => (t, false),
        Action::Trash(t) => (t, true),
        Action::BrokenLinks(t) => (t.into_iter().filter(|t| is_broken_link(&t.path)).collect(), false),
        Action::TempFiles(t) => {
            let still_idle = idle_entries(Path::new("/tmp"), TMP_IDLE);
            (t.into_iter().filter(|t| still_idle.contains(&t.path)).collect(), false)
        }
        Action::IdleCaches(t) => {
            let open = fsutil::open_paths();
            let (used, idle): (Vec<_>, Vec<_>) = t.into_iter().partition(|t| fsutil::in_use(&t.path, &open));
            errors.extend(used.iter().map(|t| format!("{} is in use now", tilde(&t.path))));
            (idle, false)
        }
        Action::Tool { .. } | Action::Privileged(_) => return Err("not a filesystem action".into()),
    };
    let before = fsutil::measure(&paths_of(&targets)).bytes;
    let total = targets.len() + errors.len();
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
            total
        )),
    }
}

// -------------------------------------------------------------- system scan

const PACKAGES: &str = "Packages & kernels";
const UNIVERSAL: &str = "Snap & Flatpak";
const LOGS: &str = "Logs & temporary files";
const APPS: &str = "Application caches";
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
    add("Application caches", Ok(scan_app_caches(&home, &mut extra)));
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
    .preview(names)
    .part_per_entry(found.purgeable.iter().map(|p| (p.name.clone(), p.size)))])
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
            .part_per_entry(files.iter().map(|(p, size)| (p.display().to_string(), *size)))
            .evidence(paths),
        );
    };
    system_files(
        "rotated-logs",
        "Rotated logs",
        "Old logs in /var/log that were replaced by newer ones.",
        sysfiles::rotated_logs(),
    );
    system_files(
        "crash-reports",
        "Crash reports",
        "Apport crash dumps in /var/crash.",
        sysfiles::crash_reports(),
    );

    let current = sysfiles::current_logs();
    if !current.is_empty() {
        let paths: Vec<PathBuf> = current.iter().map(|f| f.0.clone()).collect();
        items.push(
            Item::new(
                "current-logs",
                LOGS,
                "Current system logs",
                Action::Privileged(PrivAction::EmptyLogs { paths: paths.clone() }),
            )
            .describe(
                "Emptied, not deleted, so logging goes on. You lose the messages that help to find recent problems.",
            )
            .risk(Risk::Caution)
            .sized(current.iter().map(|f| f.1).sum(), current.len())
            .preview(paths.iter().map(|p| p.display().to_string()))
            .part_per_entry(current.iter().map(|(p, size)| (p.display().to_string(), *size)))
            .evidence(paths),
        );
    }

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

/// Parts of ~/.cache that other items cover, or that hold more than a cache.
const OTHER_CACHES: &[&str] = &[
    "google-chrome",
    "chromium",
    "mozilla",
    "bravesoftware",
    "microsoft-edge",
    "thumbnails",
    "yarn",
    "pnpm",
    "pip",
    "uv",
    "pypoetry",
    "go-build",
    "jetbrains",
];
/// Used by the running desktop, which does not expect them to disappear.
const DESKTOP_CACHES: &[&str] = &["tracker", "tracker3", "ibus", "dconf", "at-spi", "at-spi2-core", "vim"];
/// Not fetched again on their own, or many gigabytes to download.
const COSTLY_CACHES: &[&str] = &[
    "huggingface",
    "torch",
    "whisper",
    "ms-playwright",
    "ms-playwright-go",
    "puppeteer",
    "cypress",
    "selenium",
    "electron",
    "electron-builder",
    "bazel",
    "nix",
];

/// Every other folder of ~/.cache, one part each.
fn scan_app_caches(home: &Path, notes: &mut Vec<String>) -> Vec<Item> {
    let root = home.join(".cache");
    let open = fsutil::open_paths();
    let (mut cheap, mut costly, mut kept) = (Vec::new(), Vec::new(), Vec::new());
    for path in fsutil::children(&root) {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let lower = name.to_lowercase();
        let listed = |list: &[&str]| list.contains(&lower.as_str());
        if listed(OTHER_CACHES) || path.is_symlink() || fsutil::measure(std::slice::from_ref(&path)).files == 0 {
            continue;
        }
        if listed(DESKTOP_CACHES) || lower.starts_with("keyring") || fsutil::in_use(&path, &open) {
            kept.push(name);
            continue;
        }
        let list = if listed(COSTLY_CACHES) { &mut costly } else { &mut cheap };
        list.push(Target {
            path,
            root: root.clone(),
        });
    }
    if !kept.is_empty() {
        notes.push(format!(
            "App caches left out because the desktop or a running app uses them: {}.",
            kept.join(", ")
        ));
    }
    let item = |id, label, text: &str, risk, targets: Vec<Target>| {
        let mut item = Item::delete(id, APPS, label, targets.clone())?;
        // Parts refer to positions, which are the same in both actions.
        item.action = Action::IdleCaches(targets);
        Some(item.describe(text).risk(risk))
    };
    [
        item(
            "app-caches",
            "App caches",
            "Folders in ~/.cache. Apps create them again when needed.",
            Risk::Safe,
            cheap,
        ),
        item(
            "app-downloads",
            "Downloaded models and tools",
            "Large downloads kept by developer and AI tools. You may have to install or download them again.",
            Risk::Caution,
            costly,
        ),
    ]
    .into_iter()
    .flatten()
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
        Item::grouped("trash", PRIVACY, "Trash", trash_groups(&trash)).map(|mut i| {
            i.view.count = fsutil::children(&trash.join("files")).len() as u64;
            i.describe("Permanently deletes what you select from your Trash.")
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
        let shown: Vec<String> = links
            .iter()
            .map(|p| match std::fs::read_link(p) {
                Ok(t) => format!("{} → {}", tilde(p), t.display()),
                Err(_) => tilde(p),
            })
            .collect();
        items.push(Item::new("broken-links", PRIVACY, "Broken symbolic links", Action::BrokenLinks(targets))
            .describe("Links in visible folders whose target is gone. Hidden folders and links to removable drives are skipped.")
            .risk(Risk::Caution)
            .sized(0, links.len())
            .preview(shown.iter().cloned())
            .part_per_entry(shown.into_iter().map(|l| (l, 0))));
    }
    items
}

/// Each trashed file together with the record of where it came from, so that a
/// partly emptied Trash stays consistent. Stray records form a last group.
fn trash_groups(trash: &Path) -> Vec<Group> {
    let [files, info, expunged] = ["files", "info", "expunged"].map(|d| trash.join(d));
    let inside = |root: &Path, path: PathBuf| Target {
        path,
        root: root.to_path_buf(),
    };
    let mut records: HashSet<PathBuf> = fsutil::children(&info).into_iter().collect();
    let mut groups: Vec<Group> = Vec::new();
    for path in fsutil::children(&files) {
        let name = path.file_name().unwrap_or_default().to_os_string();
        let mut record = name.clone();
        record.push(".trashinfo");
        let record = info.join(record);
        let mut targets = vec![inside(&files, path)];
        if records.remove(&record) {
            targets.push(inside(&info, record));
        }
        groups.push(Group {
            label: name.to_string_lossy().into_owned(),
            detail: String::new(),
            targets,
        });
    }
    let mut stray: Vec<Target> = records.into_iter().map(|p| inside(&info, p)).collect();
    stray.extend(fsutil::children(&expunged).into_iter().map(|p| inside(&expunged, p)));
    if !stray.is_empty() {
        groups.push(Group {
            label: "Leftover Trash records".into(),
            detail: String::new(),
            targets: stray,
        });
    }
    groups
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
    /// Profile folders. Only the graphics caches and crash reports named below
    /// are ever taken from them; everything else there is user data.
    profiles: &'static [&'static str],
}

/// Graphics caches of Chromium browsers, in the profile folder itself and in
/// each profile. Rebuilt on the next start.
const GRAPHICS_CACHES: &[&str] = &[
    "GPUCache",
    "GPUPersistentCache",
    "DawnGraphiteCache",
    "DawnWebGPUCache",
    "ShaderCache",
    "GrShaderCache",
    "GraphiteDawnCache",
];
/// Chromium keeps the first four, Firefox `pending` and `submitted`.
const CRASH_DIRS: &[&str] = &["new", "pending", "completed", "attachments", "submitted"];

const BROWSERS: &[Browser] = &[
    Browser {
        id: "chrome",
        program: Program {
            label: "Google Chrome",
            names: &["chrome", "google-chrome"],
            exe: &["/google/chrome", "/app/extra/chrome"],
        },
        caches: &[".cache/google-chrome", ".var/app/com.google.Chrome/cache"],
        profiles: &[".config/google-chrome"],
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
        profiles: &[".config/chromium", "snap/chromium/common/chromium"],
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
        profiles: &[".mozilla/firefox", "snap/firefox/common/.mozilla/firefox"],
    },
    Browser {
        id: "brave",
        program: Program {
            label: "Brave",
            names: &["brave", "brave-browser"],
            exe: &["/brave"],
        },
        caches: &[".cache/BraveSoftware/Brave-Browser", ".var/app/com.brave.Browser/cache"],
        profiles: &[".config/BraveSoftware/Brave-Browser"],
    },
    Browser {
        id: "edge",
        program: Program {
            label: "Microsoft Edge",
            names: &["msedge", "microsoft-edge"],
            exe: &["/msedge"],
        },
        caches: &[".cache/microsoft-edge", ".var/app/com.microsoft.Edge/cache"],
        profiles: &[".config/microsoft-edge"],
    },
];

fn scan_browsers(home: &Path) -> Vec<Item> {
    let running = Running::snapshot();
    BROWSERS
        .iter()
        .filter_map(|b| {
            Item::grouped(
                &format!("browser-{}", b.id),
                PRIVACY,
                &format!("{} cache", b.program.label),
                browser_groups(home, b),
            )
            .map(|i| {
                let mut i = i
                    .describe("Cached web content and crash reports. Logins, history, bookmarks and cookies are kept.")
                    .guarded(b.program, &running);
                i.view.closable = i.view.blocked.as_ref().map(|_| b.program.label);
                i
            })
        })
        .collect()
}

fn browser_groups(home: &Path, browser: &Browser) -> Vec<Group> {
    // Caches are kept per profile, so "Default" alone would say nothing.
    let mut caches: BTreeMap<PathBuf, Target> = BTreeMap::new();
    for root in browser.caches.iter().map(|c| home.join(c)) {
        for child in fsutil::children(&root) {
            let inner = if child.is_dir() && !child.is_symlink() {
                fsutil::children(&child)
            } else {
                vec![child]
            };
            caches.extend(inner.into_iter().map(|path| {
                let root = root.clone();
                (path.clone(), Target { path, root })
            }));
        }
    }
    let mut groups: Vec<Group> = caches
        .into_values()
        .map(|t| {
            let name = t.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let label = match name.as_str() {
                "Cache" | "cache2" => "Web page cache",
                "Code Cache" | "startupCache" => "Compiled script cache",
                other => other,
            };
            Group::single(t).named(label)
        })
        .collect();

    for base in browser.profiles.iter().map(|p| home.join(p)) {
        let profiles = fsutil::children(&base).into_iter().filter(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            (name == "Default" || name.starts_with("Profile ")) && p.is_dir() && !p.is_symlink()
        });
        for dir in std::iter::once(base.clone()).chain(profiles) {
            let found: Vec<Target> = GRAPHICS_CACHES
                .iter()
                .filter_map(|c| Group::contents(&dir.join(c)))
                .flat_map(|g| g.targets)
                .collect();
            groups.extend(folder_group("Graphics cache", &dir, found));
        }
        let crashes = base.join("Crash Reports");
        let found: Vec<Target> = CRASH_DIRS
            .iter()
            .filter_map(|c| Group::contents(&crashes.join(c)))
            .flat_map(|g| g.targets)
            .collect();
        groups.extend(folder_group("Crash logs", &crashes, found));
    }
    groups
}

fn folder_group(label: &str, dir: &Path, targets: Vec<Target>) -> Option<Group> {
    (!targets.is_empty()).then(|| Group {
        label: label.to_string(),
        detail: tilde(dir),
        targets,
    })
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

    fn write(path: PathBuf, size: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![1u8; size]).unwrap();
    }

    fn part(item: &Item, label: &str) -> usize {
        let found = item.view.parts.iter().position(|p| p.label == label);
        found.unwrap_or_else(|| panic!("no part {label:?} in {:?}", item.view.parts))
    }

    #[test]
    fn cleans_only_the_chosen_browser_parts() {
        let home = safety::test_home().join("parts");
        let cache = home.join(".cache/BraveSoftware/Brave-Browser/Default");
        let config = home.join(".config/BraveSoftware/Brave-Browser");
        write(cache.join("Cache/Cache_Data/f"), 40_000);
        write(cache.join("Code Cache/js/f"), 20_000);
        write(config.join("Default/GPUCache/data_0"), 8_000);
        write(config.join("Crash Reports/completed/a.dmp"), 4_000);
        write(config.join("Crash Reports/settings.dat"), 40);
        write(config.join("Default/Login Data"), 4_000);
        write(config.join("Default/History"), 4_000);

        let brave = BROWSERS.iter().find(|b| b.id == "brave").unwrap();
        let item = Item::grouped("b", PRIVACY, "Brave cache", browser_groups(&home, brave)).unwrap();
        assert_eq!(item.view.parts.len(), 4, "{:?}", item.view.parts);
        assert_eq!(item.view.size, item.view.parts.iter().map(|p| p.size).sum::<u64>());

        let picks = [part(&item, "Compiled script cache"), part(&item, "Crash logs")];
        let narrowed = item.clone().narrow(&picks).unwrap();
        assert_eq!(narrowed.view.label, "Brave cache (2 of 4 parts)");
        assert_eq!(apply(narrowed.action).unwrap(), narrowed.view.size);
        assert!(!cache.join("Code Cache").exists() && !config.join("Crash Reports/completed/a.dmp").exists());
        assert!(cache.join("Cache/Cache_Data/f").exists() && config.join("Default/GPUCache/data_0").exists());

        apply(item.action).unwrap();
        assert!(!cache.join("Cache").exists() && !config.join("Default/GPUCache/data_0").exists());
        for kept in ["Default/Login Data", "Default/History", "Crash Reports/settings.dat"] {
            assert!(config.join(kept).exists(), "{kept}");
        }
    }

    #[test]
    fn app_caches_leave_out_used_and_covered_ones() {
        let home = safety::test_home().join("app-caches");
        let cache = home.join(".cache");
        for f in [
            "fontconfig/a",
            "copilot/b",
            "busy/held",
            "tracker3/db",
            "ibus/x",
            "google-chrome/Default/Cache/f",
            "pypoetry/virtualenvs/p",
            "huggingface/model",
        ] {
            write(cache.join(f), 5_000);
        }
        fs::create_dir_all(cache.join("empty")).unwrap();
        fs::create_dir_all(cache.join("sock")).unwrap();
        write(cache.join("sock/file"), 10);
        let _socket = std::os::unix::net::UnixListener::bind(cache.join("sock/s")).unwrap();
        let held = fs::File::open(cache.join("busy/held")).unwrap();

        let mut notes = Vec::new();
        let items = scan_app_caches(&home, &mut notes);
        let labels = |i: usize| {
            items[i]
                .view
                .preview
                .iter()
                .map(|p| p.rsplit('/').next().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(items.len(), 2);
        assert_eq!(labels(0), ["copilot", "fontconfig"]);
        assert_eq!((labels(1), items[1].view.risk), (vec!["huggingface"], Risk::Caution));
        for kept in ["busy", "tracker3", "ibus", "sock"] {
            assert!(notes[0].contains(kept), "{kept}: {notes:?}");
        }

        // In use only since the scan: refused, while the others still go.
        let late = fs::File::open(cache.join("copilot/b")).unwrap();
        let error = apply(items[0].action.clone()).unwrap_err();
        assert!(error.starts_with("1 of 2") && error.contains("copilot"), "{error}");
        assert!(cache.join("copilot/b").exists() && !cache.join("fontconfig").exists());
        drop((held, late));
    }

    #[test]
    fn trashed_files_go_with_their_record() {
        let trash = safety::test_home().join("parts-trash/Trash");
        for name in ["a.txt", "b.txt"] {
            write(trash.join("files").join(name), 5_000);
            write(trash.join(format!("info/{name}.trashinfo")), 50);
        }
        write(trash.join("info/gone.trashinfo"), 50);
        let item = Item::grouped("t", PRIVACY, "Trash", trash_groups(&trash)).unwrap();
        assert_eq!(item.view.parts.len(), 3);
        let only_a = item.clone().narrow(&[part(&item, "a.txt")]).unwrap();
        apply(only_a.action).unwrap();
        assert!(!trash.join("files/a.txt").exists() && !trash.join("info/a.txt.trashinfo").exists());
        assert!(trash.join("files/b.txt").exists() && trash.join("info/b.txt.trashinfo").exists());
        assert!(trash.join("info/gone.trashinfo").exists());
    }

    #[test]
    fn root_actions_are_narrowed_with_their_evidence() {
        let paths: Vec<PathBuf> = ["/var/crash/a", "/var/crash/b", "/var/crash/c"]
            .map(Into::into)
            .to_vec();
        let item = Item::new(
            "crash",
            LOGS,
            "Crash reports",
            Action::Privileged(PrivAction::RemoveSystemFiles { paths: paths.clone() }),
        )
        .sized(60, 3)
        .part_per_entry(
            paths
                .iter()
                .zip([10, 30, 20])
                .map(|(p, s)| (p.display().to_string(), s)),
        )
        .evidence(paths);
        // Parts are listed largest first, so numbers must not be taken as positions.
        assert_eq!(item.view.parts[0].label, "/var/crash/b");
        let narrowed = item.narrow(&[0, 2]).unwrap();
        let want: Vec<PathBuf> = vec!["/var/crash/a".into(), "/var/crash/b".into()];
        assert_eq!((narrowed.view.size, &narrowed.evidence), (40, &want));
        assert!(
            matches!(narrowed.action, Action::Privileged(PrivAction::RemoveSystemFiles { paths }) if paths == want)
        );
    }

    #[test]
    fn bad_part_selections_are_refused() {
        let home = safety::test_home().join("parts-bad");
        write(home.join("c/a"), 10);
        write(home.join("c/b"), 10);
        let item = Item::contents_of("x", PRIVACY, "x", &[home.join("c")]).unwrap();
        for bad in [vec![], vec![2], vec![0, 9]] {
            let pick = Pick {
                id: "x".into(),
                parts: Some(bad),
            };
            assert!(select(vec![item.clone()], &[pick]).is_err());
        }
        let whole = Item::new("apt", PACKAGES, "apt", Action::Privileged(PrivAction::AptClean));
        assert!(whole.narrow(&[0]).is_err());
        let unknown = Pick {
            id: "other".into(),
            parts: None,
        };
        assert!(select(vec![item], &[unknown]).unwrap().is_empty());
    }

    #[test]
    fn long_lists_end_in_a_combined_part() {
        let n = PART_LIMIT + 50;
        let packages: Vec<String> = (0..n).map(|i| format!("p{i}")).collect();
        let action = Action::Privileged(PrivAction::PurgeResidual {
            packages: packages.clone(),
        });
        let item = Item::new("r", PACKAGES, "r", action).part_per_entry(packages.into_iter().map(|p| (p, 1)));
        assert_eq!(item.view.parts.len(), PART_LIMIT);
        assert_eq!(item.members.iter().map(Vec::len).sum::<usize>(), n);
        assert_eq!(item.view.parts.iter().map(|p| p.size).sum::<u64>(), n as u64);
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
