//! Rotated logs and crash reports: which files qualify, and symlink-safe removal.

use nix::fcntl::{open, openat, OFlag};
use nix::sys::stat::Mode;
use nix::unistd::{unlinkat, UnlinkatFlags};
use std::os::fd::OwnedFd;
use std::path::{Component, Path, PathBuf};

const LOG_ROOT: &str = "/var/log";
const CRASH_ROOT: &str = "/var/crash";

/// Purely lexical check: is this a path we are ever willing to unlink as root?
pub fn validate(path: &Path) -> Result<(), String> {
    let reject = || Err(format!("not a removable system file: {}", path.display()));
    let normal = path.is_absolute()
        && path.components().skip(1).all(|c| matches!(c, Component::Normal(_)))
        // components() hides "//" and "/./", so compare with the rebuilt path.
        && path.components().collect::<PathBuf>().as_os_str() == path.as_os_str();
    if !normal {
        return reject();
    }
    if let Ok(rel) = path.strip_prefix(LOG_ROOT) {
        let compressed = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| matches!(e, "gz" | "xz" | "bz2" | "zst"));
        // logrotate leaves "name.1.gz" or "name-20260101.gz". Other archives,
        // such as the installer's initial-status.gz, are not rotated logs.
        let rotated = path
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.ends_with(|c: char| c.is_ascii_digit()));
        let journal = rel.starts_with("journal");
        return if compressed && rotated && !journal {
            Ok(())
        } else {
            reject()
        };
    }
    match path.strip_prefix(CRASH_ROOT) {
        Ok(rel) if rel.components().count() == 1 => Ok(()),
        _ => reject(),
    }
}

/// Unlink one regular file. Every directory is opened with O_NOFOLLOW, so a
/// service account that owns a log directory cannot redirect us with a symlink.
pub fn unlink(path: &Path) -> Result<(), String> {
    validate(path)?;
    let fail = |e: nix::Error| format!("{}: {e}", path.display());
    let flags = OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC | OFlag::O_RDONLY;
    let mut dir: OwnedFd = open("/", flags, Mode::empty()).map_err(fail)?;
    let parent = path.parent().ok_or("path has no parent")?;
    for part in parent.components() {
        if let Component::Normal(name) = part {
            dir = openat(&dir, name, flags, Mode::empty()).map_err(fail)?;
        }
    }
    let name = path.file_name().ok_or("path has no file name")?;
    // NoRemoveDir makes this fail on directories; symlinks are not followed.
    unlinkat(&dir, name, UnlinkatFlags::NoRemoveDir).map_err(fail)
}

/// Enumerate removable files with their disk usage.
pub fn rotated_logs() -> Vec<(PathBuf, u64)> {
    let mut found = Vec::new();
    collect(Path::new(LOG_ROOT), 4, &mut found);
    found
}

pub fn crash_reports() -> Vec<(PathBuf, u64)> {
    let mut found = Vec::new();
    collect(Path::new(CRASH_ROOT), 0, &mut found);
    found
}

fn collect(dir: &Path, depth: u8, found: &mut Vec<(PathBuf, u64)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(meta) = entry.path().symlink_metadata() else {
            continue;
        };
        if meta.is_dir() && depth > 0 {
            collect(&entry.path(), depth - 1, found);
        } else if meta.is_file() && validate(&entry.path()).is_ok() {
            found.push((entry.path(), crate::packages::disk_size(&meta)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_rules() {
        for ok in [
            "/var/log/syslog.2.gz",
            "/var/log/apt/history.log.1.gz",
            "/var/crash/_usr_bin_x.1000.crash",
        ] {
            assert!(validate(Path::new(ok)).is_ok(), "{ok}");
        }
        for bad in [
            "/var/log/syslog",
            "/var/log/../../etc/x.1.gz",
            "/var/log/./a.1.gz",
            "/var/log//a.1.gz",
            "/etc/shadow",
            "/var/logs/a.1.gz",
            "var/log/a.1.gz",
            "/var/crash",
            "/var/crash/a/b",
            "/var/crash/..",
            "/",
            "",
            "/var/log/journal/x/system.1.gz",
            "/var/log/apt/eipp.log.xz",
            "/var/log/installer/initial-status.gz",
            "/var/log/a.1.gz/",
        ] {
            assert!(validate(Path::new(bad)).is_err(), "{bad}");
        }
    }
}
