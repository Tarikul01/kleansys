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
        // Not compressed yet: "syslog.1", "dmesg.0".
        let numbered = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.len() <= 3 && e.bytes().all(|b| b.is_ascii_digit()));
        let journal = rel.starts_with("journal");
        return if ((compressed && rotated) || numbered) && !journal {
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

/// Logs that may be emptied while their service keeps writing to them. Login
/// records, package history and logs of other services are not among them.
const CURRENT_LOGS: &[&str] = &[
    "/var/log/syslog",
    "/var/log/kern.log",
    "/var/log/messages",
    "/var/log/daemon.log",
    "/var/log/user.log",
    "/var/log/debug",
    "/var/log/mail.log",
    "/var/log/ufw.log",
    "/var/log/apport.log",
];

pub fn validate_current_log(path: &Path) -> Result<(), String> {
    // Compared as text, because Path treats "/var/log/./syslog" as equal.
    if CURRENT_LOGS.iter().any(|l| path.as_os_str() == *l) {
        Ok(())
    } else {
        Err(format!("not a log that can be emptied: {}", path.display()))
    }
}

pub fn current_logs() -> Vec<(PathBuf, u64)> {
    CURRENT_LOGS
        .iter()
        .filter_map(|l| {
            let meta = Path::new(l).symlink_metadata().ok()?;
            (meta.is_file() && meta.len() > 0).then(|| (PathBuf::from(l), crate::packages::disk_size(&meta)))
        })
        .collect()
}

/// Empty a log in place. Deleting it would not free the space, and would lose
/// new messages, for as long as the logging service has it open.
pub fn empty(path: &Path) -> Result<(), String> {
    validate_current_log(path)?;
    let (dir, name) = open_parent(path)?;
    let flags = OFlag::O_WRONLY | OFlag::O_TRUNC | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC | OFlag::O_NONBLOCK;
    openat(&dir, name, flags, Mode::empty())
        .map(drop)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Open the directory of `path`, refusing symlinks on the way, so a service
/// account that owns a log directory cannot redirect us.
fn open_parent(path: &Path) -> Result<(OwnedFd, &std::ffi::OsStr), String> {
    let fail = |e: nix::Error| format!("{}: {e}", path.display());
    let flags = OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC | OFlag::O_RDONLY;
    let mut dir: OwnedFd = open("/", flags, Mode::empty()).map_err(fail)?;
    let parent = path.parent().ok_or("path has no parent")?;
    for part in parent.components() {
        if let Component::Normal(name) = part {
            dir = openat(&dir, name, flags, Mode::empty()).map_err(fail)?;
        }
    }
    Ok((dir, path.file_name().ok_or("path has no file name")?))
}

/// Unlink one regular file.
pub fn unlink(path: &Path) -> Result<(), String> {
    validate(path)?;
    let (dir, name) = open_parent(path)?;
    // NoRemoveDir makes this fail on directories; symlinks are not followed.
    unlinkat(&dir, name, UnlinkatFlags::NoRemoveDir).map_err(|e| format!("{}: {e}", path.display()))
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
            "/var/log/syslog.1",
            "/var/log/dmesg.0",
            "/var/log/apt/history.log.1.gz",
            "/var/crash/_usr_bin_x.1000.crash",
        ] {
            assert!(validate(Path::new(ok)).is_ok(), "{ok}");
        }
        for bad in [
            "/var/log/syslog",
            "/var/log/app-2026.20261228",
            "/var/log/journal/x/a.1",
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

    #[test]
    fn only_listed_logs_can_be_emptied() {
        assert!(validate_current_log(Path::new("/var/log/syslog")).is_ok());
        for bad in [
            "/var/log/auth.log",
            "/var/log/wtmp",
            "/var/log/./syslog",
            "/var/log/syslog/",
            "/etc/passwd",
            "syslog",
        ] {
            assert!(validate_current_log(Path::new(bad)).is_err(), "{bad}");
        }
    }
}
