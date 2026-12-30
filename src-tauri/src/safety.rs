//! Guards every filesystem deletion made with the user's own privileges.
//!
//! The frontend only sends item ids; paths come from the backend's own scan.
//! These checks are the second line of defence, applied right before deletion.

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

/// The real path. Windows would add a `\\?\` prefix that few programs expect.
pub fn resolve(path: &Path) -> std::io::Result<PathBuf> {
    #[cfg(windows)]
    return dunce::canonicalize(path);
    #[cfg(unix)]
    path.canonicalize()
}

/// The user's home directory with symlinks resolved.
pub fn home() -> Result<PathBuf, String> {
    const VARIABLE: &str = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let raw = std::env::var_os(VARIABLE)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| format!("{VARIABLE} is not set"))?;
    let home = resolve(&raw).map_err(|e| format!("cannot resolve home directory: {e}"))?;
    if home.parent().is_none() {
        return Err("home directory is the filesystem root".into());
    }
    Ok(home)
}

/// Directories inside home that may be cleaned *within* but never removed.
#[cfg(windows)]
const PROTECTED_IN_HOME: &[&str] = &[
    "",
    "AppData",
    "AppData/Local",
    "AppData/LocalLow",
    "AppData/Roaming",
    "AppData/Local/Microsoft",
    "AppData/Local/Packages",
    "AppData/Local/Programs",
    "AppData/Local/Temp",
    "AppData/Roaming/Microsoft",
    "AppData/Roaming/Microsoft/Windows",
    ".cargo",
    ".cargo/bin",
    ".ssh",
    "go",
    "go/pkg",
    "3D Objects",
    "Contacts",
    "Desktop",
    "Documents",
    "Downloads",
    "Favorites",
    "Links",
    "Music",
    "OneDrive",
    "Pictures",
    "Projects",
    "Saved Games",
    "Videos",
];

/// Directories inside home that may be cleaned *within* but never removed.
#[cfg(unix)]
const PROTECTED_IN_HOME: &[&str] = &[
    "",
    ".config",
    ".local",
    ".local/share",
    ".local/share/Trash",
    ".local/state",
    ".cache",
    ".var",
    ".var/app",
    ".ssh",
    ".gnupg",
    ".cargo",
    ".cargo/bin",
    ".npm",
    ".mozilla",
    "snap",
    "go",
    "go/pkg",
    "Desktop",
    "Documents",
    "Downloads",
    "Music",
    "Pictures",
    "Videos",
    "Public",
    "Templates",
    "Projects",
];

fn is_plain_absolute(path: &Path) -> bool {
    // On Windows the drive and the root are separate components.
    let lead = if cfg!(windows) { 2 } else { 1 };
    path.is_absolute()
        && path.components().skip(lead).all(|c| matches!(c, Component::Normal(_)))
        && path.components().collect::<PathBuf>().as_os_str() == path.as_os_str()
}

#[cfg(unix)]
fn is_other_area(root: &Path) -> bool {
    root == Path::new("/tmp")
}

/// The user's own part of a drive's Recycle Bin.
#[cfg(windows)]
fn is_other_area(root: &Path) -> bool {
    let mut parts = root
        .components()
        .skip(2)
        .map(|c| c.as_os_str().to_string_lossy().into_owned());
    let (bin, owner, rest) = (parts.next(), parts.next(), parts.next());
    bin.is_some_and(|b| b.eq_ignore_ascii_case("$Recycle.Bin"))
        && rest.is_none()
        && crate::fsutil::me().is_some_and(|me| owner.is_some_and(|o| o.eq_ignore_ascii_case(&me.to_string())))
}

