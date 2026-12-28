//! Duplicate and large file finder.
//!
//! Candidates are narrowed in three passes: equal size, equal SHA-256 of the
//! first 4 KiB, then equal SHA-256 of the whole content.

use crate::safety;
use rayon::prelude::*;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, State};
use walkdir::WalkDir;

const PARTIAL: u64 = 4096;
const LARGE_FILE: u64 = 500 * 1000 * 1000;
const MAX_THREADS: usize = 8;
/// Folders managed by tools: duplicates there are normal and deleting one breaks things.
const MANAGED: &[&str] = &[
    "node_modules",
    "target",
    "venv",
    "__pycache__",
    "site-packages",
    "vendor",
    "snap",
    // Windows: data of programs, and its own folders on other drives.
    "AppData",
    "$RECYCLE.BIN",
    "$Recycle.Bin",
    "System Volume Information",
    "WindowsApps",
];

#[derive(Default)]
pub struct DuplicateState {
    cancel: Arc<AtomicBool>,
    scanning: tokio::sync::Mutex<()>,
    last: Mutex<ScanIndex>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Stamp {
    size: u64,
    mtime: (i64, i64),
    ino: (u64, u64),
}

impl Stamp {
    /// Windows tells hardlinks apart only for open files; see [`one_name_each`].
    #[cfg(windows)]
    fn of(m: &std::fs::Metadata) -> Self {
        use std::os::windows::fs::MetadataExt;
        // 100 ns steps since 1601.
        let ticks = m.last_write_time() as i64 - 116_444_736_000_000_000;
        Self {
            size: m.len(),
            mtime: (ticks.div_euclid(10_000_000), ticks.rem_euclid(10_000_000)),
            ino: (0, 0),
        }
    }

    #[cfg(unix)]
    fn of(m: &std::fs::Metadata) -> Self {
        Self {
            size: m.len(),
            mtime: (m.mtime(), m.mtime_nsec()),
            ino: (m.dev(), m.ino()),
        }
    }

    fn still_matches(&self, path: &Path) -> bool {
        path.symlink_metadata()
            .is_ok_and(|m| m.is_file() && Self::of(&m) == *self)
    }
}

/// What the last scan found; only these files can be moved to Trash.
#[derive(Default)]
struct ScanIndex {
    files: HashMap<PathBuf, Stamp>,
    groups: Vec<Vec<PathBuf>>,
}

#[derive(Serialize, Clone, Debug)]
pub struct FoundFile {
    path: String,
    size: u64,
    modified: i64,
}

#[derive(Serialize)]
pub struct Group {
    hash: String,
    size: u64,
    files: Vec<FoundFile>,
}

#[derive(Serialize)]
pub struct DuplicateReport {
    groups: Vec<Group>,
    large: Vec<FoundFile>,
    scanned: u64,
    unreadable: u64,
    cancelled: bool,
}

#[derive(Serialize, Clone)]
struct Progress {
    phase: &'static str,
    done: u64,
    total: u64,
}

#[tauri::command]
pub async fn default_scan_dirs() -> Result<Vec<String>, String> {
    let home = safety::home()?;
    Ok(["Downloads", "Projects"]
        .iter()
        .map(|d| home.join(d))
        .filter(|p| p.is_dir())
        .map(|p| p.display().to_string())
        .collect())
}

#[tauri::command]
pub async fn cancel_duplicate_scan(state: State<'_, DuplicateState>) -> Result<(), String> {
    state.cancel.store(true, Ordering::Relaxed);
    Ok(())
}

#[tauri::command]
pub async fn find_duplicates(
    app: AppHandle,
    dirs: Vec<String>,
    include_managed: bool,
    state: State<'_, DuplicateState>,
) -> Result<DuplicateReport, String> {
    let _scanning = state.scanning.try_lock().map_err(|_| "A scan is already running.")?;
    let roots = distinct_roots(
        dirs.iter()
            .map(|d| safety::check_scan_root(Path::new(d)))
            .collect::<Result<_, _>>()?,
    );
    if roots.is_empty() {
        return Err("Choose at least one folder.".into());
    }
    state.cancel.store(false, Ordering::Relaxed);
    let cancel = state.cancel.clone();
    let (report, index) = tauri::async_runtime::spawn_blocking(move || {
        scan(&roots, include_managed, &cancel, &|phase, done, total| {
            let _ = app.emit("duplicate-progress", Progress { phase, done, total });
        })
    })
    .await
    .map_err(|e| e.to_string())??;
    *state.last.lock().map_err(|e| e.to_string())? = index;
    Ok(report)
}

/// Drop folders nested in other chosen folders, so no file is seen twice.
fn distinct_roots(mut roots: Vec<PathBuf>) -> Vec<PathBuf> {
    roots.sort();
    roots.dedup();
    let all = roots.clone();
    roots.retain(|r| !all.iter().any(|o| o != r && r.starts_with(o)));
    roots
}

#[cfg(unix)]
fn is_ordinary(_meta: &std::fs::Metadata) -> bool {
    true
}

/// Leaves out files of the system, such as desktop.ini, and files that would be
/// downloaded from the cloud just to compare them.
#[cfg(windows)]
fn is_ordinary(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;
    meta.file_attributes() & HIDDEN_OR_SYSTEM == 0 && !crate::fsutil::is_online_only(meta)
}

/// Keep one name of each file: hardlinks share their storage.
#[cfg(windows)]
fn one_name_each(files: &[(PathBuf, Stamp)], group: Vec<usize>) -> Vec<usize> {
    let mut seen = HashSet::new();
    let identity = |i: usize| {
        let handle = winapi_util::Handle::from_path(&files[i].0).ok()?;
        let info = winapi_util::file::information(&handle).ok()?;
        Some((info.volume_serial_number(), info.file_index()))
    };
    group
        .into_iter()
        .filter(|&i| identity(i).is_none_or(|id| seen.insert(id)))
        .collect()
}

type Report<'a> = dyn Fn(&'static str, u64, u64) + Sync + 'a;

