//! Disk-usage measurement, robust deletion and running-program detection.

use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use sysinfo::Signal;
use sysinfo::{Pid, Process, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, Uid, UpdateKind};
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
        #[cfg(windows)]
        if m.is_file() {
            t.usage.files += 1;
            // A file that lives in the cloud takes no space here.
            t.usage.bytes += if is_online_only(&m) { 0 } else { m.len() };
        }
        #[cfg(unix)]
        let bytes = m.blocks() * 512;
        #[cfg(unix)]
        if m.is_dir() {
            t.usage.bytes += bytes;
            continue;
        }
        #[cfg(unix)]
        {
            t.usage.files += 1;
        }
        #[cfg(unix)]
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

/// `dir` followed by the parts of `relative`, which uses `/` on every system.
pub fn under(dir: &Path, relative: &str) -> PathBuf {
    let mut path = dir.to_path_buf();
    path.extend(relative.split('/'));
    path
}

/// OneDrive and similar show files that are downloaded once they are opened.
#[cfg(windows)]
pub fn is_online_only(m: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    m.file_attributes() & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0
}

/// Delete a file, link or folder. Links are removed, never followed.
#[cfg(windows)]
pub fn remove(path: &Path) -> std::io::Result<()> {
    let kind = fs::symlink_metadata(path)?.file_type();
    if kind.is_symlink() {
        // A link to a folder has to be removed as a folder.
        return fs::remove_dir(path).or_else(|_| fs::remove_file(path));
    }
    if kind.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// Delete a file, symlink or directory tree. Never follows symlinks.
#[cfg(unix)]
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

impl Program {
    /// `name` and `exe` in lowercase.
    fn is(&self, name: &str, exe: &str) -> bool {
        self.names.contains(&name) || self.exe.iter().any(|f| exe.contains(f))
    }

    /// By location only: Chrome and Chromium share the process name "chrome",
    /// which is good enough to be careful, but not to decide what to close.
    fn is_installed_at(&self, exe: &str) -> bool {
        self.exe.iter().any(|f| exe.contains(f))
    }
}

/// Name and location in one form for all systems: lowercase, with `/`, and
/// without `.exe` in the name.
fn identity(p: &Process) -> (String, String) {
    let name = p.name().to_string_lossy().to_lowercase();
    let exe = p.exe().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    #[cfg(windows)]
    let (name, exe) = (
        name.strip_suffix(".exe").unwrap_or(&name).to_string(),
        exe.replace('\\', "/"),
    );
    (name, exe)
}

/// The user this program runs as.
pub fn me() -> Option<Uid> {
    let pid = sysinfo::get_current_pid().ok()?;
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        false,
        ProcessRefreshKind::nothing()
            .with_user(UpdateKind::Always)
            .without_tasks(),
    );
    sys.process(pid)?.user_id().cloned()
}

/// Ask a program to exit, so that it can save its work first.
pub fn ask_to_exit(p: &Process) -> bool {
    #[cfg(unix)]
    return p.kill_with(Signal::Term) == Some(true);
    // Closes its windows, like clicking the X.
    #[cfg(windows)]
    kleansys_helper::system_program("taskkill.exe").is_ok_and(|kill| {
        kleansys_helper::query::run(
            &kill.to_string_lossy(),
            &["/PID", &p.pid().to_string()],
            std::time::Duration::from_secs(10),
        )
        .is_ok_and(|out| out.success)
    })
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
        // A zombie has already exited and only waits for its parent to notice.
        let alive = |p: &&Process| p.status() != ProcessStatus::Zombie;
        Self(sys.processes().values().filter(alive).map(identity).collect())
    }

    pub fn is_running(&self, program: &Program) -> bool {
        self.0.iter().any(|(name, exe)| program.is(name, exe))
    }
}

/// Whether a program is using `path`: something in it is open, or it holds a
/// socket or pipe. `open` comes from [`open_paths`].
#[cfg(unix)]
pub fn in_use(path: &Path, open: &HashSet<PathBuf>) -> bool {
    use std::os::unix::fs::FileTypeExt;
    open.iter().any(|o| o.starts_with(path))
        || WalkDir::new(path)
            .follow_links(false)
            .into_iter()
            .flatten()
            .any(|e| e.file_type().is_socket() || e.file_type().is_fifo())
}

/// Whether a program is using `path`: Windows then refuses to open some file in
/// it exclusively. `open` is not needed.
#[cfg(windows)]
pub fn in_use(path: &Path, _open: &HashSet<PathBuf>) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const SHARING_VIOLATION: i32 = 32;
    WalkDir::new(path)
        .follow_links(false)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file() && !e.metadata().is_ok_and(|m| is_online_only(&m)))
        .any(|e| {
            let opened = fs::OpenOptions::new().read(true).share_mode(0).open(e.path());
            opened.is_err_and(|e| e.raw_os_error() == Some(SHARING_VIOLATION))
        })
}

/// Ask a program of this user to exit and wait until it has.
pub fn close(program: &Program) -> Result<(), String> {
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_exe(UpdateKind::Always)
            .with_user(UpdateKind::Always)
            .without_tasks(),
    );
    let me = me();
    let matching: HashSet<Pid> = sys
        .processes()
        .values()
        .filter(|p| me.is_some() && p.user_id() == me.as_ref() && program.is_installed_at(&identity(p).1))
        .map(|p| p.pid())
        .collect();
    // Only the main process: it saves the session and stops its own helpers.
    for pid in &matching {
        if let Some(p) = sys
            .process(*pid)
            .filter(|p| !p.parent().is_some_and(|q| matching.contains(&q)))
        {
            ask_to_exit(p);
        }
    }
    for _ in 0..50 {
        if !Running::snapshot()
            .0
            .iter()
            .any(|(_, exe)| program.is_installed_at(exe))
        {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    Err(format!(
        "{} did not close. Close it yourself, then scan again.",
        program.label
    ))
}

/// Windows cannot list this cheaply; [`in_use`] asks about each file instead.
#[cfg(windows)]
pub fn open_paths() -> HashSet<PathBuf> {
    HashSet::new()
}

/// Every path held open by processes we can inspect (fds, cwd, executable).
#[cfg(unix)]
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

#[cfg(all(test, unix))]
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
    fn closes_only_the_program_at_its_location() {
        let d = tempfile::tempdir().unwrap();
        let start = |dir: &str| {
            let exe = d.path().join(dir).join("chrome");
            fs::create_dir_all(exe.parent().unwrap()).unwrap();
            let _turn = crate::safety::starting_programs();
            fs::copy("/bin/sleep", &exe).unwrap();
            std::process::Command::new(exe).arg("60").spawn().unwrap()
        };
        let (mut target, mut other) = (start("ks-close-me"), start("ks-other"));
        let program = Program {
            label: "Test",
            names: &["chrome"],
            exe: &["/ks-close-me/"],
        };
        close(&program).unwrap();
        assert!(!target.wait().unwrap().success());
        assert!(other.try_wait().unwrap().is_none(), "same name elsewhere keeps running");
        other.kill().unwrap();
        other.wait().unwrap();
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
