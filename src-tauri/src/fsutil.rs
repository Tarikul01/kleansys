//! Disk-usage measurement, robust deletion and running-program detection.

use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use walkdir::WalkDir;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
    pub bytes: u64,
    pub files: u64,
}

#[derive(Default)]
struct Tally {
    usage: Usage,
    /// (device, inode) -> (links seen here, total links, bytes)
    linked: HashMap<(u64, u64), (u64, u64, u64)>,
}

impl Tally {
    fn merge(mut self, other: Tally) -> Tally {
        self.usage.bytes += other.usage.bytes;
        self.usage.files += other.usage.files;
        for (k, (seen, total, bytes)) in other.linked {
            self.linked.entry(k).or_insert((0, total, bytes)).0 += seen;
        }
        self
    }

    /// Hardlinked files count only if every link is included.
    fn total(&self) -> Usage {
        let mut usage = self.usage;
        usage.bytes += self
            .linked
            .values()
            .filter(|(seen, total, _)| seen >= total)
            .map(|(.., b)| b)
            .sum::<u64>();
        usage
    }
}

fn tally_all(paths: &[PathBuf]) -> Tally {
    paths.par_iter().map(|p| tally(p)).reduce(Tally::default, Tally::merge)
}

/// Space that deleting all `paths` would really free: allocated blocks rather
/// than apparent size, and hardlinked files only if every link is included.
pub fn measure(paths: &[PathBuf]) -> Usage {
    tally_all(paths).total()
}

/// Measure each group on its own and all of them together, in one pass. The
/// total can exceed the sum when files are hardlinked across groups.
pub fn measure_groups(groups: &[Vec<PathBuf>]) -> (Vec<Usage>, Usage) {
    let tallies: Vec<Tally> = groups.par_iter().map(|g| tally_all(g)).collect();
    let each = tallies.iter().map(Tally::total).collect();
    (each, tallies.into_iter().fold(Tally::default(), Tally::merge).total())
}

fn tally(path: &Path) -> Tally {
    let mut t = Tally::default();
    for entry in WalkDir::new(path)
        .follow_links(false)
        .same_file_system(true)
        .into_iter()
        .flatten()
    {
        let Ok(m) = entry.metadata() else { continue };
        let bytes = m.blocks() * 512;
        if m.is_dir() {
            t.usage.bytes += bytes;
            continue;
        }
        t.usage.files += 1;
        if m.nlink() > 1 {
            t.linked.entry((m.dev(), m.ino())).or_insert((0, m.nlink(), bytes)).0 += 1;
        } else {
            t.usage.bytes += bytes;
        }
    }
    t
}

/// Direct children of a directory; empty when it does not exist.
pub fn children(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// Delete a file, symlink or directory tree. Never follows symlinks.
pub fn remove(path: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() {
        return fs::remove_file(path);
    }
    match fs::remove_dir_all(path) {
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            // Go's module cache is deliberately read-only.
            for dir in WalkDir::new(path)
                .follow_links(false)
                .same_file_system(true)
                .into_iter()
                .flatten()
            {
                if dir.file_type().is_dir() {
                    if let Ok(m) = dir.metadata() {
                        let _ = fs::set_permissions(dir.path(), fs::Permissions::from_mode(m.mode() | 0o700));
                    }
                }
            }
            fs::remove_dir_all(path)
        }
        other => other,
    }
}

/// Describes how to recognise a running program.
#[derive(Debug, Clone, Copy)]
pub struct Program {
    pub label: &'static str,
    pub names: &'static [&'static str],
    /// Fragments matched against the lowercase executable path.
    pub exe: &'static [&'static str],
}

pub struct Running(Vec<(String, String)>);

impl Running {
    pub fn snapshot() -> Self {
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_exe(UpdateKind::Always)
                .without_tasks(),
        );
        Self(
            sys.processes()
                .values()
                .map(|p| {
                    (
                        p.name().to_string_lossy().to_lowercase(),
                        p.exe().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default(),
                    )
                })
                .collect(),
        )
    }

    pub fn is_running(&self, program: &Program) -> bool {
        self.0
            .iter()
            .any(|(name, exe)| program.names.contains(&name.as_str()) || program.exe.iter().any(|f| exe.contains(f)))
    }
}

/// Every path held open by processes we can inspect (fds, cwd, executable).
pub fn open_paths() -> HashSet<PathBuf> {
    let mut open = HashSet::new();
    for proc_dir in children(Path::new("/proc")) {
        if !proc_dir
            .file_name()
            .is_some_and(|n| n.to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
        {
            continue;
        }
        open.extend(
            ["cwd", "exe"]
                .iter()
                .filter_map(|l| fs::read_link(proc_dir.join(l)).ok()),
        );
        open.extend(
            children(&proc_dir.join("fd"))
                .iter()
                .filter_map(|l| fs::read_link(l).ok()),
        );
    }
    open
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardlinks_count_only_when_fully_included() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        fs::write(&a, vec![1u8; 64 * 1024]).unwrap();
        fs::hard_link(&a, &b).unwrap();
        assert_eq!(measure(std::slice::from_ref(&a)).bytes, 0);
        let full = a.metadata().unwrap().blocks() * 512;
        assert_eq!(measure(&[a.clone(), b.clone()]).bytes, full);
        let (each, total) = measure_groups(&[vec![a], vec![b]]);
        assert_eq!((each[0].bytes, each[1].bytes, total.bytes), (0, 0, full));
    }

    #[test]
    fn removes_read_only_trees_without_following_links() {
        let d = tempfile::tempdir().unwrap();
        let keep = d.path().join("keep");
        fs::write(&keep, "x").unwrap();
        let tree = d.path().join("tree/sub");
        fs::create_dir_all(&tree).unwrap();
        fs::write(tree.join("f"), "x").unwrap();
        std::os::unix::fs::symlink(&keep, tree.join("link")).unwrap();
        fs::set_permissions(&tree, fs::Permissions::from_mode(0o555)).unwrap();
        remove(&d.path().join("tree")).unwrap();
        assert!(!d.path().join("tree").exists());
        assert!(keep.exists());
    }
}
