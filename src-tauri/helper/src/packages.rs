//! APT, dpkg, kernel and snap inventory. Shared by the scanner and the root
//! helper so that both sides apply exactly the same protection rules.

use crate::{query, APT_GET, DPKG_QUERY, SNAP};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    /// dpkg's Installed-Size, in bytes.
    pub size: u64,
}

#[derive(Debug, Clone)]
struct DpkgRow {
    status: String,
    name: String,
    size: u64,
}

fn dpkg_rows() -> Result<Vec<DpkgRow>, String> {
    let out = query::text(
        DPKG_QUERY,
        &[
            "-W",
            "-f",
            "${db:Status-Abbrev}\t${binary:Package}\t${Installed-Size}\n",
        ],
    )?;
    Ok(parse_dpkg(&out))
}

fn parse_dpkg(out: &str) -> Vec<DpkgRow> {
    out.lines()
        .filter_map(|line| {
            let mut f = line.split('\t');
            Some(DpkgRow {
                status: f.next()?.trim().to_string(),
                name: f.next()?.to_string(),
                size: f.next()?.trim().parse::<u64>().unwrap_or(0) * 1024,
            })
        })
        .collect()
}

fn bare(name: &str) -> &str {
    name.split(':').next().unwrap_or(name)
}

// ---------------------------------------------------------------- autoremove

pub fn autoremovable() -> Result<Vec<Package>, String> {
    let sim = query::text(APT_GET, &["-s", "autoremove"])?;
    let names = simulated(&sim, &["Remv", "Purg"]);
    if names.is_empty() {
        return Ok(vec![]);
    }
    let rows = dpkg_rows()?;
    Ok(names
        .into_iter()
        .map(|name| Package {
            size: rows.iter().find(|r| bare(&r.name) == bare(&name)).map_or(0, |r| r.size),
            name,
        })
        .collect())
}

fn simulated(out: &str, verbs: &[&str]) -> Vec<String> {
    out.lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            verbs.contains(&w.next()?).then(|| w.next().map(String::from))?
        })
        .collect()
}

pub fn reject_running_kernel(removals: &[Package]) -> Result<(), String> {
    let running = running_release()?;
    let version = abi_version(&running).ok_or("cannot parse the running kernel release")?;
    match removals.iter().find(|p| has_version(&p.name, &version)) {
        Some(p) => Err(format!("refusing: this would remove {} of the running kernel", p.name)),
        None => Ok(()),
    }
}

// ---------------------------------------------------------- residual configs

/// Purging these runs maintainer scripts that may delete databases, container
/// storage or other service data, so they are never offered.
const DATA_BEARING: &[&str] = &[
    "postgresql",
    "mysql",
    "mariadb",
    "percona",
    "mongodb",
    "redis",
    "valkey",
    "influx",
    "couchdb",
    "slapd",
    "elasticsearch",
    "opensearch",
    "clickhouse",
    "rabbitmq",
    "neo4j",
    "cassandra",
    "grafana",
    "prometheus",
    "gitlab",
    "nextcloud",
    "libvirt",
    "lxd",
    "incus",
    "zabbix",
    "jenkins",
    "etcd",
    "minio",
    "vault",
    "consul",
    "docker",
    "containerd",
    "podman",
    "moby",
    "k3s",
    "kubelet",
    "samba",
    "bind9",
    "dovecot",
    "postfix",
    "exim",
    "cyrus",
    "ceph",
    "gluster",
];

#[derive(Debug, Default)]
pub struct Residual {
    pub purgeable: Vec<Package>,
    pub protected: Vec<String>,
}

pub fn residual_configs() -> Result<Residual, String> {
    let mut found = Residual::default();
    for row in dpkg_rows()?.into_iter().filter(|r| r.status == "rc") {
        if DATA_BEARING.iter().any(|d| row.name.contains(d)) {
            found.protected.push(row.name);
        } else {
            found.purgeable.push(Package {
                name: row.name,
                size: 0,
            });
        }
    }
    for pkg in &mut found.purgeable {
        let listed = query::text(DPKG_QUERY, &["-L", &pkg.name]).unwrap_or_default();
        pkg.size = listed
            .lines()
            .filter_map(|p| Path::new(p).symlink_metadata().ok())
            .filter(|m| m.is_file())
            .map(|m| disk_size(&m))
            .sum();
    }
    Ok(found)
}