fn scan(
    roots: &[PathBuf],
    include_managed: bool,
    cancel: &AtomicBool,
    report: &Report<'_>,
) -> Result<(DuplicateReport, ScanIndex), String> {
    let stop = || cancel.load(Ordering::Relaxed);
    let unreadable = AtomicU64::new(0);
    let mut files: Vec<(PathBuf, Stamp)> = Vec::new();
    #[cfg(unix)]
    let mut inodes = HashSet::new();

    for root in roots {
        let walker = WalkDir::new(root)
            .follow_links(false)
            .same_file_system(true)
            .into_iter()
            .filter_entry(|e| {
                let name = e.file_name().to_string_lossy();
                e.depth() == 0
                    || include_managed
                    || !(name.starts_with('.') || (e.file_type().is_dir() && MANAGED.contains(&name.as_ref())))
            });
        for entry in walker {
            if stop() {
                break;
            }
            let Ok(meta) = entry
                .as_ref()
                .map_err(|_| ())
                .and_then(|e| e.metadata().map_err(|_| ()))
            else {
                unreadable.fetch_add(1, Ordering::Relaxed);
                continue;
            };
            // Hardlinks share their storage, so a second name is not a duplicate.
            if let Ok(entry) = entry {
                #[cfg(unix)]
                let first = inodes.insert((meta.dev(), meta.ino()));
                #[cfg(windows)]
                let first = true;
                if first && meta.is_file() && meta.len() > 0 && is_ordinary(&meta) {
                    files.push((entry.into_path(), Stamp::of(&meta)));
                    if files.len() % 2000 == 0 {
                        report("Listing files", files.len() as u64, 0);
                    }
                }
            }
        }
    }
    #[cfg(unix)]
    drop(inodes);
    let scanned = files.len() as u64;

    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(
            std::thread::available_parallelism()
                .map_or(4, |n| n.get())
                .min(MAX_THREADS),
        )
        .build()
        .map_err(|e| e.to_string())?;

    // Bytes hashed so far, reported at most every 32 MiB.
    let hash_pass = |phase: &'static str, input: Vec<Vec<usize>>, limit: u64| -> Vec<([u8; 32], Vec<usize>)> {
        let total: u64 = input.iter().flatten().map(|&i| files[i].1.size.min(limit)).sum();
        let (done, reported) = (AtomicU64::new(0), AtomicU64::new(0));
        report(phase, 0, total);
        let progress = |n: u64| {
            let now = done.fetch_add(n, Ordering::Relaxed) + n;
            let last = reported.load(Ordering::Relaxed);
            if now - last.min(now) >= 32 << 20
                && reported
                    .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                    .is_ok()
            {
                report(phase, now, total);
            }
        };
        pool.install(|| {
            input
                .into_par_iter()
                .flat_map_iter(|group| {
                    let hashed: Vec<_> = group
                        .into_par_iter()
                        .filter_map(|i| match hash(&files[i].0, limit, &stop, &progress) {
                            Ok(h) => h.map(|h| (h, i)),
                            Err(_) => {
                                unreadable.fetch_add(1, Ordering::Relaxed);
                                None
                            }
                        })
                        .collect();
                    let mut by_hash: HashMap<[u8; 32], Vec<usize>> = HashMap::new();
                    for (h, i) in hashed {
                        by_hash.entry(h).or_default().push(i);
                    }
                    by_hash.into_iter().filter(|(_, g)| g.len() > 1)
                })
                .collect()
        })
    };

    let mut by_size: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, (_, s)) in files.iter().enumerate() {
        by_size.entry(s.size).or_default().push(i);
    }
    let same_size = by_size.into_values().filter(|g| g.len() > 1);
    #[cfg(windows)]
    let same_size = same_size.map(|g| one_name_each(&files, g)).filter(|g| g.len() > 1);
    let same_size: Vec<Vec<usize>> = same_size.collect();
    let partial = hash_pass("Comparing file headers", same_size, PARTIAL);
    // A file no larger than the partial read has already been hashed in full.
    let (mut confirmed, rest): (Vec<_>, Vec<_>) = partial.into_iter().partition(|(_, g)| files[g[0]].1.size <= PARTIAL);
    confirmed.extend(hash_pass(
        "Verifying full content",
        rest.into_iter().map(|(_, g)| g).collect(),
        u64::MAX,
    ));
    let cancelled = stop();

    let found = |i: usize| FoundFile {
        path: files[i].0.display().to_string(),
        size: files[i].1.size,
        modified: files[i].1.mtime.0,
    };
    let mut index = ScanIndex::default();
    let mut remember = |i: usize| {
        // A non-UTF-8 name cannot survive the trip to the UI and back.
        files[i].0.to_str()?;
        index.files.insert(files[i].0.clone(), files[i].1.clone());
        Some(found(i))
    };
    let mut groups: Vec<Group> = confirmed
        .into_iter()
        .filter_map(|(h, mut members)| {
            members.sort_by_key(|&i| (files[i].1.mtime, files[i].0.clone())); // oldest first: the likely original
            let size = files[members[0]].1.size;
            let files: Vec<FoundFile> = members.into_iter().filter_map(&mut remember).collect();
            (files.len() > 1).then(|| Group {
                hash: h.iter().map(|b| format!("{b:02x}")).collect(),
                size,
                files,
            })
        })
        .collect();
    let mut large: Vec<FoundFile> = (0..files.len())
        .filter(|&i| files[i].1.size > LARGE_FILE)
        .filter_map(&mut remember)
        .collect();
    groups.sort_by_key(|g| std::cmp::Reverse(g.size * (g.files.len() as u64 - 1)));
    large.sort_by_key(|f| std::cmp::Reverse(f.size));
    index.groups = groups
        .iter()
        .map(|g| g.files.iter().map(|f| PathBuf::from(&f.path)).collect())
        .collect();

    Ok((
        DuplicateReport {
            groups,
            large,
            scanned,
            unreadable: unreadable.into_inner(),
            cancelled,
        },
        index,
    ))
}

