//! What the system cleaner finds on Windows.

use crate::cleaner::{contents_group, tilde, Action, Group, Item, Risk, Target, GRAPHICS_CACHES};
use crate::fsutil::{self, under, Program, Running};
use crate::safety;
use kleansys_helper::{area_entries, is_idle, windows_dir, PrivAction, SystemArea, EVENT_LOGS, TEMP_IDLE};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;
use windows::core::{s, w, HSTRING};
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

const TRASH: &str = "Recycle Bin";
const SYSTEM: &str = "Windows & updates";
const LOGS: &str = "Logs & temporary files";
const APPS: &str = "Application caches";
const PRIVACY: &str = "Privacy & browsers";

pub fn system(notes: &mut Vec<String>) -> Result<Vec<Item>, String> {
    let home = safety::home()?;
    let mut items = vec![scan_recycle_bin()];
    items.extend(scan_windows());
    items.extend(scan_logs(&home));
    items.extend(scan_apps(&home, notes));
    items.extend(scan_browsers(&home));
    items.extend(scan_recent(&home));
    Ok(items)
}

// -------------------------------------------------------------- Recycle Bin

/// Drives in or attached to this computer; asking a network drive could hang.
fn local_drives() -> Vec<PathBuf> {
    const REMOVABLE: u32 = 2;
    const FIXED: u32 = 3;
    // SAFETY: takes no arguments and returns one bit per drive letter.
    let present = unsafe { GetLogicalDrives() };
    ('A'..='Z')
        .enumerate()
        .filter(|(bit, _)| present & (1 << bit) != 0)
        .map(|(_, letter)| format!("{letter}:\\"))
        // SAFETY: the text outlives the call, which only reads it.
        .filter(|root| matches!(unsafe { GetDriveTypeW(&HSTRING::from(root)) }, REMOVABLE | FIXED))
        .map(PathBuf::from)
        .collect()
}

/// Every drive has a bin, and each user a folder in it.
fn recycle_bins() -> Vec<PathBuf> {
    let Some(me) = fsutil::me() else { return vec![] };
    local_drives()
        .into_iter()
        .map(|d| d.join("$Recycle.Bin").join(me.to_string()))
        .filter(|p| p.is_dir())
        .collect()
}

fn scan_recycle_bin() -> Item {
    let groups: Vec<Group> = recycle_bins().iter().flat_map(|b| bin_groups(b)).collect();
    let count = groups.len() as u64;
    let item = Item::grouped("trash", TRASH, "Empty the Recycle Bin", groups).map(|mut i| {
        i.view.count = count;
        i.describe("Files you deleted before. They cannot be restored afterwards.")
            .risk(Risk::Caution)
    });
    item.unwrap_or_else(|| {
        Item::nothing(
            "trash",
            TRASH,
            "Empty the Recycle Bin",
            "The Recycle Bin is already empty.",
        )
    })
}

/// A deleted file is stored as `$Rxyz.ext`, beside a record `$Ixyz.ext` that
/// holds its old name and place.
fn bin_groups(bin: &Path) -> Vec<Group> {
    let target = |path: PathBuf| Target {
        path,
        root: bin.to_path_buf(),
    };
    let mut pairs: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for path in fsutil::children(bin) {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if let Some(key) = name.strip_prefix("$R").or_else(|| name.strip_prefix("$I")) {
            pairs.entry(key.to_string()).or_default().push(path);
        }
    }
    pairs
        .into_iter()
        .map(|(key, paths)| {
            let record = paths
                .iter()
                .find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("$I")))
                .and_then(|p| original_path(&std::fs::read(p).ok()?));
            let label = record
                .as_deref()
                .and_then(|r| r.rsplit('\\').next())
                .unwrap_or(&key)
                .to_string();
            Group {
                label,
                detail: record.unwrap_or_default(),
                targets: paths.into_iter().map(target).collect(),
            }
        })
        .collect()
}