pub fn disk_size(m: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    m.blocks() * 512
}

// ------------------------------------------------------------- uninstalling

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Installed {
    pub name: String,
    pub version: String,
    pub size: u64,
    pub essential: bool,
    pub priority: String,
    pub summary: String,
}

pub fn installed() -> Result<Vec<Installed>, String> {
    let out = query::text(
        DPKG_QUERY,
        &[
            "-W",
            "-f",
            "${db:Status-Abbrev}\t${binary:Package}\t${Version}\t${Installed-Size}\t${Essential}\t${Priority}\t${binary:Summary}\n",
        ],
    )?;
    Ok(parse_installed(&out))
}

fn parse_installed(out: &str) -> Vec<Installed> {
    out.lines()
        .filter_map(|line| {
            let mut f = line.splitn(7, '\t');
            if !matches!(f.next()?.trim(), "ii" | "hi") {
                return None;
            }
            Some(Installed {
                name: f.next()?.to_string(),
                version: f.next()?.to_string(),
                size: f.next()?.trim().parse::<u64>().unwrap_or(0) * 1024,
                essential: f.next()?.trim() == "yes",
                priority: f.next()?.trim().to_string(),
                summary: f.next().unwrap_or_default().trim().to_string(),
            })
        })
        .collect()
}

/// Packages a desktop needs to start, log in, get online or update itself.
const CORE: &[&str] = &[
    "sudo",
    "apt",
    "dpkg",
    "snapd",
    "bash",
    "dbus",
    "pkexec",
    "policykit-1",
    "polkitd",
    "gdm3",
    "lightdm",
    "sddm",
    "gnome-shell",
    "gnome-session",
    "gnome-session-bin",
    "gnome-settings-daemon",
    "gnome-control-center",
    "ubuntu-session",
    "ubuntu-minimal",
    "ubuntu-standard",
    "plasma-desktop",
    "plasma-workspace",
    "kwin-x11",
    "kwin-wayland",
    "cinnamon",
    "mate-session-manager",
    "xfce4-session",
    "xorg",
    "xserver-xorg",
    "xserver-xorg-core",
    "xwayland",
    "network-manager",
    "network-manager-gnome",
    "nautilus",
    "nemo",
    "ibus",
    "im-config",
    "fcitx5",
    "language-selector-gnome",
    "fwupd",
    "os-prober",
    "wpasupplicant",
    "netplan.io",
    "ca-certificates",
    "initramfs-tools",
    "init",
    "cryptsetup",
    "lvm2",
    "mokutil",
    "efibootmgr",
    "software-properties-gtk",
    "update-manager",
    // Desktop tools for looking after the computer itself.
    "gnome-system-monitor",
    "gnome-disk-utility",
    "gnome-terminal",
    "gnome-console",
    "gnome-logs",
    "gnome-power-manager",
    "gnome-startup-applications",
    "gnome-software",
    "system-config-printer",
    "seahorse",
    "file-roller",
    "yelp",
    "dolphin",
    "konsole",
    "plasma-systemmonitor",
    "plasma-discover",
    "systemsettings",
    "xdg-desktop-portal-gnome",
    "xdg-desktop-portal-gtk",
];
const CORE_PREFIX: &[&str] = &[
    "systemd",
    "libpam-",
    "grub",
    "shim-",
    "linux-image",
    "linux-modules",
    "linux-headers",
    "linux-generic",
    "linux-firmware",
    "linux-base",
    "nvidia-driver",
    "python3",
    "language-pack-",
];

pub const SYSTEM_PART: &str = "Part of the system";
/// Snaps that Ubuntu ships as parts of the desktop.
const CORE_SNAPS: &[&str] = &[
    "snap-store",
    "firmware-updater",
    "desktop-security-center",
    "prompting-client",
];

pub fn snap_protection(name: &str) -> Option<&'static str> {
    CORE_SNAPS.contains(&name).then_some(SYSTEM_PART)
}