/// Accept `path` for deletion only if it lies strictly inside `root`, both
/// lexically and after resolving symlinks, and `root` is in
/// home, /tmp or the user's Recycle Bin.
pub fn check_deletable(path: &Path, root: &Path) -> Result<(), String> {
    let deny = |why: &str| Err(format!("refused to delete {}: {why}", path.display()));
    if !is_plain_absolute(path) || !is_plain_absolute(root) {
        return deny("path is not a normalized absolute path");
    }
    if path == root || !path.starts_with(root) {
        return deny("outside the cleaning area");
    }
    let home = home()?;
    let real_root = resolve(root).map_err(|e| format!("{}: {e}", root.display()))?;
    if !is_other_area(&real_root) && !real_root.starts_with(&home) {
        return deny("cleaning area is not in the home directory");
    }
    // Resolve the parent only: a symlink is itself deleted, never its target.
    let parent = path.parent().ok_or("path has no parent")?;
    let real_parent = resolve(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    if !real_parent.starts_with(&real_root) {
        return deny("a symlink leads outside the cleaning area");
    }
    let real = real_parent.join(path.file_name().ok_or("path has no file name")?);
    let is = |p: &str| {
        let protected = if p.is_empty() {
            home.clone()
        } else {
            crate::fsutil::under(&home, p)
        };
        // Windows ignores case in names.
        real == protected || (cfg!(windows) && real.as_os_str().eq_ignore_ascii_case(protected.as_os_str()))
    };
    if PROTECTED_IN_HOME.iter().any(|p| is(p)) {
        return deny("protected directory");
    }
    #[cfg_attr(windows, allow(unused_variables))]
    let meta = path
        .symlink_metadata()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    // Windows mounts other drives as links, which are never followed.
    #[cfg(unix)]
    let parent_dev = real_parent.metadata().map_err(|e| e.to_string())?.dev();
    #[cfg(unix)]
    if meta.is_dir() && (meta.dev() != parent_dev || contains_mount(&real)) {
        return deny("contains a mounted filesystem");
    }
    Ok(())
}

#[cfg(unix)]
fn contains_mount(dir: &Path) -> bool {
    match std::fs::read_to_string("/proc/self/mountinfo") {
        Ok(info) => mount_points(&info).any(|m| m.starts_with(dir)),
        Err(_) => true, // cannot prove it is safe
    }
}

#[cfg(unix)]
fn mount_points(info: &str) -> impl Iterator<Item = PathBuf> + '_ {
    info.lines().filter_map(|l| l.split(' ').nth(4)).map(|m| {
        PathBuf::from(
            m.replace("\\040", " ")
                .replace("\\011", "\t")
                .replace("\\012", "\n")
                .replace("\\134", "\\"),
        )
    })
}

/// Validate a directory the user picked for duplicate scanning.
pub fn check_scan_root(path: &Path) -> Result<PathBuf, String> {
    let real = resolve(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !real.is_dir() {
        return Err(format!("{} is not a directory", real.display()));
    }
    let home = home()?;
    if real.starts_with(&home) {
        return Ok(real);
    }
    #[cfg(windows)]
    return check_windows_scan_root(real);
    #[cfg(unix)]
    check_unix_scan_root(real)
}

/// Any folder but those of Windows and of installed programs.
#[cfg(windows)]
fn check_windows_scan_root(real: PathBuf) -> Result<PathBuf, String> {
    let windows = kleansys_helper::windows_dir()?;
    let system_drive = windows.parent().ok_or("Windows has no drive")?;
    const SYSTEM: &[&str] = &[
        "Windows",
        "Program Files",
        "Program Files (x86)",
        "ProgramData",
        "$Recycle.Bin",
        "Recovery",
        "System Volume Information",
    ];
    let first = real.strip_prefix(system_drive).ok().map(|rest| {
        let first = rest.components().next();
        first.map(|c| c.as_os_str().to_string_lossy().into_owned())
    });
    let system = match first {
        None => false, // another drive
        Some(None) => true,
        Some(Some(name)) => SYSTEM.iter().any(|s| s.eq_ignore_ascii_case(&name)),
    };
    if system {
        Err(format!(
            "{} is a system location; choose one of your own folders",
            real.display()
        ))
    } else {
        Ok(real)
    }
}

#[cfg(unix)]
fn check_unix_scan_root(real: PathBuf) -> Result<PathBuf, String> {
    const ALLOWED: &[&str] = &["/media", "/mnt", "/run/media", "/srv", "/home", "/tmp", "/data"];
    // /home and /media themselves are fine to read; system trees are not.
    if ALLOWED.iter().any(|a| real.starts_with(a)) {
        Ok(real)
    } else {
        Err(format!(
            "{} is a system location; choose a folder in your home directory or on a mounted drive",
            real.display()
        ))
    }
}

/// Tests that need a home directory share this one, because HOME is global.
#[cfg(test)]
pub fn test_home() -> PathBuf {
    use std::sync::OnceLock;
    static HOME: OnceLock<tempfile::TempDir> = OnceLock::new();
    let dir = HOME.get_or_init(|| {
        let base = std::env::current_dir().unwrap().join("target");
        std::fs::create_dir_all(&base).unwrap();
        let dir = tempfile::Builder::new().prefix("home").tempdir_in(base).unwrap();
        std::env::set_var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }, dir.path());
        dir
    });
    resolve(dir.path()).unwrap()
}