/// Version, size and time take 8 bytes each. Version 2 adds the length of the
/// name; version 1 always has room for 260 characters.
fn original_path(record: &[u8]) -> Option<String> {
    let name = match record.first()? {
        1 => record.get(24..)?,
        2 => record.get(28..)?,
        _ => return None,
    };
    let units: Vec<u16> = name
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&c| c != 0)
        .collect();
    (!units.is_empty()).then(|| String::from_utf16_lossy(&units))
}

/// Let the desktop icon show that the bin is empty.
pub fn refresh_recycle_bin() {
    // Not in Microsoft's import library, so it is looked up here.
    // SAFETY: shell32 is a system library that this program already uses. The
    // function takes no arguments, returns nothing and only notifies the shell.
    unsafe {
        let shell = GetModuleHandleW(w!("shell32.dll"));
        if let Some(update) = shell.ok().and_then(|m| GetProcAddress(m, s!("SHUpdateRecycleBinIcon"))) {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "system" fn()>(update)();
        }
    }
}

// ------------------------------------------------------ administrator areas

fn scan_windows() -> Vec<Item> {
    let area = |id: &str, category, label: &str, text: &str, risk, area| {
        let mut item = Item::new(id, category, label, Action::Privileged(PrivAction::CleanArea { area }))
            .describe(text)
            .risk(risk);
        match area_entries(area) {
            Ok(found) if found.is_empty() => return None,
            Ok(found) => {
                let usage = fsutil::measure(&found);
                item = item
                    .sized(usage.bytes, found.len())
                    .preview(found.iter().map(|p| p.display().to_string()));
            }
            Err(_) => item.view.size_unknown = true,
        }
        Some(item)
    };
    let mut items: Vec<Item> = [
        area(
            "update-cache",
            SYSTEM,
            "Windows Update downloads",
            "Update files Windows has already used. It downloads again what it still needs.",
            Risk::Safe,
            SystemArea::UpdateCache,
        ),
        area(
            "windows-temp",
            SYSTEM,
            "Windows temporary files",
            "Files in the Temp folder of Windows that nothing has touched for 24 hours.",
            Risk::Safe,
            SystemArea::WindowsTemp,
        ),
        area(
            "memory-dumps",
            SYSTEM,
            "Blue screen dumps",
            "Memory saved after Windows crashed. Keep them if someone is still looking into a crash.",
            Risk::Caution,
            SystemArea::MemoryDumps,
        ),
        area(
            "error-reports",
            LOGS,
            "System error reports",
            "Reports about crashed programs for all users.",
            Risk::Safe,
            SystemArea::ErrorReports,
        ),
        area(
            "servicing-logs",
            LOGS,
            "Old Windows setup logs",
            "Archived logs in C:\\Windows\\Logs\\CBS. The current log is kept.",
            Risk::Safe,
            SystemArea::ServicingLogs,
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    items.extend(event_logs());
    items
}

fn event_logs() -> Option<Item> {
    let dir = windows_dir().ok()?.join(r"System32\winevt\Logs");
    let logs: Vec<(String, u64)> = EVENT_LOGS
        .iter()
        .filter_map(|n| Some((n.to_string(), dir.join(format!("{n}.evtx")).metadata().ok()?.len())))
        .collect();
    if logs.is_empty() {
        return None;
    }
    let names: Vec<String> = logs.iter().map(|l| l.0.clone()).collect();
    let files = names.iter().map(|n| dir.join(format!("{n}.evtx"))).collect();
    Some(
        Item::new(
            "event-logs",
            LOGS,
            "Windows event logs",
            Action::Privileged(PrivAction::ClearEventLogs { logs: names.clone() }),
        )
        .describe("Emptied, not deleted, so logging goes on. You lose the messages that help to find recent problems.")
        .risk(Risk::Caution)
        .sized(logs.iter().map(|l| l.1).sum(), logs.len())
        .estimated()
        .preview(names)
        .part_per_entry(logs)
        .evidence(files),
    )
}

// ------------------------------------------------------------- logs and temp

/// Entries of the user's Temp folder that may go.
pub fn idle_temp() -> Vec<PathBuf> {
    let Ok(temp) = safety::resolve(&std::env::temp_dir()) else {
        return vec![];
    };
    // A Temp folder that was moved elsewhere is left alone.
    if !safety::home().is_ok_and(|h| temp.starts_with(h)) {
        return vec![];
    }
    let open = fsutil::open_paths();
    fsutil::children(&temp)
        .into_iter()
        .filter(|p| is_idle(p, TEMP_IDLE) && !fsutil::in_use(p, &open))
        .collect()
}

fn scan_logs(home: &Path) -> Vec<Item> {
    let mut items = Vec::new();
    let temp: Vec<Target> = idle_temp()
        .into_iter()
        .filter_map(|path| {
            let root = path.parent()?.to_path_buf();
            Some(Target { path, root })
        })
        .collect();
    if let Some(mut item) = Item::delete("tmp-files", LOGS, "Your temporary files", temp.clone()) {
        item.action = Action::TempFiles(temp);
        items.push(
            item.describe("Files in your Temp folder that no program has open and nothing has touched for 24 hours.")
                .risk(Risk::Safe),
        );
    }
    let local = under(home, "AppData/Local");
    let reports = [
        "CrashDumps",
        "Microsoft/Windows/WER/ReportArchive",
        "Microsoft/Windows/WER/ReportQueue",
    ];
    items.extend(
        Item::contents_of(
            "crash-reports",
            LOGS,
            "Crash reports",
            &reports.map(|d| under(&local, d)),
        )
        .map(|i| i.describe("Saved when one of your programs crashed.")),
    );
    items
}

// --------------------------------------------------------------- app caches

/// Folders that Windows or drivers fill for all programs.
const SHARED_CACHES: &[(&str, &[&str])] = &[
    (
        "Web cache of Windows apps",
        &["AppData/Local/Microsoft/Windows/INetCache"],
    ),
    (
        "Graphics driver cache",
        &[
            "AppData/Local/D3DSCache",
            "AppData/Local/NVIDIA/DXCache",
            "AppData/Local/NVIDIA/GLCache",
            "AppData/LocalLow/NVIDIA/PerDriverVersion/DXCache",
            "AppData/Local/AMD/DxCache",
            "AppData/Local/AMD/DxcCache",
            "AppData/Local/AMD/GLCache",
        ],
    ),
    ("Spotify", &["AppData/Local/Spotify/Data"]),
];
/// Caches inside the data folder of an app that is built on a browser.
const EMBEDDED_CACHES: &[&str] = &["Cache", "Code Cache", "CachedData"];
/// Below AppData, covered by other items.
const COVERED: &[&str] = &[
    "Local/Google",
    "Local/Chromium",
    "Local/BraveSoftware",
    "Local/Microsoft/Edge",
    "Local/Mozilla",
    "Local/Vivaldi",
    "Local/Opera Software",
    "Local/Temp",
    "Local/npm-cache",
    "Local/JetBrains",
    "Local/com.kleansys.desktop",
    "Roaming/Opera Software",
    "Roaming/Mozilla",
    "Roaming/Code",
    "Roaming/Code - Insiders",
    "Roaming/VSCodium",
];

fn scan_apps(home: &Path, notes: &mut Vec<String>) -> Vec<Item> {
    let mut groups: Vec<Group> = SHARED_CACHES
        .iter()
        .filter_map(|(label, dirs)| {
            let dirs: Vec<PathBuf> = dirs.iter().map(|d| under(home, d)).collect();
            contents_group(label, &dirs[0], dirs.iter().cloned())
        })
        .collect();
    groups.extend(embedded_browsers(home));
    groups.extend(store_apps(home));

    // One part per program, so split by whether it is in use now.
    let mut busy = Vec::new();
    let open = fsutil::open_paths();
    groups.retain_mut(|g| {
        let before = g.targets.len();
        g.targets.retain(|t| !fsutil::in_use(&t.path, &open));
        if g.targets.len() < before && !busy.contains(&g.label) {
            busy.push(g.label.clone());
        }
        !g.targets.is_empty()
    });
    if !busy.is_empty() {
        notes.push(format!(
            "Some caches are in use and were left out: {}. Close the app and scan again to include them.",
            busy.join(", ")
        ));
    }
    let mut items = Vec::new();
    let mut add = |id, label, text: &str, groups: Vec<Group>| {
        let targets = groups.iter().flat_map(|g| g.targets.clone()).collect();
        if let Some(mut item) = Item::grouped(id, APPS, label, groups) {
            // Parts refer to positions, which are the same in both actions.
            item.action = Action::IdleCaches(targets);
            items.push(item.describe(text));
        }
    };
    add(
        "app-caches",
        "App caches",
        "Files that apps such as Discord, Slack, Teams and Spotify keep to load faster. They create them again. You stay signed in.",
        groups,
    );
    add(
        "thumbnails",
        "Thumbnail and icon cache",
        "Picture previews. Explorer creates them again.",
        thumbnails(home),
    );
    items
}

/// Explorer keeps most of these open, so often only some can go.
fn thumbnails(home: &Path) -> Vec<Group> {
    let dir = under(home, "AppData/Local/Microsoft/Windows/Explorer");
    let open = fsutil::open_paths();
    fsutil::children(&dir)
        .into_iter()
        .filter(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
            (name.starts_with("thumbcache_") || name.starts_with("iconcache_"))
                && name.ends_with(".db")
                && !fsutil::in_use(p, &open)
        })
        .map(|path| {
            Group::single(Target {
                path,
                root: dir.clone(),
            })
        })
        .collect()
}

/// Discord, Slack, Teams and many others are a web page in a browser of their
/// own. Their data folder is recognised by the caches only a browser makes.
fn embedded_browsers(home: &Path) -> Vec<Group> {
    let data = home.join("AppData");
    let covered: Vec<PathBuf> = COVERED.iter().map(|c| under(&data, c)).collect();
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    for area in ["Local", "Roaming"].map(|a| data.join(a)) {
        let walker = WalkDir::new(&area)
            .max_depth(7)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| e.file_type().is_dir() && !covered.iter().any(|c| c == e.path()));
        for folder in walker.flatten().map(|e| e.into_path()) {
            if !["Code Cache", "GPUCache"].iter().any(|c| folder.join(c).is_dir()) {
                continue;
            }
            let name = app_name(&area, &folder);
            let caches = EMBEDDED_CACHES.iter().chain(GRAPHICS_CACHES).map(|c| folder.join(c));
            if let Some(found) = contents_group(&name, &folder, caches) {
                match groups.get_mut(&name) {
                    Some(group) => group.targets.extend(found.targets),
                    None => {
                        groups.insert(name, found);
                    }
                }
            }
        }
    }
    groups.into_values().collect()
}