/// Why a package may not be uninstalled here, if so.
pub fn protection(p: &Installed) -> Option<&'static str> {
    let name = bare(&p.name);
    if name == "kleansys" {
        Some("KleanSys cannot uninstall itself while it runs")
    } else if p.essential
        || matches!(p.priority.as_str(), "required" | "important")
        || CORE.contains(&name)
        || CORE_PREFIX.iter().any(|c| name.starts_with(c))
    {
        Some(SYSTEM_PART)
    } else if DATA_BEARING.iter().any(|d| name.contains(d)) {
        Some("Uninstalling can delete databases or container data")
    } else {
        None
    }
}

/// Everything APT would remove with `name`, or why it must not be removed.
pub fn removal(name: &str) -> Result<Vec<Package>, String> {
    let all = installed()?;
    if !all.iter().any(|p| p.name == name) {
        return Err(format!("{name} is not installed"));
    }
    let sim = query::text(APT_GET, &["-s", "purge", "--", name])?;
    check_removal(&all, name, &sim)
}

fn check_removal(all: &[Installed], name: &str, sim: &str) -> Result<Vec<Package>, String> {
    if let Some(new) = simulated(sim, &["Inst"]).first() {
        return Err(format!("removing {name} would install {new} instead"));
    }
    let mut found = Vec::new();
    for removed in simulated(sim, &["Remv", "Purg"]) {
        let removed = removed.trim_end_matches('*');
        let package = all
            .iter()
            .find(|p| p.name == removed)
            .or_else(|| all.iter().find(|p| bare(&p.name) == bare(removed)))
            .ok_or_else(|| format!("APT would remove {removed}, which is not known"))?;
        if let Some(why) = protection(package) {
            return Err(if bare(removed) == bare(name) {
                format!("{name} is protected: {why}")
            } else {
                format!("this would also remove {removed}, which is protected: {why}")
            });
        }
        if !found.iter().any(|f: &Package| f.name == package.name) {
            found.push(Package {
                name: package.name.clone(),
                size: package.size,
            });
        }
    }
    if !found.iter().any(|p| bare(&p.name) == bare(name)) {
        return Err(format!("APT would not remove {name}"));
    }
    Ok(found)
}

// ------------------------------------------------------------------- kernels

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kernel {
    pub version: String,
    pub packages: Vec<String>,
    pub size: u64,
}

#[derive(Debug, Default)]
pub struct KernelReport {
    pub running: String,
    pub fallback: Option<String>,
    pub removable: Vec<Kernel>,
}

pub fn running_release() -> Result<String, String> {
    std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|s| s.trim().to_string())
        .map_err(|e| format!("cannot read the running kernel release: {e}"))
}

/// `6.8.0-149-generic` -> `6.8.0-149`; `6.1.0-18-cloud-amd64` -> `6.1.0-18`.
fn abi_version(release: &str) -> Option<String> {
    let parts: Vec<&str> = release
        .split('-')
        .take_while(|p| p.starts_with(|c: char| c.is_ascii_digit()))
        .collect();
    (!parts.is_empty() && parts[0].contains('.')).then(|| parts.join("-"))
}

/// Whether a package name carries exactly this version (`-149` is not `-14`).
fn has_version(package: &str, version: &str) -> bool {
    bare(package)
        .split_once(&format!("-{version}"))
        .is_some_and(|(_, rest)| rest.is_empty() || rest.starts_with('-'))
}

fn natural_cmp(a: &str, b: &str) -> Ordering {
    let numbers = |s: &str| -> Vec<u64> {
        s.split(|c: char| !c.is_ascii_digit())
            .filter(|p| !p.is_empty())
            .filter_map(|p| p.parse().ok())
            .collect()
    };
    numbers(a).cmp(&numbers(b)).then_with(|| a.cmp(b))
}

pub fn kernels() -> Result<KernelReport, String> {
    let mut report = kernel_report(&dpkg_rows()?, &running_release()?);
    for k in &mut report.removable {
        // The initramfs is generated on install, so dpkg does not count it.
        if let Ok(dir) = std::fs::read_dir("/boot") {
            k.size += dir
                .flatten()
                .filter(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .strip_prefix("initrd.img")
                        .is_some_and(|r| has_version(r, &k.version))
                })
                .filter_map(|e| e.metadata().ok())
                .map(|m| disk_size(&m))
                .sum::<u64>();
        }
    }
    Ok(report)
}