/// A program that is being started holds copies of all open files for a moment.
/// Tests that start one, and tests that such copies would disturb, take turns.
#[cfg(test)]
pub fn starting_programs() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn deletion_guards() {
        let home = test_home();
        let cache = home.join("guard/.cache");
        fs::create_dir_all(cache.join("app/x")).unwrap();
        fs::create_dir_all(home.join("guard/precious")).unwrap();
        fs::write(home.join("guard/precious/file"), "x").unwrap();
        symlink(home.join("guard/precious"), cache.join("link")).unwrap();
        fs::create_dir_all(home.join("Documents")).unwrap();

        assert!(check_deletable(&cache.join("app"), &cache).is_ok());
        assert!(
            check_deletable(&cache.join("link"), &cache).is_ok(),
            "the link itself may go"
        );
        for (path, root) in [
            (cache.clone(), cache.clone()),
            (cache.join("../precious"), cache.clone()),
            (cache.join("link/file"), cache.clone()),
            (home.join("guard/precious"), cache.clone()),
            (home.join("Documents"), home.clone()),
            (PathBuf::from("/etc/passwd"), PathBuf::from("/etc")),
            (PathBuf::from("/etc"), PathBuf::from("/")),
            (PathBuf::from("relative/x"), PathBuf::from("relative")),
        ] {
            assert!(check_deletable(&path, &root).is_err(), "{}", path.display());
        }
    }

    #[test]
    fn root_symlinked_out_of_home_is_refused() {
        let home = test_home();
        symlink("/usr/share", home.join("evil-root")).unwrap();
        assert!(check_deletable(&home.join("evil-root/doc"), &home.join("evil-root")).is_err());
    }

    #[test]
    fn scan_roots() {
        let home = test_home();
        assert!(check_scan_root(&home).is_ok());
        for bad in ["/", "/etc", "/usr", "/proc", "/var/log", "/nonexistent"] {
            assert!(check_scan_root(Path::new(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn mountinfo_escapes() {
        let info = "36 35 98:0 / /mnt/my\\040disk rw - ext3 /dev/root rw";
        assert_eq!(mount_points(info).next().unwrap(), PathBuf::from("/mnt/my disk"));
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn deletion_guards() {
        let home = test_home();
        let cache = home.join(r"guard\cache");
        fs::create_dir_all(cache.join("app")).unwrap();
        fs::create_dir_all(home.join(r"AppData\Local\Temp\x")).unwrap();
        fs::create_dir_all(home.join("precious")).unwrap();
        let local = home.join(r"AppData\Local");
        assert!(check_deletable(&cache.join("app"), &cache).is_ok());
        assert!(check_deletable(&local.join(r"Temp\x"), &local.join("Temp")).is_ok());
        for (path, root) in [
            (cache.clone(), cache.clone()),
            (cache.join(r"..\..\precious"), cache.clone()),
            (home.join("precious"), cache.clone()),
            (local.join("Temp"), local.clone()),
            (home.join("appdata"), home.clone()),
            (PathBuf::from(r"C:\windows\system32"), PathBuf::from(r"C:\windows")),
            (
                PathBuf::from(r"C:\$Recycle.Bin\S-1-5-21-1\$R1"),
                PathBuf::from(r"C:\$Recycle.Bin\S-1-5-21-1"),
            ),
            (PathBuf::from(r"relative\x"), PathBuf::from("relative")),
        ] {
            assert!(check_deletable(&path, &root).is_err(), "{}", path.display());
        }
    }

    #[test]
    fn scan_roots() {
        assert!(check_scan_root(&test_home()).is_ok());
        for bad in [r"C:\", r"C:\windows", r"C:\Program Files", r"C:\missing"] {
            assert!(check_scan_root(Path::new(bad)).is_err(), "{bad}");
        }
    }
}
