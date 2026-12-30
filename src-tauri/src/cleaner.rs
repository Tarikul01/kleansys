//! Dry-run scanner and executor behind the System and Developer cleaners.
//!
//! A scan produces items whose exact targets stay in backend memory. The
//! frontend can only ask for scanned item ids, and numbered parts of them, to be
//! cleaned, so what was shown in the preview is all that can be removed.

use crate::fsutil::{self, Program, Running};
use crate::runner::{self, Stream};
use crate::{devcache, privileged, safety, scan};
use kleansys_helper::PrivAction;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{AppHandle, State};

const PREVIEW_LIMIT: usize = 200;
/// Parts beyond this many are offered as one combined last part.
pub const PART_LIMIT: usize = 200;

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
    #[cfg(unix)]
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
    /// Only an administrator can look inside, so the size is not known yet.
    pub size_unknown: bool,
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
    #[cfg(unix)]
    Trash(Vec<Target>),
    #[cfg(unix)]
    BrokenLinks(Vec<Target>),
    TempFiles(Vec<Target>),
    /// Caches of programs that are not known by name, so check they are unused.
    IdleCaches(Vec<Target>),
    #[cfg(unix)]
    Tool {
        program: PathBuf,
        args: Vec<String>,
    },
    /// Files in the pnpm store that no project links to.
    #[cfg(unix)]
    PnpmStore {
        pnpm: Option<PathBuf>,
        store: PathBuf,
    },
    Privileged(PrivAction),
}