fn kernel_report(rows: &[DpkgRow], running: &str) -> KernelReport {
    let mut report = KernelReport {
        running: running.to_string(),
        ..Default::default()
    };
    let Some(active) = abi_version(running) else {
        return report;
    };

    // "hi" is an installed package on hold.
    let installed: Vec<&DpkgRow> = rows.iter().filter(|r| r.status == "ii" || r.status == "hi").collect();
    let mut versions: BTreeMap<String, bool> = BTreeMap::new();
    for row in &installed {
        let name = bare(&row.name);
        if let Some(rest) = name.strip_prefix("linux-image-") {
            let rest = rest.strip_prefix("unsigned-").unwrap_or(rest);
            if let Some(v) = abi_version(rest) {
                *versions.entry(v).or_default() |= row.status == "hi";
            }
        }
    }
    // If the running kernel is not a known package (custom build, container),
    // nothing can be proven safe, so nothing is offered.
    if versions.remove(&active).is_none() {
        return report;
    }
    let mut others: Vec<(String, bool)> = versions.into_iter().collect();
    others.sort_by(|a, b| natural_cmp(&b.0, &a.0));
    if others.is_empty() {
        return report;
    }
    report.fallback = Some(others.remove(0).0);

    for (version, held) in others {
        let pkgs: Vec<&&DpkgRow> = installed
            .iter()
            .filter(|r| r.name.starts_with("linux-") && has_version(&r.name, &version))
            .collect();
        if held || pkgs.iter().any(|p| p.status == "hi") {
            continue;
        }
        report.removable.push(Kernel {
            size: pkgs.iter().map(|p| p.size).sum(),
            packages: pkgs.iter().map(|p| p.name.clone()).collect(),
            version,
        });
    }
    report
}

/// Dry-run the purge and refuse if APT would touch anything besides this kernel,
/// for example a meta package that delivers future kernel updates.
pub fn check_kernel_purge(kernel: &Kernel) -> Result<(), String> {
    let mut args = vec!["-s".to_string(), "purge".into(), "--".into()];
    args.extend(kernel.packages.iter().cloned());
    let sim = query::text(APT_GET, &args)?;
    reject_running_kernel(
        &simulated(&sim, &["Remv", "Purg"])
            .into_iter()
            .map(|name| Package { name, size: 0 })
            .collect::<Vec<_>>(),
    )?;
    if let Some(extra) = simulated(&sim, &["Remv", "Purg"])
        .iter()
        .find(|n| !kernel.packages.iter().any(|p| bare(p) == bare(n)))
    {
        return Err(format!("removing kernel {} would also remove {extra}", kernel.version));
    }
    if let Some(new) = simulated(&sim, &["Inst"]).first() {
        return Err(format!("removing kernel {} would install {new}", kernel.version));
    }
    Ok(())
}

// --------------------------------------------------------------------- snaps

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapRevision {
    pub name: String,
    pub revision: String,
    pub size: u64,
}

pub fn disabled_snaps() -> Result<Vec<SnapRevision>, String> {
    if !Path::new(SNAP).exists() {
        return Ok(vec![]);
    }
    let mut snaps = parse_snaps(&query::text(SNAP, &["list", "--all"])?);
    for s in &mut snaps {
        s.size = std::fs::metadata(format!("/var/lib/snapd/snaps/{}_{}.snap", s.name, s.revision))
            .map(|m| disk_size(&m))
            .unwrap_or(0);
    }
    Ok(snaps)
}