/// SHA-256 of the first `limit` bytes; `None` if cancelled.
fn hash(
    path: &Path,
    limit: u64,
    stop: &(dyn Fn() -> bool + Sync),
    progress: &(dyn Fn(u64) + Sync),
) -> std::io::Result<Option<[u8; 32]>> {
    let mut reader = File::open(path)?.take(limit);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; if limit <= PARTIAL { PARTIAL as usize } else { 256 * 1024 }];
    loop {
        if stop() {
            return Ok(None);
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(Some(hasher.finalize().into()));
        }
        hasher.update(&buf[..n]);
        progress(n as u64);
    }
}

#[derive(Serialize)]
pub struct TrashReport {
    trashed: Vec<String>,
    errors: Vec<String>,
}

#[tauri::command]
pub async fn trash_files(paths: Vec<String>, state: State<'_, DuplicateState>) -> Result<TrashReport, String> {
    let selected: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    let (ready, mut errors) = {
        let index = state.last.lock().map_err(|e| e.to_string())?;
        check_selection(&index, &selected)?
    };
    let (trashed, failed) = tauri::async_runtime::spawn_blocking(move || {
        let (mut ok, mut failed) = (Vec::new(), Vec::new());
        for path in ready {
            match trash::delete(&path) {
                Ok(()) => ok.push(path.display().to_string()),
                Err(e) => failed.push(format!("{}: {e}", path.display())),
            }
        }
        (ok, failed)
    })
    .await
    .map_err(|e| e.to_string())?;
    errors.extend(failed);
    Ok(TrashReport { trashed, errors })
}