impl Action {
    /// Keep only the entries at `keep`. Fails for commands that cannot be narrowed.
    fn retain(&mut self, keep: &HashSet<usize>) -> Result<(), String> {
        match self {
            Self::Delete(t) | Self::TempFiles(t) | Self::IdleCaches(t) => kleansys_helper::pick(t, keep),
            #[cfg(unix)]
            Self::Trash(t) | Self::BrokenLinks(t) => kleansys_helper::pick(t, keep),
            Self::Privileged(action) => {
                if !action.retain(keep) {
                    return Err("can only be cleaned as a whole".into());
                }
            }
            #[cfg(unix)]
            Self::Tool { .. } | Self::PnpmStore { .. } => return Err("can only be cleaned as a whole".into()),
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
    pub(crate) members: Vec<Vec<usize>>,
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
                size_unknown: false,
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
    pub(crate) fn parts(mut self, mut parts: Vec<(PartView, Vec<usize>)>) -> Self {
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
    pub(crate) fn part_per_entry(self, entries: impl IntoIterator<Item = (String, u64)>) -> Self {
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
    pub(crate) fn narrow(mut self, parts: &[usize]) -> Result<Self, String> {
        let chosen: HashSet<usize> = parts.iter().copied().collect();
        if chosen.is_empty() || chosen.iter().any(|&i| i >= self.members.len()) {
            return Err(format!("{}: that selection was not in the last scan.", self.view.label));
        }
        if chosen.len() == self.members.len() {
            return Ok(self);
        }
        let keep: HashSet<usize> = chosen.iter().flat_map(|&i| self.members[i].iter().copied()).collect();
        self.action.retain(&keep)?;
        if let Action::Privileged(action) = &self.action {
            if let Some(paths) = action.files() {
                self.evidence = paths.to_vec();
            }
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

    /// Placeholder for something that is worth showing although it is empty.
    pub fn nothing(id: &str, category: &'static str, label: &str, why: &str) -> Self {
        let mut item = Self::new(id, category, label, Action::Delete(vec![]));
        item.view.blocked = Some(why.to_string());
        item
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
    pub(crate) fn single(target: Target) -> Self {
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

    #[cfg(unix)]
    pub(crate) fn named(mut self, label: &str) -> Self {
        self.detail = std::mem::replace(&mut self.label, label.to_string());
        self
    }
}

/// Shorten paths in the home directory to `~/…` for display.
pub fn tilde(path: &Path) -> String {
    match safety::home().ok().and_then(|h| path.strip_prefix(h).ok()) {
        Some(rel) => format!("~{}{}", std::path::MAIN_SEPARATOR, rel.display()),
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
    pub(crate) id: String,
    pub(crate) parts: Option<Vec<usize>>,
}

#[tauri::command]
pub async fn scan_items(scope: Scope, state: State<'_, CleanerState>) -> Result<ScanReport, String> {
    let (items, notes) = tauri::async_runtime::spawn_blocking(move || {
        let mut notes = Vec::new();
        let items = match scope {
            Scope::System => scan::system(&mut notes)?,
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
        results.push(finish(
            &app,
            item,
            outcome.map(|freed| freed.unwrap_or_else(|| item.freed())),
        ));
    }
    #[cfg(windows)]
    scan::refresh_recycle_bin();
    Ok(results)
}

/// Match the picks with the scan. One bad pick rejects the whole request.
pub(crate) fn select(scanned: Vec<Item>, picks: &[Pick]) -> Result<Vec<Item>, String> {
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
    #[cfg(unix)]
    if let Action::Tool { program, args } = &item.action {
        let done = runner::stream(app, &program.to_string_lossy(), args, None).await?;
        return if done.success() {
            Ok(item.view.size)
        } else {
            Err(done.error())
        };
    }
    #[cfg(unix)]
    if let Action::PnpmStore { pnpm, store } = &item.action {
        return clean_pnpm(app, pnpm.as_deref(), store.clone()).await;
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

/// `pnpm store prune` tidies pnpm's own index, but only for the store of the
/// installed version. What older versions left behind is deleted here.
#[cfg(unix)]
async fn clean_pnpm(app: &AppHandle, pnpm: Option<&Path>, store: PathBuf) -> Result<u64, String> {
    let blocking = |e: tauri::Error| e.to_string();
    let path = store.clone();
    let (_, before) = tauri::async_runtime::spawn_blocking(move || devcache::pnpm_unused(&path))
        .await
        .map_err(blocking)?;
    if let Some(pnpm) = pnpm {
        // Its output is in the terminal. If it fails, the files still go below.
        let args = ["store", "prune"].map(String::from);
        let _ = runner::stream(app, &pnpm.to_string_lossy(), &args, None).await;
    }
    runner::log(
        app,
        Stream::Command,
        &format!("clean: unused files in {}", tilde(&store)),
    );
    tauri::async_runtime::spawn_blocking(move || {
        apply(Action::Delete(devcache::pnpm_unused(&store).0))?;
        Ok(before.saturating_sub(devcache::pnpm_unused(&store).1))
    })
    .await
    .map_err(blocking)?
}

/// Perform a filesystem action; returns the bytes actually freed.
pub fn apply(action: Action) -> Result<u64, String> {
    let mut errors = Vec::new();
    let (targets, trash) = match action {
        Action::Delete(t) => (t, false),
        #[cfg(unix)]
        Action::Trash(t) => (t, true),
        #[cfg(unix)]
        Action::BrokenLinks(t) => (t.into_iter().filter(|t| scan::is_broken_link(&t.path)).collect(), false),
        Action::TempFiles(t) => {
            let still_idle = scan::idle_temp();
            (t.into_iter().filter(|t| still_idle.contains(&t.path)).collect(), false)
        }
        Action::IdleCaches(t) => {
            let open = fsutil::open_paths();
            let (used, idle): (Vec<_>, Vec<_>) = t.into_iter().partition(|t| fsutil::in_use(&t.path, &open));
            errors.extend(used.iter().map(|t| format!("{} is in use now", tilde(&t.path))));
            (idle, false)
        }
        #[cfg(unix)]
        Action::Tool { .. } | Action::PnpmStore { .. } => return Err("not a filesystem action".into()),
        Action::Privileged(_) => return Err("not a filesystem action".into()),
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

/// Graphics caches of Chromium browsers and of the apps built on them. Rebuilt
/// on the next start.
pub const GRAPHICS_CACHES: &[&str] = &[
    "GPUCache",
    "GPUPersistentCache",
    "DawnGraphiteCache",
    "DawnWebGPUCache",
    "DawnCache",
    "ShaderCache",
    "GrShaderCache",
    "GraphiteDawnCache",
];

/// Everything inside the given folders, as one part named `label`.
pub fn contents_group(label: &str, detail: &Path, dirs: impl IntoIterator<Item = PathBuf>) -> Option<Group> {
    let targets: Vec<Target> = dirs
        .into_iter()
        .filter_map(|d| Group::contents(&d))
        .flat_map(|g| g.targets)
        .collect();
    (!targets.is_empty()).then(|| Group {
        label: label.to_string(),
        detail: tilde(detail),
        targets,
    })
}