fn parse_snaps(out: &str) -> Vec<SnapRevision> {
    let safe = |s: &str| !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    out.lines()
        .skip(1)
        .filter_map(|line| {
            let c: Vec<&str> = line.split_whitespace().collect();
            let disabled = c.len() >= 6 && c.last()?.split(',').any(|n| n == "disabled");
            (disabled && safe(c[0]) && safe(c[2])).then(|| SnapRevision {
                name: c[0].into(),
                revision: c[2].into(),
                size: 0,
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snap {
    pub name: String,
    pub version: String,
    pub revision: String,
}

/// Installed snaps that offer something to run. Bases, snapd and shared
/// platform snaps are left out, because other snaps depend on them.
pub fn snap_apps() -> Result<Vec<Snap>, String> {
    if !Path::new(SNAP).exists() {
        return Ok(vec![]);
    }
    let names = |dir: &str| -> Vec<String> {
        std::fs::read_dir(dir)
            .map(|d| {
                d.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default()
    };
    let (bins, entries) = (names("/snap/bin"), names("/var/lib/snapd/desktop/applications"));
    Ok(parse_snap_apps(&query::text(SNAP, &["list"])?)
        .into_iter()
        .filter(|s| {
            bins.iter()
                .any(|b| b == &s.name || b.starts_with(&format!("{}.", s.name)))
                || entries.iter().any(|e| e.starts_with(&format!("{}_", s.name)))
        })
        .collect())
}

fn parse_snap_apps(out: &str) -> Vec<Snap> {
    const PLATFORM: &[&str] = &["snapd", "bare", "snapd-desktop-integration", "gtk-common-themes"];
    let safe = |s: &str| !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    out.lines()
        .skip(1)
        .filter_map(|line| {
            let c: Vec<&str> = line.split_whitespace().collect();
            let platform = c.last()?.split(',').any(|n| {
                matches!(
                    n,
                    "base" | "core" | "snapd" | "kernel" | "gadget" | "os" | "disabled" | "broken"
                )
            });
            (c.len() >= 6 && !platform && safe(c[0]) && safe(c[2]) && !PLATFORM.contains(&c[0])).then(|| Snap {
                name: c[0].into(),
                version: c[1].into(),
                revision: c[2].into(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str, priority: &str) -> Installed {
        Installed {
            name: name.into(),
            priority: priority.into(),
            size: 1024,
            ..Default::default()
        }
    }

    #[test]
    fn installed_parsing() {
        let out = "ii \tvlc\t3.0\t200\tno\toptional\tplayer\twith tab\nrc \told\t1\t5\tno\toptional\tx\nii \tdash\t1\t9\tyes\trequired\tshell\n";
        let p = parse_installed(out);
        assert_eq!(p.len(), 2);
        assert_eq!(
            (p[0].name.as_str(), p[0].size, p[0].essential),
            ("vlc", 200 * 1024, false)
        );
        assert!(p[1].essential);
    }

    #[test]
    fn protects_system_and_data_packages() {
        for name in [
            "kleansys",
            "gnome-shell",
            "nautilus",
            "gnome-system-monitor",
            "language-pack-en",
            "systemd-sysv",
            "linux-image-6.8.0-1-generic",
            "docker-ce",
            "postgresql-14",
            "libc6:amd64",
        ] {
            let priority = if name.starts_with("libc6") {
                "required"
            } else {
                "optional"
            };
            assert!(protection(&package(name, priority)).is_some(), "{name}");
        }
        for name in ["vlc", "google-chrome-stable", "gnome-calculator", "code"] {
            assert!(protection(&package(name, "optional")).is_none(), "{name}");
        }
    }

    #[test]
    fn removal_rules() {
        let all = [
            package("app", "optional"),
            package("app-plugin:amd64", "optional"),
            package("gnome-shell", "optional"),
        ];
        let names =
            |sim: &str| check_removal(&all, "app", sim).map(|v| v.into_iter().map(|p| p.name).collect::<Vec<_>>());
        assert_eq!(
            names("Purg app-plugin* [1]\nPurg app* [1]\n").unwrap(),
            ["app-plugin:amd64", "app"]
        );
        assert!(names("Purg app [1]\nPurg gnome-shell [1]\n")
            .unwrap_err()
            .contains("gnome-shell"));
        assert!(names("Purg app [1]\nInst other (2)\n").is_err());
        assert!(names("Purg app [1]\nPurg mystery [1]\n").is_err());
        assert!(names("").is_err());
    }

    #[test]
    fn desktop_snaps_are_protected() {
        assert!(snap_protection("snap-store").is_some());
        assert!(snap_protection("spotify").is_none());
    }

    #[test]
    fn snap_apps_leave_out_platform_snaps() {
        let out = "Name Version Rev Tracking Publisher Notes\n\
                   core22 1 2 latest/stable canonical** base\n\
                   snapd 2 3 latest/stable canonical** snapd\n\
                   spotify 1.2 80 latest/stable spotify** -\n\
                   snapd-desktop-integration 0.9 391 latest/stable canonical** -\n";
        let s = parse_snap_apps(out);
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].name.as_str(), s[0].revision.as_str()), ("spotify", "80"));
    }

    fn rows(spec: &[(&str, &str)]) -> Vec<DpkgRow> {
        spec.iter()
            .map(|(s, n)| DpkgRow {
                status: s.to_string(),
                name: n.to_string(),
                size: 1024,
            })
            .collect()
    }

    fn removable(r: &KernelReport) -> Vec<&str> {
        r.removable.iter().map(|k| k.version.as_str()).collect()
    }

    #[test]
    fn abi_versions() {
        assert_eq!(abi_version("6.8.0-163-generic").as_deref(), Some("6.8.0-163"));
        assert_eq!(abi_version("6.1.0-18-cloud-amd64").as_deref(), Some("6.1.0-18"));
        assert_eq!(abi_version("6.12.43+deb13-amd64").as_deref(), Some("6.12.43+deb13"));
        assert_eq!(abi_version("generic-hwe-22.04"), None);
        assert_eq!(abi_version("amd64"), None);
    }

    #[test]
    fn version_match_respects_boundaries() {
        assert!(has_version("linux-image-6.8.0-14-generic", "6.8.0-14"));
        assert!(has_version("linux-hwe-6.8-headers-6.8.0-149", "6.8.0-149"));
        assert!(!has_version("linux-image-6.8.0-149-generic", "6.8.0-14"));
        assert!(!has_version("linux-image-16.8.0-14-generic", "6.8.0-14"));
    }

    #[test]
    fn keeps_running_and_newest_other() {
        let r = kernel_report(
            &rows(&[
                ("ii", "linux-image-6.8.0-9-generic"),
                ("ii", "linux-modules-6.8.0-9-generic"),
                ("ii", "linux-image-6.8.0-100-generic"),
                ("ii", "linux-image-6.8.0-90-generic"),
                ("ii", "linux-headers-6.8.0-9"),
                ("ii", "linux-image-generic"),
                ("rc", "linux-image-6.8.0-5-generic"),
            ]),
            "6.8.0-90-generic",
        );
        assert_eq!(r.fallback.as_deref(), Some("6.8.0-100"));
        assert_eq!(removable(&r), ["6.8.0-9"]);
        assert_eq!(r.removable[0].packages.len(), 3);
    }

    #[test]
    fn two_kernels_leave_nothing_to_remove() {
        let r = kernel_report(
            &rows(&[
                ("ii", "linux-image-6.8.0-1-generic"),
                ("ii", "linux-image-6.8.0-2-generic"),
            ]),
            "6.8.0-2-generic",
        );
        assert!(r.removable.is_empty());
    }

    #[test]
    fn unknown_running_kernel_disables_removal() {
        let r = kernel_report(
            &rows(&[
                ("ii", "linux-image-6.8.0-1-generic"),
                ("ii", "linux-image-6.8.0-2-generic"),
                ("ii", "linux-image-6.8.0-3-generic"),
            ]),
            "6.9.1-custom",
        );
        assert!(r.removable.is_empty());
    }

    #[test]
    fn held_kernels_are_kept() {
        let r = kernel_report(
            &rows(&[
                ("hi", "linux-image-6.8.0-1-generic"),
                ("ii", "linux-image-6.8.0-2-generic"),
                ("ii", "linux-image-6.8.0-3-generic"),
            ]),
            "6.8.0-3-generic",
        );
        assert!(r.removable.is_empty());
    }

    #[test]
    fn snap_parsing() {
        let out = "Name Version Rev Tracking Publisher Notes\n\
                   core22 20261106 3177 latest/stable canonical** base\n\
                   core22 20240823 1612 latest/stable canonical** base,disabled\n\
                   foo 1 x3 - - disabled\n";
        let s = parse_snaps(out);
        assert_eq!(s.len(), 2);
        assert_eq!((s[0].name.as_str(), s[0].revision.as_str()), ("core22", "1612"));
        assert_eq!(s[1].revision, "x3");
    }

    #[test]
    fn apt_simulation_parsing() {
        let sim = "Reading package lists...\nRemv libfoo [1.0]\nPurg bar* [2]\nInst baz (3)\n";
        assert_eq!(simulated(sim, &["Remv", "Purg"]), ["libfoo", "bar*"]);
        assert_eq!(simulated(sim, &["Inst"]), ["baz"]);
    }
}