/// `Roaming\discord` is discord, `Local\Packages\MSTeams_8wekyb3d8bbwe\…` MSTeams.
fn app_name(area: &Path, folder: &Path) -> String {
    let parts: Vec<String> = folder
        .strip_prefix(area)
        .map(|rel| {
            rel.components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    let first = parts.first().map_or("", String::as_str);
    let name = match first {
        "Packages" | "Microsoft" | "Programs" => parts.get(1).map_or(first, String::as_str),
        _ => first,
    };
    package_name(name).to_string()
}

fn package_name(folder: &str) -> &str {
    match folder.rsplit_once('_') {
        Some((name, publisher)) if publisher.len() == 13 => name,
        _ => folder,
    }
}

/// Folders that Windows itself defines as temporary for Store apps.
fn store_apps(home: &Path) -> Vec<Group> {
    fsutil::children(&under(home, "AppData/Local/Packages"))
        .into_iter()
        .filter_map(|p| {
            let name = p.file_name()?.to_string_lossy().into_owned();
            let dirs = ["TempState", "AC/INetCache", "AC/Temp"].map(|d| under(&p, d));
            contents_group(package_name(&name), &p, dirs)
        })
        .collect()
}

// ----------------------------------------------------------------- browsers

struct Browser {
    id: &'static str,
    program: Program,
    /// Folders that hold the profiles. Only the caches named below are ever
    /// taken from them; everything else there is user data.
    data: &'static [&'static str],
}

const BROWSERS: &[Browser] = &[
    Browser {
        id: "chrome",
        program: Program {
            label: "Google Chrome",
            names: &["chrome"],
            exe: &["/google/chrome/"],
        },
        data: &["AppData/Local/Google/Chrome/User Data"],
    },
    Browser {
        id: "edge",
        program: Program {
            label: "Microsoft Edge",
            names: &["msedge"],
            exe: &["/microsoft/edge/application/"],
        },
        data: &["AppData/Local/Microsoft/Edge/User Data"],
    },
    Browser {
        id: "brave",
        program: Program {
            label: "Brave",
            names: &["brave"],
            exe: &["/bravesoftware/brave-browser/"],
        },
        data: &["AppData/Local/BraveSoftware/Brave-Browser/User Data"],
    },
    Browser {
        id: "vivaldi",
        program: Program {
            label: "Vivaldi",
            names: &["vivaldi"],
            exe: &["/vivaldi/application/"],
        },
        data: &["AppData/Local/Vivaldi/User Data"],
    },
    Browser {
        id: "chromium",
        program: Program {
            label: "Chromium",
            names: &["chromium"],
            exe: &["/chromium/application/"],
        },
        data: &["AppData/Local/Chromium/User Data"],
    },
    Browser {
        id: "opera",
        program: Program {
            label: "Opera",
            names: &["opera"],
            exe: &["/programs/opera/"],
        },
        data: &[
            "AppData/Local/Opera Software/Opera Stable",
            "AppData/Roaming/Opera Software/Opera Stable",
        ],
    },
    Browser {
        id: "firefox",
        program: Program {
            label: "Firefox",
            names: &["firefox"],
            exe: &["/mozilla firefox/"],
        },
        data: &["AppData/Local/Mozilla/Firefox/Profiles"],
    },
];

fn scan_browsers(home: &Path) -> Vec<Item> {
    let running = Running::snapshot();
    BROWSERS
        .iter()
        .filter_map(|b| {
            let groups = browser_groups(home, b);
            let mut item = Item::grouped(
                &format!("browser-{}", b.id),
                PRIVACY,
                &format!("{} cache", b.program.label),
                groups,
            )?
            .describe("Cached web content and crash reports. Logins, history, bookmarks and cookies are kept.")
            .guarded(b.program, &running);
            item.view.closable = item.view.blocked.as_ref().map(|_| b.program.label);
            Some(item)
        })
        .collect()
}

fn browser_groups(home: &Path, browser: &Browser) -> Vec<Group> {
    let mut groups = Vec::new();
    for base in browser.data.iter().map(|d| under(home, d)) {
        if browser.id == "firefox" {
            for profile in fsutil::children(&base) {
                groups.extend(contents_group("Web page cache", &profile, [profile.join("cache2")]));
                groups.extend(contents_group(
                    "Compiled script cache",
                    &profile,
                    [profile.join("startupCache")],
                ));
            }
            let crashes = under(home, "AppData/Roaming/Mozilla/Firefox/Crash Reports");
            let folders = ["pending", "submitted"].map(|d| crashes.join(d));
            groups.extend(contents_group("Crash logs", &crashes, folders));
            continue;
        }
        let profiles = fsutil::children(&base).into_iter().filter(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            (name == "Default" || name.starts_with("Profile ")) && p.is_dir() && !p.is_symlink()
        });
        for dir in std::iter::once(base.clone()).chain(profiles) {
            groups.extend(contents_group("Web page cache", &dir, [dir.join("Cache")]));
            let scripts = [dir.join("Code Cache"), under(&dir, "Service Worker/ScriptCache")];
            groups.extend(contents_group("Compiled script cache", &dir, scripts));
            groups.extend(contents_group(
                "Graphics cache",
                &dir,
                GRAPHICS_CACHES.iter().map(|c| dir.join(c)),
            ));
        }
        let crashes = under(&base, "Crashpad/reports");
        groups.extend(contents_group("Crash logs", &crashes, [crashes.clone()]));
    }
    groups
}