/// Returns files that may be trashed plus messages for those skipped. The whole
/// request is refused if it would leave a duplicate group without a copy.
fn check_selection(index: &ScanIndex, selected: &[PathBuf]) -> Result<(Vec<PathBuf>, Vec<String>), String> {
    let chosen: HashSet<&PathBuf> = selected.iter().collect();
    if let Some(unknown) = chosen.iter().find(|p| !index.files.contains_key(**p)) {
        return Err(format!("{} was not in the last scan", unknown.display()));
    }
    for group in index.groups.iter().filter(|g| g.iter().any(|p| chosen.contains(p))) {
        let survivor = group
            .iter()
            .any(|p| !chosen.contains(p) && index.files.get(p).is_some_and(|s| s.still_matches(p)));
        if !survivor {
            return Err(format!(
                "No intact copy of {} would remain. Keep at least one file in each group.",
                group[0].display()
            ));
        }
    }
    let (ready, changed): (Vec<_>, Vec<_>) = chosen
        .into_iter()
        .cloned()
        .partition(|p| index.files[p].still_matches(p));
    Ok((
        ready,
        changed
            .iter()
            .map(|p| format!("{} changed since the scan and was kept", p.display()))
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn run(root: &Path, managed: bool) -> (DuplicateReport, ScanIndex) {
        scan(&[root.to_path_buf()], managed, &AtomicBool::new(false), &|_, _, _| {}).unwrap()
    }

    #[test]
    fn finds_exact_duplicates_only() {
        let d = tempfile::tempdir().unwrap();
        let w = |n: &str, c: &[u8]| {
            let p = d.path().join(n);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, c).unwrap();
            p
        };
        let mut big = vec![7u8; 100_000];
        w("a", &big);
        w("sub/b", &big);
        *big.last_mut().unwrap() = 8; // same size and header, different tail
        w("c", &big);
        w("s1", b"tiny");
        w("s2", b"tiny");
        w("e1", b"");
        w("e2", b"");
        w("node_modules/x", b"tiny");
        fs::hard_link(d.path().join("c"), d.path().join("c-link")).unwrap();

        let (r, _) = run(d.path(), false);
        let sizes: Vec<(u64, usize)> = r.groups.iter().map(|g| (g.size, g.files.len())).collect();
        assert_eq!(sizes, [(100_000, 2), (4, 2)]);
        assert_eq!(run(d.path(), true).0.groups[1].files.len(), 3);
        assert_eq!(r.groups[1].hash.len(), 64);
    }

    #[test]
    fn selection_rules() {
        let d = tempfile::tempdir().unwrap();
        let (a, b, c) = (d.path().join("a"), d.path().join("b"), d.path().join("c"));
        for p in [&a, &b, &c] {
            fs::write(p, "same").unwrap();
        }
        let (_, index) = run(d.path(), false);
        assert!(check_selection(&index, &[a.clone(), b.clone()]).is_ok());
        assert!(
            check_selection(&index, &[a.clone(), b.clone(), c.clone()]).is_err(),
            "all copies"
        );
        assert!(
            check_selection(&index, &[PathBuf::from("/etc/passwd")]).is_err(),
            "unscanned path"
        );
        fs::write(&c, "edited").unwrap();
        assert!(
            check_selection(&index, &[a.clone(), b.clone()]).is_err(),
            "only survivor was modified"
        );
        let (ready, skipped) = check_selection(&index, &[c, b]).unwrap();
        assert_eq!((ready.len(), skipped.len()), (1, 1));
    }

    #[test]
    fn nested_roots_collapse() {
        let r = distinct_roots(["/h/a", "/h/a/b", "/h/ab", "/h/a"].map(PathBuf::from).to_vec());
        assert_eq!(r, ["/h/a", "/h/ab"].map(PathBuf::from));
    }
}
