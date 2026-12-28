//! Guards every filesystem deletion made with the user's own privileges.
//!
//! The frontend only sends item ids; paths come from the backend's own scan.
//! These checks are the second line of defence, applied right before deletion.

use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

/// The user's home directory with symlinks resolved.
pub fn home() -> Result<PathBuf, String> {
    let raw = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or("HOME is not set")?;
    let home = raw
        .canonicalize()
        .map_err(|e| format!("cannot resolve home directory: {e}"))?;
    if home.components().count() < 2 {
        return Err("home directory is the filesystem root".into());
    }
    Ok(home)
}

/// Directories inside home that may be cleaned *within* but never removed.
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
    path.is_absolute()
        && path.components().skip(1).all(|c| matches!(c, Component::Normal(_)))
        && path.components().collect::<PathBuf>().as_os_str() == path.as_os_str()
}

/// Accept `path` for deletion only if it lies strictly inside `root`, both
/// lexically and after resolving symlinks, and `root` is in home or /tmp.
pub fn check_deletable(path: &Path, root: &Path) -> Result<(), String> {
    let deny = |why: &str| Err(format!("refused to delete {}: {why}", path.display()));
    if !is_plain_absolute(path) || !is_plain_absolute(root) {
        return deny("path is not a normalized absolute path");
    }
    if path == root || !path.starts_with(root) {
        return deny("outside the cleaning area");
    }
    let home = home()?;
    let real_root = root.canonicalize().map_err(|e| format!("{}: {e}", root.display()))?;
    if real_root != Path::new("/tmp") && !real_root.starts_with(&home) {
        return deny("cleaning area is not in the home directory");
    }
    // Resolve the parent only: a symlink is itself deleted, never its target.
    let parent = path.parent().ok_or("path has no parent")?;
    let real_parent = parent
        .canonicalize()
        .map_err(|e| format!("{}: {e}", parent.display()))?;
    if !real_parent.starts_with(&real_root) {
        return deny("a symlink leads outside the cleaning area");
    }
    let real = real_parent.join(path.file_name().ok_or("path has no file name")?);
    if PROTECTED_IN_HOME
        .iter()
        .any(|p| real == if p.is_empty() { home.clone() } else { home.join(p) })
    {
        return deny("protected directory");
    }
    let meta = path
        .symlink_metadata()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let parent_dev = real_parent.metadata().map_err(|e| e.to_string())?.dev();
    if meta.is_dir() && (meta.dev() != parent_dev || contains_mount(&real)) {
        return deny("contains a mounted filesystem");
    }
    Ok(())
}

fn contains_mount(dir: &Path) -> bool {
    match std::fs::read_to_string("/proc/self/mountinfo") {
        Ok(info) => mount_points(&info).any(|m| m.starts_with(dir)),
        Err(_) => true, // cannot prove it is safe
    }
}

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
    let real = path.canonicalize().map_err(|e| format!("{}: {e}", path.display()))?;
    if !real.is_dir() {
        return Err(format!("{} is not a directory", real.display()));
    }
    let home = home()?;
    if real.starts_with(&home) {
        return Ok(real);
    }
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
        std::env::set_var("HOME", dir.path());
        dir
    });
    dir.path().canonicalize().unwrap()
}

#[cfg(test)]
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