/// Only the links: the subfolders also hold what the user pinned.
fn scan_recent(home: &Path) -> Option<Item> {
    let root = under(home, "AppData/Roaming/Microsoft/Windows/Recent");
    let links: Vec<Target> = fsutil::children(&root)
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")))
        .map(|path| Target {
            path,
            root: root.clone(),
        })
        .collect();
    let count = links.len();
    let shown: Vec<String> = links.iter().map(|t| tilde(&t.path)).collect();
    Item::delete("recent-files", PRIVACY, "Recent file history", links).map(|i| {
        let size = i.view.size;
        i.describe("The list of recently opened files. The files themselves are not touched.")
            .risk(Risk::Caution)
            .sized(size, count)
            .preview(shown)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::apply;
    use std::fs;

    fn write(home: &Path, file: &str, size: usize) -> PathBuf {
        let path = under(home, file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, vec![1u8; size]).unwrap();
        path
    }

    fn record(path: &str) -> Vec<u8> {
        let units: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let mut bytes = vec![2, 0, 0, 0, 0, 0, 0, 0];
        bytes.extend([0u8; 16]);
        bytes.extend((units.len() as u32).to_le_bytes());
        bytes.extend(units.iter().flat_map(|u| u.to_le_bytes()));
        bytes
    }

    #[test]
    #[ignore = "deletes real files; run only on a throwaway system"]
    fn recycle_bin_shows_old_names_and_empties_in_parts() {
        let me = fsutil::me().unwrap().to_string();
        assert!(me.starts_with("S-1-"), "{me}");
        let bin = Path::new(r"C:\$Recycle.Bin").join(me);
        fs::create_dir_all(bin.join("$RBBB")).unwrap();
        fs::write(bin.join("desktop.ini"), "x").unwrap();
        fs::write(bin.join("$RAAA.jpg"), vec![0u8; 7000]).unwrap();
        fs::write(bin.join("$IAAA.jpg"), record(r"C:\Users\me\Pictures\ছবি.jpg")).unwrap();
        fs::write(bin.join(r"$RBBB\inside"), vec![0u8; 3000]).unwrap();
        fs::write(bin.join("$IBBB"), record(r"C:\Users\me\Old project")).unwrap();

        assert!(recycle_bins().contains(&bin));
        let item = scan_recycle_bin();
        assert_eq!(item.view.count, 2);
        let labels: Vec<&str> = item.view.parts.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(labels, ["ছবি.jpg", "Old project"]);
        assert!(item.view.parts[1].detail.ends_with("Old project"));

        apply(item.narrow(&[0]).unwrap().action).unwrap();
        assert!(!bin.join("$RAAA.jpg").exists() && !bin.join("$IAAA.jpg").exists());
        assert!(bin.join(r"$RBBB\inside").exists());
        apply(scan_recycle_bin().action).unwrap();
        assert!(bin.join("desktop.ini").exists() && !bin.join("$RBBB").exists());
        let empty = scan_recycle_bin();
        assert!(empty.view.blocked.is_some_and(|b| b.contains("empty")));
    }

    #[test]
    fn browsers_lose_caches_but_not_profiles() {
        let home = safety::test_home().join("browsers");
        let data = "AppData/Local/Google/Chrome/User Data";
        let gone = [
            "Default/Cache/Cache_Data/f",
            "Default/Code Cache/js/f",
            "Profile 1/GPUCache/d",
            "ShaderCache/s",
            "Crashpad/reports/a.dmp",
        ];
        let kept = [
            "Default/Login Data",
            "Default/History",
            "Default/Network/Cookies",
            "Local State",
            "Crashpad/settings.dat",
        ];
        for f in gone.iter().chain(&kept) {
            write(&home, &format!("{data}/{f}"), 4000);
        }
        let fox = "AppData/Local/Mozilla/Firefox/Profiles/x.default";
        write(&home, &format!("{fox}/cache2/entries/e"), 100);
        let items = scan_browsers(&home);
        assert_eq!(
            items.len(),
            2,
            "{:?}",
            items.iter().map(|i| &i.view.id).collect::<Vec<_>>()
        );
        for item in items {
            apply(item.action).unwrap();
        }
        let exists = |f: &str| under(&home, &format!("{data}/{f}")).exists();
        assert!(gone.iter().all(|f| !exists(f)) && kept.iter().all(|f| exists(f)));
        assert!(!under(&home, &format!("{fox}/cache2/entries")).exists());
    }

    #[test]
    fn app_caches_are_found_by_shape_and_skipped_while_open() {
        let home = safety::test_home().join("apps");
        for f in [
            "AppData/Roaming/discord/Cache/Cache_Data/f",
            "AppData/Roaming/discord/Code Cache/js/f",
            "AppData/Roaming/discord/Local Storage/leveldb/login",
            "AppData/Roaming/Slack/GPUCache/data_0",
            "AppData/Roaming/OtherTool/Cache/my-data",
            "AppData/Roaming/Code/Code Cache/f",
            "AppData/Local/Packages/MSTeams_8wekyb3d8bbwe/LocalCache/Microsoft/MSTeams/EBWebView/Default/Code Cache/f",
            "AppData/Local/Packages/Some.App_1234567890abc/TempState/t",
            "AppData/Local/Packages/Some.App_1234567890abc/LocalState/save.dat",
            "AppData/Local/Spotify/Data/song",
            "AppData/Local/Spotify/Storage/offline",
        ] {
            write(&home, f, 5000);
        }
        let held = fs::File::open(under(&home, "AppData/Roaming/Slack/GPUCache/data_0")).unwrap();
        let mut notes = Vec::new();
        let items = scan_apps(&home, &mut notes);
        let mut labels: Vec<String> = items[0].view.parts.iter().map(|p| p.label.clone()).collect();
        labels.sort();
        assert_eq!(labels, ["MSTeams", "Some.App", "Spotify", "discord"]);
        assert!(notes[0].contains("Slack"), "{notes:?}");
        drop(held);

        // Opened only after the scan: refused, while the others still go.
        let late = fs::File::open(under(&home, "AppData/Local/Spotify/Data/song")).unwrap();
        let error = apply(items[0].action.clone()).unwrap_err();
        assert!(error.contains("Spotify"), "{error}");
        drop(late);
        for kept in [
            "AppData/Roaming/discord/Local Storage/leveldb/login",
            "AppData/Roaming/OtherTool/Cache/my-data",
            "AppData/Roaming/Code/Code Cache/f",
            "AppData/Local/Packages/Some.App_1234567890abc/LocalState/save.dat",
            "AppData/Local/Spotify/Storage/offline",
            "AppData/Local/Spotify/Data/song",
        ] {
            assert!(under(&home, kept).exists(), "{kept}");
        }
        assert!(!under(&home, "AppData/Roaming/discord/Cache/Cache_Data").exists());
    }

    #[test]
    fn a_full_scan_works() {
        let mut notes = Vec::new();
        let items = system(&mut notes).unwrap();
        assert_eq!(items[0].view.id, "trash");
    }
}
